//! The exact one-sided paired Wilcoxon signed-rank test and the effect size, in integers.
//!
//! Ranks of tied magnitudes are averaged and kept doubled, so they stay integers: tied
//! positions `lo..=hi` (1-based) all get `lo + hi`. The sum of all doubled ranks of `n`
//! non-zero pairs is `n * (n + 1)`. The p-value is the share of the `2^n` sign patterns
//! whose doubled positive-rank sum is at least the observed one, counted by a DP over rank
//! sums, so it is exact with ties.

use super::MetricsError;
use super::protocol::{ALPHA_DENOMINATOR, EFFECT_PERCENT};

/// The most non-zero pairs the exact test takes: `tail * ALPHA_DENOMINATOR` and `2^n` must
/// fit in a `u64`.
pub const MAX_PAIRS: u32 = 56;

/// The outcome of the signed-rank test on a set of paired differences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RankTest {
    /// Non-zero differences; zero differences are dropped.
    pub pairs: u32,
    /// Doubled sum of the ranks of the positive differences.
    pub positive_rank_sum2: u64,
    /// Sign patterns with a doubled positive rank sum at least as large. The one-sided
    /// p-value is `tail / 2^pairs`.
    pub tail: u64,
}

impl RankTest {
    /// Whether p is below `1 / ALPHA_DENOMINATOR`: `tail * ALPHA_DENOMINATOR < 2^pairs`.
    #[must_use]
    pub fn significant(&self) -> bool {
        self.tail
            .checked_mul(ALPHA_DENOMINATOR)
            .is_some_and(|scaled| scaled < 1u64 << self.pairs)
    }
}

/// The exact one-sided test that `diffs` lean positive.
///
/// # Errors
/// [`MetricsError::TooManySeeds`] if more than [`MAX_PAIRS`] differences are non-zero.
///
/// # Panics
/// Never in practice: the conversions it expects are bounded by [`MAX_PAIRS`].
pub fn signed_rank(diffs: &[i64]) -> Result<RankTest, MetricsError> {
    let mut nonzero: Vec<i64> = diffs.iter().copied().filter(|d| *d != 0).collect();
    let pairs = u32::try_from(nonzero.len()).unwrap_or(u32::MAX);
    if pairs > MAX_PAIRS {
        return Err(MetricsError::TooManySeeds(pairs));
    }
    nonzero.sort_by_key(|d| d.unsigned_abs());
    let mut observed = 0u64;
    let mut doubled: Vec<u64> = Vec::with_capacity(nonzero.len());
    let mut start = 0;
    while start < nonzero.len() {
        let size = nonzero[start].unsigned_abs();
        let end = nonzero[start..]
            .iter()
            .position(|d| d.unsigned_abs() != size)
            .map_or(nonzero.len(), |p| start + p);
        // Positions start+1 ..= end, doubled average.
        let rank2 = u64::try_from(start + 1 + end).expect("at most 56 pairs");
        for d in &nonzero[start..end] {
            doubled.push(rank2);
            if *d > 0 {
                observed += rank2;
            }
        }
        start = end;
    }
    let total = u64::from(pairs) * (u64::from(pairs) + 1);
    let mut counts = vec![0u64; usize::try_from(total).expect("total is at most 3,192") + 1];
    counts[0] = 1;
    for rank2 in doubled {
        let r = usize::try_from(rank2).expect("rank is small");
        for sum in (r..counts.len()).rev() {
            counts[sum] += counts[sum - r];
        }
    }
    let tail = counts[usize::try_from(observed).expect("sum is small")..]
        .iter()
        .sum();
    Ok(RankTest {
        pairs,
        positive_rank_sum2: observed,
        tail,
    })
}

/// The lower middle element: index `(n - 1) / 2` of the sorted values. `None` if empty.
#[must_use]
pub fn lower_median<T: Copy + Ord>(values: &[T]) -> Option<T> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted.get(sorted.len().checked_sub(1)? / 2).copied()
}

/// Everything the adaptive test reports for one tier and component type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairedResult {
    /// The signed-rank test of Live minus Shadow.
    pub test: RankTest,
    /// Lower median of the paired differences, zeros included.
    pub median_difference: i64,
    /// Lower median of the Shadow values.
    pub shadow_median: u64,
    /// Whether the median difference is positive and at least [`EFFECT_PERCENT`] percent of
    /// the Shadow median.
    pub effect_ok: bool,
}

impl PairedResult {
    /// Both the test and the effect size pass.
    #[must_use]
    pub fn passes(&self) -> bool {
        self.test.significant() && self.effect_ok
    }
}

/// Tests paired `live` and `shadow` values (one pair per seed).
///
/// # Errors
/// [`MetricsError::Overflow`] if a value or the effect product does not fit an `i64`, and
/// [`MetricsError::SeedSet`] if the slices differ in length or are empty.
pub fn paired(live: &[u64], shadow: &[u64]) -> Result<PairedResult, MetricsError> {
    if live.len() != shadow.len() || live.is_empty() {
        return Err(MetricsError::SeedSet);
    }
    let signed = |v: u64| i64::try_from(v).map_err(|_| MetricsError::Overflow);
    let diffs = live
        .iter()
        .zip(shadow)
        .map(|(l, s)| {
            signed(*l)?
                .checked_sub(signed(*s)?)
                .ok_or(MetricsError::Overflow)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let test = signed_rank(&diffs)?;
    let median_difference = lower_median(&diffs).ok_or(MetricsError::SeedSet)?;
    let shadow_median = lower_median(shadow).ok_or(MetricsError::SeedSet)?;
    let needed = signed(shadow_median)?
        .checked_mul(i64::try_from(EFFECT_PERCENT).map_err(|_| MetricsError::Overflow)?)
        .ok_or(MetricsError::Overflow)?;
    let have = median_difference
        .checked_mul(100)
        .ok_or(MetricsError::Overflow)?;
    Ok(PairedResult {
        test,
        median_difference,
        shadow_median,
        effect_ok: median_difference > 0 && have >= needed,
    })
}
