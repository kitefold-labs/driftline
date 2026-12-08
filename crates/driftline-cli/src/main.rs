//! Driftline server and headless runner. For now it validates rules files, runs a seeded
//! world to a state hash and benchmarks it.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use driftline_core::World;
use driftline_core::rules::Rules;

const USAGE: &str = "usage: driftline-cli validate-rules <rules.toml>
       driftline-cli run <rules.toml> --seed N --ticks N
       driftline-cli bench <rules.toml> --seed N --ticks N [--baseline FILE]
                           [--max-slowdown PCT] [--out FILE]";

/// Tiles in the world that `run` and `bench` build.
const TILES: u16 = 1;
/// Founders on each tile of that world: the population of the design doc's headless
/// throughput target (section 10).
const FOUNDERS: u32 = 5_000;
/// Timed runs per `bench`; the fastest counts, which filters out scheduling noise.
const BENCH_RUNS: u32 = 5;
/// `--max-slowdown` when the flag is not given, in percent.
const DEFAULT_MAX_SLOWDOWN: u64 = 25;

/// Why a command did not succeed.
enum Failure {
    /// The arguments are wrong: exit code 2, with the usage text.
    Usage(String),
    /// The command ran and failed: exit code 1.
    Failed(String),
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
    let usage = || Failure::Usage(String::new());
    let (command, rest) = args.split_first().ok_or_else(usage)?;
    let names: &[&str] = match command.as_str() {
        "validate-rules" => &[],
        "run" => &["--seed", "--ticks"],
        "bench" => &["--seed", "--ticks", "--baseline", "--max-slowdown", "--out"],
        _ => return Err(Failure::Usage(format!("unknown command `{command}`"))),
    };
    let (path, rest) = rest.split_first().ok_or_else(usage)?;
    let flags = flags(rest, names)?;
    let number = |name: &str| {
        flags.get(name).map(|value| {
            value
                .parse::<u64>()
                .map_err(|_| Failure::Usage(format!("{name} needs a whole number, not `{value}`")))
        })
    };
    if command == "validate-rules" {
        load_rules(path)?;
        println!("{path}: ok");
        return Ok(());
    }
    let seed = number("--seed").ok_or_else(usage)??;
    let ticks = number("--ticks").ok_or_else(usage)??;
    if command == "run" {
        let mut world = world(seed, &load_rules(path)?)?;
        world.step(ticks);
        println!("{}", hex(world.state_hash()));
        return Ok(());
    }
    let max_slowdown = number("--max-slowdown")
        .transpose()?
        .unwrap_or(DEFAULT_MAX_SLOWDOWN);
    if ticks == 0 || max_slowdown > 100 {
        let message = "--ticks must be at least 1 and --max-slowdown at most 100";
        return Err(Failure::Usage(message.to_owned()));
    }
    let baseline = flags.get("--baseline").copied();
    let out = flags.get("--out").copied();
    bench(path, seed, ticks, baseline, max_slowdown, out)
}

/// A `--name value` argument list as a map. Every flag must be one of `names`, have a
/// value and appear once.
fn flags<'a>(args: &'a [String], names: &[&str]) -> Result<BTreeMap<&'a str, &'a str>, Failure> {
    let mut flags = BTreeMap::new();
    let (pairs, extra) = args.as_chunks::<2>();
    for [name, value] in pairs {
        if !names.contains(&name.as_str()) {
            return Err(Failure::Usage(format!("unknown argument `{name}`")));
        }
        if flags.insert(name.as_str(), value.as_str()).is_some() {
            return Err(Failure::Usage(format!("{name} is given twice")));
        }
    }
    match extra {
        [] => Ok(flags),
        [name, ..] if names.contains(&name.as_str()) => {
            Err(Failure::Usage(format!("{name} needs a value")))
        }
        [name, ..] => Err(Failure::Usage(format!("unknown argument `{name}`"))),
    }
}

fn load_rules(path: &str) -> Result<Rules, Failure> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Failure::Failed(format!("cannot read {path}: {e}")))?;
    text.parse()
        .map_err(|e| Failure::Failed(format!("{path}: {e}")))
}

/// The world that `run` and `bench` step: [`TILES`] tile with [`FOUNDERS`] founders.
// shortcut: the world's shape is fixed, take it from the command line or a world file when
// a run needs another one.
fn world(seed: u64, rules: &Rules) -> Result<World, Failure> {
    World::new(seed, rules, TILES, FOUNDERS).map_err(|e| Failure::Failed(e.to_string()))
}

fn hex(hash: [u8; 32]) -> String {
    hash.iter().fold(String::new(), |mut hex, byte| {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
        hex
    })
}

/// What a baseline file records: the throughput and the state hash of an earlier `bench`
/// with the same rules, seed and tick count.
struct Baseline {
    ticks_per_second: u64,
    hash: String,
}

/// Reads a baseline file: TOML with an integer `ticks_per_second` and a string `hash`.
fn load_baseline(path: &str) -> Result<Baseline, Failure> {
    let failed = |reason: String| Failure::Failed(format!("{path}: {reason}"));
    let text = std::fs::read_to_string(path)
        .map_err(|e| Failure::Failed(format!("cannot read {path}: {e}")))?;
    let table: toml::Table = text.parse().map_err(|e| failed(format!("{e}")))?;
    let ticks_per_second = table
        .get("ticks_per_second")
        .and_then(toml::Value::as_integer)
        .and_then(|n| u64::try_from(n).ok())
        .ok_or_else(|| failed("ticks_per_second must be a whole number, 0 or more".to_owned()))?;
    let hash = table
        .get("hash")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| failed("hash must be a string".to_owned()))?;
    Ok(Baseline {
        ticks_per_second,
        hash: hash.to_owned(),
    })
}

/// Steps the benchmark world [`BENCH_RUNS`] times, prints a JSON report and compares it
/// with the baseline, if there is one.
///
/// Building the world and hashing it are not timed. The report goes to standard output
/// and, with `out`, to that file. With a baseline, the hash must be equal and the
/// throughput at least `100 - max_slowdown` percent of the baseline's.
fn bench(
    path: &str,
    seed: u64,
    ticks: u64,
    baseline: Option<&str>,
    max_slowdown: u64,
    out: Option<&str>,
) -> Result<(), Failure> {
    let rules = load_rules(path)?;
    // Read before the runs, so a bad baseline fails at once.
    let baseline = baseline.map(load_baseline).transpose()?;

    let mut best = Duration::MAX;
    let mut hash = None;
    for _ in 0..BENCH_RUNS {
        let mut world = world(seed, &rules)?;
        let start = Instant::now();
        world.step(ticks);
        best = best.min(start.elapsed());
        let run_hash = hex(world.state_hash());
        if *hash.get_or_insert_with(|| run_hash.clone()) != run_hash {
            let message = "two runs of the same world gave different state hashes";
            return Err(Failure::Failed(message.to_owned()));
        }
    }
    let hash = hash.expect("at least one run");
    // Whole ticks per second, rounded down. A run too short to time counts as 1 ns.
    let per_second = u128::from(ticks) * 1_000_000_000 / best.as_nanos().max(1);
    let ticks_per_second = u64::try_from(per_second).unwrap_or(u64::MAX);

    // No escaping: the strings are hex, a git commit id and rustc's version line.
    let report = format!(
        "{{\n  \"ticks_per_second\": {ticks_per_second},\n  \"hash\": \"{hash}\",\n  \
         \"seed\": {seed},\n  \"ticks\": {ticks},\n  \"tiles\": {TILES},\n  \
         \"organisms\": {FOUNDERS},\n  \"runs\": {BENCH_RUNS},\n  \"commit\": \"{}\",\n  \
         \"rustc\": \"{}\"\n}}\n",
        env!("DRIFTLINE_COMMIT"),
        env!("DRIFTLINE_RUSTC"),
    );
    print!("{report}");
    if let Some(out) = out {
        std::fs::write(out, &report)
            .map_err(|e| Failure::Failed(format!("cannot write {out}: {e}")))?;
    }

    let Some(baseline) = baseline else {
        return Ok(());
    };
    if hash != baseline.hash {
        return Err(Failure::Failed(format!(
            "state hash {hash} differs from the baseline's {}",
            baseline.hash
        )));
    }
    // ticks/s < baseline x (1 - max_slowdown / 100), in integers.
    let floor = u128::from(baseline.ticks_per_second) * u128::from(100 - max_slowdown);
    if u128::from(ticks_per_second) * 100 < floor {
        return Err(Failure::Failed(format!(
            "{ticks_per_second} ticks/s is more than {max_slowdown}% below the baseline's {}",
            baseline.ticks_per_second
        )));
    }
    Ok(())
}
