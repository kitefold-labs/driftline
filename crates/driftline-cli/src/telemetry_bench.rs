//! `driftline-cli telemetry-bench`: runs a seeded world with the genotype tree, census and
//! demographic tape attached, exports them as zstd Parquet and prints the compressed bytes
//! per tick and the tree's pruning ratio as one JSON report (design doc section 4.6).
//!
//! Everything is an integer. Sizes are measured on the machine that ran the command.

use driftline_core::World;
use driftline_core::rules::Rules;
use driftline_telemetry::{TapeRecorder, Telemetry, TelemetryConfig, census, volume};
use serde::Serialize;

use super::{Failure, hex};

/// The reproduction regime. Only asexual births exist in the kernel, so it is the only one.
const REGIME: &str = "asexual";
/// Ticks between census samples: the protocol's Meso census cadence, set here because the
/// defaults of `TelemetryConfig` are placeholders.
const CENSUS_INTERVAL: u64 = driftline_telemetry::metrics::protocol::CENSUS_INTERVAL;

/// Compressed Parquet bytes of each exported file.
#[derive(Serialize)]
struct Bytes {
    tape: u64,
    census: u64,
    events: u64,
    /// The genotype tree and the extinct clades folded out of it.
    tree: u64,
    total: u64,
}

/// What `telemetry-bench` prints.
#[derive(Serialize)]
struct Report<'a> {
    regime: &'a str,
    seed: u64,
    ticks: u64,
    tiles: u16,
    organisms: u32,
    rules: &'a str,
    max_organisms_per_tile: i64,
    census_interval: u64,
    bytes: Bytes,
    /// `bytes.total / ticks`, remainder dropped.
    bytes_per_tick: u64,
    /// `bytes.total / (ticks * tiles)`, remainder dropped.
    bytes_per_tick_per_tile: u64,
    /// Births in the run; founders are not births.
    births: u64,
    /// The last tick with a birth; null if there were none.
    last_birth_tick: Option<u64>,
    created: u64,
    retained: u64,
    pruned: u64,
    /// `1_000_000 * (created - retained) / created`.
    pruned_ppm: u64,
    rules_hash: String,
    duckdb: String,
    commit: &'a str,
}

/// Runs the world of `shape` (tiles, founders per tile) for `ticks` ticks and prints the
/// report.
///
/// # Errors
/// [`Failure::Failed`] if the rules or world are invalid, or the temporary directory or the
/// export fails.
pub(crate) fn run(
    path: &str,
    rules: &Rules,
    seed: u64,
    ticks: u64,
    (tiles, organisms): (u16, u32),
) -> Result<(), Failure> {
    let fail = |e: &dyn std::fmt::Display| Failure::Failed(format!("{path}: {e}"));
    let rules_bytes = std::fs::read(path).map_err(|e| fail(&format!("cannot read: {e}")))?;
    let mut world = World::new(seed, rules, tiles, organisms).map_err(|e| fail(&e))?;
    let config = TelemetryConfig {
        census_interval: CENSUS_INTERVAL,
        ..TelemetryConfig::default()
    };
    let mut telemetry = Telemetry::new(&world, config.clone());
    let mut recorder = TapeRecorder::new();
    for _ in 0..ticks {
        world.step_observed(1, &mut |tick, record| {
            telemetry.tree_mut().on_birth(tick, record);
            recorder.observe(tick, record);
        });
        let tick = world.state().tick;
        if config.samples_at(tick) {
            telemetry.fold_census(tick, census::sample(tick, &world.state().tiles));
        }
    }
    let tape = recorder.finish().map_err(|e| fail(&e))?;

    let dir = tempfile::tempdir().map_err(|e| fail(&format!("cannot make a temp dir: {e}")))?;
    let volume = volume::export(&telemetry, &tape, dir.path()).map_err(|e| fail(&e))?;
    let total = volume.total();

    let births_in =
        |c: &driftline_telemetry::Counts| u64::from(c.asexual_births) + u64::from(c.sexual_births);
    let births = tape.rows().iter().map(|r| births_in(&r.counts)).sum();
    let last_birth_tick = tape
        .rows()
        .iter()
        .rev()
        .find(|r| births_in(&r.counts) > 0)
        .map(|r| r.tick);
    let tree = telemetry.tree();
    let (created, retained) = (tree.created(), tree.retained());
    let pruned_ppm = u128::from(created - retained) * 1_000_000 / u128::from(created.max(1));

    let report = Report {
        regime: REGIME,
        seed,
        ticks,
        tiles,
        organisms,
        rules: path,
        max_organisms_per_tile: rules.limits.max_organisms_per_tile,
        census_interval: CENSUS_INTERVAL,
        bytes: Bytes {
            tape: volume.tape,
            census: volume.census,
            events: volume.events,
            tree: volume.tree,
            total,
        },
        bytes_per_tick: total / ticks,
        bytes_per_tick_per_tile: total / (ticks * u64::from(tiles)),
        births,
        last_birth_tick,
        created,
        retained,
        pruned: tree.pruned(),
        pruned_ppm: u64::try_from(pruned_ppm).unwrap_or(u64::MAX),
        rules_hash: hex(&driftline_core::rules_hash(&rules_bytes)),
        duckdb: volume::duckdb_version().map_err(|e| fail(&e))?,
        commit: env!("DRIFTLINE_COMMIT"),
    };
    let json = serde_json::to_string_pretty(&report)
        .map_err(|e| Failure::Failed(format!("cannot write the report: {e}")))?;
    println!("{json}");
    Ok(())
}
