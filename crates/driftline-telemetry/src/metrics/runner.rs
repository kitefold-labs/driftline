//! Running the benchmark: one seed's Live run and its neutral Shadow, then all seeds.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use driftline_core::rules::Rules;
use driftline_core::{BirthRecord, DeathRecord, ShadowControl, ShadowSink, World};

use super::MetricsError;
use super::activity::component_activity;
use super::census::{Catalog, CensusBuilder};
use super::matrix::{HealthMatrix, SeedRun, build_matrix};
use super::modes::modes;
use super::protocol::RunParams;
use crate::{GenotypeTree, TapeRecorder, TelemetryConfig, census, shadow_rows};

/// Feeds a shadow's births and deaths to its census and its tree, in sink order.
struct ShadowObserver {
    census: CensusBuilder,
    tree: GenotypeTree,
}

impl ShadowSink for ShadowObserver {
    fn birth(&mut self, tick: u64, record: &BirthRecord<'_>) {
        self.census.birth(tick, record.tile, record.child);
        self.tree.on_birth(tick, record);
    }

    fn death(&mut self, record: DeathRecord) {
        self.census.death(record.tick, record.tile, record.genotype);
        self.tree.on_release(record.tick, record.genotype);
    }
}

/// The config of a tree that is fed deaths, as the Shadow's is: `keep_abundance = 1` keeps
/// every extinct node, so a genotype that is born again still has its genome. Every other
/// field keeps its normal value.
#[must_use]
pub fn shadow_tree_config() -> TelemetryConfig {
    TelemetryConfig {
        keep_abundance: 1,
        ..TelemetryConfig::default()
    }
}

/// Runs the world for `seed` and its neutral shadow for `params.ticks()` ticks and measures
/// both: activity of genotypes and genes for each, MODES for the Live run.
///
/// The Shadow's tree receives deaths, so it is built with `keep_abundance = 1` (see the
/// [`activity`](super::activity) docs); the Live tree receives none and keeps the normal
/// config. Both trees and censuses are dropped when this returns.
///
/// # Errors
/// [`MetricsError`] if a world cannot be built, the live tape cannot be mapped or applied
/// by the shadow, or a metric overflows.
pub fn run_seed(
    seed: u64,
    rules: &Rules,
    (tiles, organisms): (u16, u32),
    params: &RunParams,
) -> Result<SeedRun, MetricsError> {
    let ticks = params.ticks();
    let new_world = || World::new(seed, rules, tiles, organisms).map_err(MetricsError::World);

    let mut world = new_world()?;
    let founders = census::sample(0, &world.state().tiles);
    let mut live_census = CensusBuilder::new(params.census_interval(), &founders)?;
    let mut live_tree = GenotypeTree::from_table(
        &world.state().genotypes,
        0,
        TelemetryConfig::default(),
        |_| 0,
    );
    let mut recorder = TapeRecorder::new();
    world.step_observed(ticks, &mut |tick, record| {
        live_census.birth(tick, record.tile, record.child);
        live_tree.on_birth(tick, record);
        recorder.observe(tick, record);
    });
    let live_census = live_census.finish(ticks)?;
    let tape = recorder.finish().map_err(MetricsError::Tape)?;
    let rows = shadow_rows(tape.rows()).map_err(MetricsError::Shadow)?;

    let fresh = new_world()?;
    let mut observer = ShadowObserver {
        census: CensusBuilder::new(params.census_interval(), &founders)?,
        tree: GenotypeTree::from_table(&fresh.state().genotypes, 0, shadow_tree_config(), |_| 0),
    };
    ShadowControl::run(seed, rules, tiles, organisms, &rows, ticks, &mut observer)
        .map_err(MetricsError::Shadow)?;
    let shadow_census = observer.census.finish(ticks)?;

    let live_catalog = Catalog::from_tree(&live_tree);
    let shadow_catalog = Catalog::from_tree(&observer.tree);
    Ok(SeedRun {
        seed,
        ticks,
        live: component_activity(&live_census, &live_catalog, ticks, ticks)?,
        shadow: component_activity(&shadow_census, &shadow_catalog, ticks, ticks)?,
        modes: modes(&live_census, &live_catalog, params.subwindow_ticks(), ticks)?,
    })
}

/// Runs every seed of `params`, on up to `available_parallelism` worker threads, and
/// builds the matrix. Each seed builds fresh worlds from `rules` and `shape`.
///
/// # Errors
/// The first [`MetricsError`] by seed order, from a run or from the matrix.
// shortcut: workers hold one seed's trees and censuses each, so memory is that times the
// worker count; cap the workers if a shape makes a seed too big.
pub fn run_benchmark(
    rules: &Rules,
    shape: (u16, u32),
    params: &RunParams,
) -> Result<HealthMatrix, MetricsError> {
    let seeds: Vec<u64> = params.seeds().collect();
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Result<SeedRun, MetricsError>>>> =
        Mutex::new(seeds.iter().map(|_| None).collect());
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(seeds.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(seed) = seeds.get(i) else { return };
                    let done = run_seed(*seed, rules, shape, params);
                    if let Ok(mut slots) = results.lock() {
                        slots[i] = Some(done);
                    }
                }
            });
        }
    });
    let slots = results.into_inner().map_err(|_| MetricsError::Worker)?;
    let mut runs = Vec::with_capacity(slots.len());
    for slot in slots {
        runs.push(slot.ok_or(MetricsError::Worker)??);
    }
    build_matrix(&runs, params)
}
