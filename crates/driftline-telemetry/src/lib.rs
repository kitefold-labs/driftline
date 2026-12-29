//! Telemetry for a Driftline run: the genotype tree, a periodic census, simulation events
//! and a sealed SQL store over them (design doc sections 4.6 and 4.7).
//!
//! Telemetry is derived data. It is fed by the birth hook of `driftline-core`, is never
//! hashed or checkpointed, and is rebuilt by running the same seeded world again. It uses
//! no floats.

pub mod census;
mod durability;
pub mod event;
pub mod metrics;
pub mod store;
pub mod tape;
pub mod tier;
pub mod tree;
pub mod volume;

pub use census::CensusRow;
pub use event::SimEvent;
pub use store::{QueryError, QueryLimits, QueryResult, StoreError, TelemetryStore};
pub use tape::{
    Counts, DemographicTape, TapeError, TapeMismatch, TapeRecorder, TapeRow, compare, shadow_rows,
};
pub use tier::Tier;
pub use tree::{ExtinctCladeSummary, GenotypeTree, Node};

use driftline_core::{GenotypeId, World};

/// Retention and census settings.
///
/// The defaults are placeholders: the Meso and Macro tick lengths are not in the rules yet,
/// and `macro_ticks` should become the core `MACRO_TICK` when it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelemetryConfig {
    /// An extinct genotype that peaked at this many organisms stays in the tree. 0 disables.
    pub keep_abundance: u32,
    /// An extinct genotype that lasted this many ticks stays in the tree. 0 disables.
    pub keep_ticks: u64,
    /// Ticks between census samples; a sample is taken at every tick divisible by it.
    /// 0 turns the census off.
    pub census_interval: u64,
    /// Census rows of this many latest ticks are kept at full resolution.
    pub hot_ticks: u64,
    /// Older census rows keep one sample per window of this many ticks. At least 1.
    pub macro_ticks: u64,
}

impl TelemetryConfig {
    /// Whether the census is sampled after the world reaches `tick`.
    #[must_use]
    pub fn samples_at(&self, tick: u64) -> bool {
        self.census_interval != 0 && tick.is_multiple_of(self.census_interval)
    }
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            keep_abundance: 100,
            keep_ticks: 10_000,
            census_interval: 100,
            hot_ticks: 1_000_000,
            macro_ticks: 10_000,
        }
    }
}

/// The telemetry of one world: its tree, events and census rows.
#[derive(Debug)]
pub struct Telemetry {
    tree: GenotypeTree,
    census: Vec<CensusRow>,
    config: TelemetryConfig,
}

impl Telemetry {
    /// Telemetry for `world` as it is now: its living genotypes are the tree's roots, with
    /// the world's tick as their origin, and a census is taken if that is a sample tick.
    /// Nothing from before that tick is known, so a world already under way has no earlier
    /// parents, births or extinctions in its telemetry.
    #[must_use]
    pub fn new(world: &World, config: TelemetryConfig) -> Self {
        let state = world.state();
        let first_tile = |id: GenotypeId| {
            let found = state
                .tiles
                .iter()
                .position(|t| (0..t.organisms.len()).any(|i| t.organisms.get(i).genotype == id.0));
            found.and_then(|i| u16::try_from(i).ok()).unwrap_or(0)
        };
        let mut telemetry = Self {
            tree: GenotypeTree::from_table(
                &state.genotypes,
                state.tick,
                config.clone(),
                first_tile,
            ),
            census: Vec::new(),
            config,
        };
        telemetry.sample(world);
        telemetry
    }

    /// Steps `world` by `ticks` ticks, feeding every birth to the tree and sampling the
    /// census on schedule.
    pub fn run(&mut self, world: &mut World, ticks: u64) {
        for _ in 0..ticks {
            let tree = &mut self.tree;
            world.step_observed(1, &mut |tick, record| tree.on_birth(tick, record));
            self.sample(world);
        }
    }

    fn sample(&mut self, world: &World) {
        let tick = world.state().tick;
        if self.config.samples_at(tick) {
            self.fold_census(tick, census::sample(tick, &world.state().tiles));
        }
    }

    /// Adds the census rows sampled at `tick` (see [`census::sample`] and
    /// [`TelemetryConfig::samples_at`]) and applies the retention policy at the first sample
    /// in a new macro window. For a host that samples the world itself and folds elsewhere.
    pub fn fold_census(&mut self, tick: u64, rows: Vec<CensusRow>) {
        self.census.extend(rows);
        let c = &self.config;
        // Compact when this sample is in a later macro window than the previous one: samples
        // need not land on the boundary itself.
        let window = c.macro_ticks.max(1);
        if tick / window != tick.saturating_sub(c.census_interval) / window {
            self.census = census::compact(std::mem::take(&mut self.census), tick, c);
        }
    }

    /// The genotype tree and the event log.
    #[must_use]
    pub fn tree(&self) -> &GenotypeTree {
        &self.tree
    }

    /// The tree, for recording events from outside it.
    pub fn tree_mut(&mut self) -> &mut GenotypeTree {
        &mut self.tree
    }

    /// Census rows, in (tick, tile, genotype) order, with the retention policy applied as
    /// of the first sample in the latest sampled macro window.
    #[must_use]
    pub fn census(&self) -> &[CensusRow] {
        &self.census
    }
}
