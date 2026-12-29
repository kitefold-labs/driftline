//! The pre-registered protocol of the adaptive-signal test (design doc section 6.2:
//! "with the test, effect-size threshold and seed count fixed in advance").
//!
//! **Only maintainers may change anything in this file.** The design doc gives no test,
//! effect size or seed count, so these were fixed by a maintainer decision before any
//! benchmark ran. Changing them after seeing results defeats "fixed in advance": do not
//! tune them. A test pins every value.
//!
//! - **Test:** one-sided paired Wilcoxon signed-rank, exact distribution, integers only
//!   ([`stats`](super::stats)). Zero differences are dropped.
//! - **Statistic per seed:** total activity at the window end, Live minus Shadow, per tier
//!   and per component type.
//! - **Effect size:** the median paired difference is at least [`EFFECT_PERCENT`] percent
//!   of the Shadow median (and above zero).
//! - **Seeds:** [`SEED_COUNT`] paired public seeds, `1..=SEED_COUNT`. Held-out seeds belong
//!   to CI (section 6.2) and are never scored here.
//! - **Alpha:** p < 1/[`ALPHA_DENOMINATOR`].
//! - **Window:** [`WINDOW_TICKS`] ticks, in sub-windows of [`SUBWINDOW_TICKS`] (one Macro
//!   Tick), with a census every [`CENSUS_INTERVAL`] ticks (one Meso Tick).

use super::matrix::Provenance;

/// The test, for the record.
pub const TEST: &str = "one-sided paired Wilcoxon signed-rank, exact, zero differences dropped";
/// The statistic, for the record.
pub const STATISTIC: &str = "total activity at the window end, Live minus Shadow";
/// Minimum effect: the median paired difference, as a percent of the Shadow median.
pub const EFFECT_PERCENT: u64 = 10;
/// Paired public seeds: `1..=SEED_COUNT`.
pub const SEED_COUNT: u32 = 20;
/// The alpha level is `1 / ALPHA_DENOMINATOR`; a test passes if p is below it.
pub const ALPHA_DENOMINATOR: u64 = 100;
/// Ticks of the benchmark window (design doc section 10).
pub const WINDOW_TICKS: u64 = 100_000;
/// Ticks of a MODES sub-window: one Macro Tick.
pub const SUBWINDOW_TICKS: u64 = 10_000;
/// Ticks between census snapshots: one Meso Tick.
pub const CENSUS_INTERVAL: u64 = 100;

/// How long and how many seeds a benchmark runs. [`RunParams::protocol`] is the only
/// scored value; any other can be made only with the `test-protocol` feature.
///
/// Without that feature the override constructor does not exist:
#[cfg_attr(not(feature = "test-protocol"), doc = "```compile_fail,E0599")]
#[cfg_attr(
    not(feature = "test-protocol"),
    doc = "driftline_telemetry::metrics::RunParams::overridden(10, 2);"
)]
#[cfg_attr(not(feature = "test-protocol"), doc = "```")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunParams {
    ticks: u64,
    seed_count: u32,
    subwindow_ticks: u64,
    census_interval: u64,
}

impl RunParams {
    /// The pre-registered protocol: the constants above.
    #[must_use]
    pub const fn protocol() -> Self {
        Self {
            ticks: WINDOW_TICKS,
            seed_count: SEED_COUNT,
            subwindow_ticks: SUBWINDOW_TICKS,
            census_interval: CENSUS_INTERVAL,
        }
    }

    /// Tiny parameters for tests: `ticks` ticks and seeds `1..=seed_count`, with ten
    /// sub-windows and a census at most every 100 ticks. The result is not scored: a matrix
    /// built from it is [`Provenance::NonProtocol`].
    ///
    /// Only built with the `test-protocol` feature, so a release build always runs the
    /// protocol. Never enable that feature in a release build.
    #[cfg(feature = "test-protocol")]
    #[must_use]
    pub fn overridden(ticks: u64, seed_count: u32) -> Self {
        let subwindow_ticks = (ticks / 10).max(1);
        Self {
            ticks,
            seed_count,
            subwindow_ticks,
            census_interval: CENSUS_INTERVAL.min(subwindow_ticks),
        }
    }

    /// Ticks of the benchmark window, which is also the length of a run.
    #[must_use]
    pub const fn ticks(&self) -> u64 {
        self.ticks
    }

    /// How many paired seeds run.
    #[must_use]
    pub const fn seed_count(&self) -> u32 {
        self.seed_count
    }

    /// Ticks of a MODES sub-window.
    #[must_use]
    pub const fn subwindow_ticks(&self) -> u64 {
        self.subwindow_ticks
    }

    /// Ticks between census snapshots.
    #[must_use]
    pub const fn census_interval(&self) -> u64 {
        self.census_interval
    }

    /// The seeds, `1..=seed_count`.
    pub fn seeds(&self) -> impl Iterator<Item = u64> {
        1..=u64::from(self.seed_count)
    }

    /// Whether a result made with these parameters is scored. Derived here, never given by
    /// a caller.
    #[must_use]
    pub fn provenance(&self) -> Provenance {
        if *self == Self::protocol() {
            Provenance::Protocol
        } else {
            Provenance::NonProtocol {
                ticks: self.ticks,
                seed_count: self.seed_count,
            }
        }
    }
}
