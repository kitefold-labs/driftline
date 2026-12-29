//! Driftline server and headless runner. For now it validates rules files, runs a seeded
//! world to its state hash, benchmarks that run against a recorded baseline, and serves
//! a seeded world over `ConnectRPC`.

mod bench_health;
mod durable;
mod serve;
mod shadow;
mod telemetry;
mod telemetry_bench;

use std::fmt::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use driftline_core::World;
use driftline_core::rules::Rules;
use driftline_telemetry::metrics::RunParams;
use serde::{Deserialize, Serialize};

const USAGE: &str = "\
usage: driftline-cli validate-rules <rules.toml>
       driftline-cli run <rules.toml> --seed N --ticks N [--data-dir DIR [--macro-tick N]
                         [--checkpoint-every N] [--perturb tick,tile,amount]]
       driftline-cli replay <data-dir> [--to-tick N]
       driftline-cli recover <data-dir>
       driftline-cli shadow <rules.toml> --seed N --ticks N [--tiles K] [--organisms M]
       driftline-cli telemetry-bench <rules.toml> --seed N --ticks N [--tiles K] [--organisms M]
       driftline-cli bench-health <rules.toml> [--tiles K] [--organisms M]
       driftline-cli bench <rules.toml> --seed N --ticks N [--baseline FILE] [--max-slowdown PCT]
       driftline-cli serve <rules.toml> --seed N [--listen ADDR]   (default 127.0.0.1:8650)";

/// Tiles in the world `run`, `bench` and `serve` build: one 128x128 patch.
// shortcut: the world's shape is fixed, so a rules file must allow 5,000 organisms per
// tile; add options for the shape when a run needs another one.
const TILES: u16 = 1;
/// Founders on that tile: the headless benchmark's population (design doc section 10).
const ORGANISMS: u32 = 5_000;
/// Timed runs per `bench`; the fastest counts, which filters out scheduling noise.
const BENCH_RUNS: u32 = 5;
/// `--max-slowdown` when it is not given. Wide, because shared CI runners are noisy.
const DEFAULT_MAX_SLOWDOWN: u64 = 50;

/// Why a command did not succeed, and so its exit code.
enum Failure {
    /// The arguments are wrong: exit code 2, with the usage text.
    Usage(String),
    /// The command ran and failed: exit code 1.
    Failed(String),
}

/// What `bench` prints. A saved copy is a baseline for `--baseline`.
#[derive(Serialize)]
struct Report<'a> {
    /// Whole ticks per second of the fastest run.
    ticks_per_second: u64,
    /// The final state hash, in hex.
    hash: String,
    seed: u64,
    ticks: u64,
    organisms: u32,
    runs: u32,
    /// The commit and compiler the binary was built from.
    commit: &'a str,
    rustc: &'a str,
}

/// The fields `bench` reads from a baseline file. Any others, such as a note on the
/// machine it was recorded on, are ignored.
#[derive(Deserialize)]
struct Baseline {
    ticks_per_second: u64,
    hash: String,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(message)) => {
            if !message.is_empty() {
                eprintln!("{message}");
            }
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
        Err(Failure::Failed(message)) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(args: &[String]) -> Result<(), Failure> {
    let Some((command, rest)) = args.split_first() else {
        return Err(Failure::Usage(String::new()));
    };
    if ![
        "validate-rules",
        "run",
        "bench",
        "serve",
        "shadow",
        "telemetry-bench",
        "bench-health",
        "replay",
        "recover",
    ]
    .contains(&command.as_str())
    {
        return Err(Failure::Usage(format!("unknown command `{command}`")));
    }
    let Some((path, options)) = rest.split_first() else {
        return Err(Failure::Usage(String::new()));
    };
    if command == "validate-rules" {
        if !options.is_empty() {
            return Err(Failure::Usage(String::new()));
        }
        load_rules(path)?;
        println!("{path}: ok");
        return Ok(());
    }

    let mut options = Options::parse(options).map_err(Failure::Usage)?;
    if command == "replay" || command == "recover" {
        let to_tick = if command == "replay" {
            options.number("--to-tick").map_err(Failure::Usage)?
        } else {
            None
        };
        options.finish().map_err(Failure::Usage)?;
        return if command == "replay" {
            durable::replay(Path::new(path), to_tick)
        } else {
            durable::recover_cmd(Path::new(path))
        };
    }
    if command == "bench-health" {
        return bench_health_command(path, options);
    }
    let seed = options.required("--seed").map_err(Failure::Usage)?;
    if command == "serve" {
        let listen = options.take("--listen").map_err(Failure::Usage)?;
        let params = run_params(&mut options)?;
        options.finish().map_err(Failure::Usage)?;
        let listen = listen.unwrap_or(serve::DEFAULT_LISTEN);
        let listen: SocketAddr = listen.parse().map_err(|_| {
            Failure::Usage(format!(
                "--listen must be an address like {}, not `{listen}`",
                serve::DEFAULT_LISTEN
            ))
        })?;
        let rules = load_rules(path)?;
        return serve::run(
            new_world(path, &rules, seed)?,
            &rules,
            (TILES, ORGANISMS),
            listen,
            params,
        )
        .map_err(Failure::Failed);
    }
    let ticks = options.required("--ticks").map_err(Failure::Usage)?;
    if command == "run" {
        return run_command(path, options, seed, ticks);
    }
    if command == "shadow" {
        return shadow_command(path, options, seed, ticks);
    }
    if command == "telemetry-bench" {
        return telemetry_bench_command(path, options, seed, ticks);
    }

    let baseline = options.take("--baseline").map_err(Failure::Usage)?;
    let max_slowdown = options.number("--max-slowdown").map_err(Failure::Usage)?;
    options.finish().map_err(Failure::Usage)?;
    if ticks == 0 {
        return Err(Failure::Usage(
            "--ticks must be at least 1 for bench".into(),
        ));
    }
    if max_slowdown.is_some() && baseline.is_none() {
        return Err(Failure::Usage("--max-slowdown needs --baseline".into()));
    }
    let max_slowdown = max_slowdown.unwrap_or(DEFAULT_MAX_SLOWDOWN);
    if max_slowdown > 100 {
        return Err(Failure::Usage("--max-slowdown must be 0 to 100".into()));
    }
    let rules = load_rules(path)?;
    let baseline = baseline.map(load_baseline).transpose()?;
    bench(path, &rules, seed, ticks, baseline.as_ref(), max_slowdown)
}

/// The `--tiles` and `--organisms` options: the world's shape, with the defaults of `run`.
fn shape_options(options: &mut Options<'_>) -> Result<(u16, u32), Failure> {
    let tiles = options.number("--tiles").map_err(Failure::Usage)?;
    let organisms = options.number("--organisms").map_err(Failure::Usage)?;
    let tiles = tiles.map_or(Ok(TILES), u16::try_from).map_err(|_| {
        Failure::Usage(format!("--tiles must be a whole number up to {}", u16::MAX))
    })?;
    let organisms = organisms
        .map_or(Ok(ORGANISMS), u32::try_from)
        .map_err(|_| {
            Failure::Usage(format!(
                "--organisms must be a whole number up to {}",
                u32::MAX
            ))
        })?;
    Ok((tiles, organisms))
}

/// `shadow`: a seeded world and its neutral control, compared.
fn shadow_command(
    path: &str,
    mut options: Options<'_>,
    seed: u64,
    ticks: u64,
) -> Result<(), Failure> {
    let shape = shape_options(&mut options)?;
    options.finish().map_err(Failure::Usage)?;
    let rules = load_rules(path)?;
    shadow::run(path, &rules, seed, ticks, shape)
}

/// `telemetry-bench`: the Parquet volume and pruning ratio of a seeded run, as JSON.
fn telemetry_bench_command(
    path: &str,
    mut options: Options<'_>,
    seed: u64,
    ticks: u64,
) -> Result<(), Failure> {
    let shape = shape_options(&mut options)?;
    options.finish().map_err(Failure::Usage)?;
    if ticks == 0 || shape.0 == 0 {
        return Err(Failure::Usage(
            "--ticks and --tiles must be at least 1 for telemetry-bench".into(),
        ));
    }
    let rules = load_rules(path)?;
    telemetry_bench::run(path, &rules, seed, ticks, shape)
}

/// `bench-health`: the health matrix of the pre-registered benchmark, as JSON.
fn bench_health_command(path: &str, mut options: Options<'_>) -> Result<(), Failure> {
    let shape = shape_options(&mut options)?;
    let params = run_params(&mut options)?;
    options.finish().map_err(Failure::Usage)?;
    let rules = load_rules(path)?;
    bench_health::run(path, &rules, shape, &params)
}

/// The benchmark parameters of `bench-health` and `serve`: always the pre-registered
/// protocol, except in a `test-protocol` build, which also takes the hidden `--ticks N` and
/// `--seeds N` (seeds `1..=N`) and runs a tiny benchmark whose matrix is marked
/// non-protocol and never scored. `N` ticks must split evenly into the ten sub-windows, or
/// the last one could hold no census step and read as zeros; below 10, each tick is its own.
#[cfg(feature = "test-protocol")]
fn run_params(options: &mut Options<'_>) -> Result<RunParams, Failure> {
    let ticks = options.number("--ticks").map_err(Failure::Usage)?;
    let seeds = options.number("--seeds").map_err(Failure::Usage)?;
    if ticks.is_none() && seeds.is_none() {
        return Ok(RunParams::protocol());
    }
    let protocol = RunParams::protocol();
    let ticks = ticks.unwrap_or(protocol.ticks());
    let seeds = seeds.map_or(Ok(protocol.seed_count()), u32::try_from);
    match seeds {
        Ok(seeds) if ticks >= 1 && (ticks < 10 || ticks % 10 == 0) && seeds >= 1 => {
            Ok(RunParams::overridden(ticks, seeds))
        }
        _ => Err(Failure::Usage(
            "--ticks and --seeds must be whole numbers of at least 1 (--ticks below 10 or a \
             multiple of 10, --seeds up to 4294967295)"
                .into(),
        )),
    }
}

/// Without `test-protocol` the parameters are always the protocol's, and `--ticks` and
/// `--seeds` are unknown options.
#[cfg(not(feature = "test-protocol"))]
#[allow(clippy::unnecessary_wraps)]
fn run_params(_options: &mut Options<'_>) -> Result<RunParams, Failure> {
    Ok(RunParams::protocol())
}

/// `run`: a plain run to a state hash, or with `--data-dir` a durable one.
fn run_command(path: &str, mut options: Options<'_>, seed: u64, ticks: u64) -> Result<(), Failure> {
    let data_dir = options.take("--data-dir").map_err(Failure::Usage)?;
    let settings = durable::Settings {
        macro_tick: options.number("--macro-tick").map_err(Failure::Usage)?,
        checkpoint_every: options
            .number("--checkpoint-every")
            .map_err(Failure::Usage)?,
        perturb: options
            .take("--perturb")
            .map_err(Failure::Usage)?
            .map(durable::parse_perturb)
            .transpose()
            .map_err(Failure::Usage)?,
    };
    options.finish().map_err(Failure::Usage)?;
    let rules = load_rules(path)?;
    let Some(data_dir) = data_dir else {
        if settings.macro_tick.is_some()
            || settings.checkpoint_every.is_some()
            || settings.perturb.is_some()
        {
            return Err(Failure::Usage(
                "--macro-tick, --checkpoint-every and --perturb need --data-dir".into(),
            ));
        }
        println!("{}", hex(&simulate(path, &rules, seed, ticks)?.0));
        return Ok(());
    };
    let bytes =
        std::fs::read(path).map_err(|e| Failure::Failed(format!("cannot read {path}: {e}")))?;
    durable::run(Path::new(data_dir), &bytes, seed, ticks, &settings)
}

/// The `--name value` pairs after the rules file. Each `take` removes one, so whatever is
/// left at `finish` is an option the command does not have.
struct Options<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Options<'a> {
    fn parse(args: &'a [String]) -> Result<Self, String> {
        args.chunks(2)
            .map(|pair| match pair {
                [name, value] if name.starts_with("--") => Ok((name.as_str(), value.as_str())),
                [name] if name.starts_with("--") => Err(format!("{name} needs a value")),
                _ => Err(format!("unexpected argument `{}`", pair[0])),
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// The value of `name`, if it was given.
    fn take(&mut self, name: &str) -> Result<Option<&'a str>, String> {
        let Some(at) = self.0.iter().position(|(n, _)| *n == name) else {
            return Ok(None);
        };
        let (_, value) = self.0.remove(at);
        if self.0.iter().any(|(n, _)| *n == name) {
            return Err(format!("{name} is given twice"));
        }
        Ok(Some(value))
    }

    /// The value of `name` as a whole number, if it was given.
    fn number(&mut self, name: &str) -> Result<Option<u64>, String> {
        self.take(name)?
            .map(|value| {
                value.parse().map_err(|_| {
                    format!(
                        "{name} must be a whole number from 0 to {}, not `{value}`",
                        u64::MAX
                    )
                })
            })
            .transpose()
    }

    fn required(&mut self, name: &str) -> Result<u64, String> {
        self.number(name)?
            .ok_or_else(|| format!("{name} is required"))
    }

    fn finish(self) -> Result<(), String> {
        match self.0.first() {
            Some((name, _)) => Err(format!("unknown option `{name}`")),
            None => Ok(()),
        }
    }
}

fn load_rules(path: &str) -> Result<Rules, Failure> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Failure::Failed(format!("cannot read {path}: {e}")))?;
    text.parse()
        .map_err(|e| Failure::Failed(format!("{path}: {e}")))
}

fn load_baseline(path: &str) -> Result<Baseline, Failure> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Failure::Failed(format!("cannot read {path}: {e}")))?;
    serde_json::from_str(&text).map_err(|e| Failure::Failed(format!("{path}: {e}")))
}

/// Builds the world `run`, `bench` and `serve` use from `seed`.
fn new_world(path: &str, rules: &Rules, seed: u64) -> Result<World, Failure> {
    World::new(seed, rules, TILES, ORGANISMS).map_err(|e| Failure::Failed(format!("{path}: {e}")))
}

/// Builds the world from `seed`, runs `ticks` ticks and returns the state hash and the
/// nanoseconds the ticks took. Building the world is not timed.
fn simulate(path: &str, rules: &Rules, seed: u64, ticks: u64) -> Result<([u8; 32], u128), Failure> {
    let mut world = new_world(path, rules, seed)?;
    let start = Instant::now();
    world.step(ticks);
    let nanos = start.elapsed().as_nanos();
    Ok((world.hash(), nanos))
}

fn hex(hash: &[u8; 32]) -> String {
    hash.iter().fold(String::new(), |mut hex, byte| {
        // Writing to a `String` cannot fail.
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// Runs the benchmark, prints its report as JSON, and fails if the state hash differs
/// from the baseline's or the speed is more than `max_slowdown` percent below it.
fn bench(
    path: &str,
    rules: &Rules,
    seed: u64,
    ticks: u64,
    baseline: Option<&Baseline>,
    max_slowdown: u64,
) -> Result<(), Failure> {
    let (hash, mut best) = simulate(path, rules, seed, ticks)?;
    for run in 2..=BENCH_RUNS {
        let (again, nanos) = simulate(path, rules, seed, ticks)?;
        if again != hash {
            return Err(Failure::Failed(format!(
                "run {run} ended at state hash {}, run 1 at {}: the simulation is not \
                 reproducible",
                hex(&again),
                hex(&hash)
            )));
        }
        best = best.min(nanos);
    }
    // A run too short for the clock to measure counts as one nanosecond.
    let per_second = u128::from(ticks) * 1_000_000_000 / best.max(1);
    let report = Report {
        ticks_per_second: u64::try_from(per_second).unwrap_or(u64::MAX),
        hash: hex(&hash),
        seed,
        ticks,
        organisms: ORGANISMS,
        runs: BENCH_RUNS,
        commit: env!("DRIFTLINE_COMMIT"),
        rustc: env!("DRIFTLINE_RUSTC"),
    };
    let json = serde_json::to_string_pretty(&report)
        .map_err(|e| Failure::Failed(format!("cannot write the report: {e}")))?;
    println!("{json}");

    let Some(baseline) = baseline else {
        return Ok(());
    };
    if report.hash != baseline.hash {
        return Err(Failure::Failed(format!(
            "state hash {} differs from the baseline's {}: the simulation changed, or the \
             baseline was recorded with another seed, tick count or rules file",
            report.hash, baseline.hash
        )));
    }
    // Compared as products, so no fraction is rounded away.
    let floor = u128::from(baseline.ticks_per_second) * u128::from(100 - max_slowdown);
    if u128::from(report.ticks_per_second) * 100 < floor {
        return Err(Failure::Failed(format!(
            "{} ticks/s is more than {max_slowdown}% below the baseline's {} ticks/s",
            report.ticks_per_second, baseline.ticks_per_second
        )));
    }
    Ok(())
}
