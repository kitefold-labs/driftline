//! Evolutionary-activity and MODES metrics, and the Ecological Health Matrix built from
//! them (design doc sections 4.8, 6.2 and 10).
//!
//! Everything here is pure and integer-only: counts and activity are `u64`, ratios are
//! Q16.16 raw bits (`value * 65536`) with floor division, and collections are sorted, so
//! equal input gives equal bytes. Nothing here does I/O except [`run_benchmark`], which
//! runs worlds.
//!
//! # Pieces
//!
//! - [`census`]: [`CensusBuilder`] folds founders and the birth and death records of one
//!   run into a [`Census`], one snapshot every `census_interval` ticks. Live and Shadow
//!   runs use the same builder, so the two censuses carry no builder bias.
//! - [`activity`]: Bedau-style evolutionary activity of genotypes and of genes (by
//!   `homology_id`), per benchmark window.
//! - [`modes`]: the four MODES measures per sub-window, and the pooled flat rule.
//! - [`protocol`]: the pre-registered test, statistic, effect size, seed count and window.
//! - [`stats`]: the exact one-sided paired Wilcoxon signed-rank test and the effect size.
//! - [`matrix`]: [`HealthMatrix`] and [`build_matrix`].
//! - the runner: [`run_seed`] and [`run_benchmark`], which produce the inputs for the
//!   matrix by running a world and its neutral shadow.

pub mod activity;
pub mod census;
pub mod matrix;
pub mod modes;
pub mod protocol;
mod runner;
pub mod stats;

use std::fmt;

use driftline_core::{ShadowError, WorldError};

use crate::TapeError;

pub use activity::{ComponentActivity, WindowActivity};
pub use census::{Catalog, Census, CensusBuilder, Snapshot};
pub use matrix::{
    AdaptiveRow, Component, HealthMatrix, Measure, MeasureRow, Provenance, SeedRun, Verdict,
    build_matrix,
};
pub use modes::Modes;
pub use protocol::RunParams;
pub use runner::{run_benchmark, run_seed, shadow_tree_config};

/// Why a metric could not be computed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetricsError {
    /// The census builder was given events out of order or a death with no organism, or
    /// was built with an interval of 0.
    Census(String),
    /// A census names a genotype the catalog does not know.
    UnknownGenotype(u32),
    /// A count, activity or statistic overflowed 64 bits.
    Overflow,
    /// Too many paired seeds for the exact test's 64-bit counts.
    TooManySeeds(u32),
    /// The seeds of a run are not exactly `1..=seed_count`, or `seed_count` is 0.
    SeedSet,
    /// A seed's run does not match the parameters (ticks or window count).
    Mismatch(String),
    /// The world could not be built.
    World(WorldError),
    /// The shadow run or the tape-to-shadow mapping failed.
    Shadow(ShadowError),
    /// The live tape could not be recorded.
    Tape(TapeError),
    /// A worker thread stopped before it returned its result.
    Worker,
}

impl fmt::Display for MetricsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Census(why) => write!(f, "census: {why}"),
            Self::UnknownGenotype(id) => write!(f, "genotype {id} is not in the catalog"),
            Self::Overflow => f.write_str("a metric overflowed 64 bits"),
            Self::TooManySeeds(n) => write!(
                f,
                "{n} seeds is more than the exact test's 64-bit counts can hold ({})",
                stats::MAX_PAIRS
            ),
            Self::SeedSet => f.write_str("the seeds are not exactly 1 to the seed count"),
            Self::Mismatch(why) => write!(f, "a seed's run does not match the parameters: {why}"),
            Self::World(e) => write!(f, "cannot build the world: {e}"),
            Self::Shadow(e) => write!(f, "shadow run: {e}"),
            Self::Tape(e) => write!(f, "live tape: {e}"),
            Self::Worker => f.write_str("a benchmark worker thread stopped"),
        }
    }
}

impl std::error::Error for MetricsError {}

#[cfg(test)]
mod tests;
