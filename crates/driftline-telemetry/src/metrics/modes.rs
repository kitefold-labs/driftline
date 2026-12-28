//! The four MODES measures (change, novelty, complexity, ecology) per sub-window, and the
//! flat rule that turns them into the non-plateau check (design doc section 6.2).
//!
//! The design doc names the measures but gives no formulas. These definitions were chosen
//! by a maintainer decision and need a maintainer's review before merge; changing one
//! changes what "non-plateau" means. They are computed from the **Live** census only.
//!
//! A sub-window is `subwindow_ticks` ticks (one Macro Tick), `k` covering
//! `(k * subwindow_ticks, (k + 1) * subwindow_ticks]`. The tick-0 snapshot is the baseline:
//! it belongs to no sub-window, and what it holds is not novel. For each later census step:
//!
//! - **Change:** components whose presence flipped (appeared or vanished) since the step
//!   before. Components are genotypes and genes (by `homology_id`). Summed over the
//!   sub-window's steps.
//! - **Novelty:** components first seen in this step, never seen in any earlier step:
//!   genotypes, genes and species. Summed over the sub-window's steps.
//! - **Complexity:** abundance-weighted mean genome length in genes, as Q16.16 raw bits,
//!   at the sub-window's last step.
//! - **Ecology:** Shannon entropy of genotype abundances in bits, `log2 N - (sum n log2 n) / N`,
//!   as Q16.16 raw bits, at the sub-window's last step. `log2` is [`log2_q16`].
//!
//! # The flat rule
//!
//! Series are first pooled across seeds (summed per sub-window). Change and novelty are
//! flat if the sum over the last half of the sub-windows is 0. Complexity and ecology are
//! flat if the pooled series is constant. The non-plateau row passes only if all four
//! measures are non-flat (section 6.2: all four).

use std::collections::BTreeSet;

use super::MetricsError;
use super::census::{Catalog, Census};

/// The four measures of one run, or pooled over runs: one value per sub-window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Modes {
    /// Components whose presence flipped.
    pub change: Vec<u64>,
    /// Components first seen.
    pub novelty: Vec<u64>,
    /// Mean genome length in genes, Q16.16 raw bits.
    pub complexity: Vec<u64>,
    /// Shannon entropy of genotype abundances in bits, Q16.16 raw bits.
    pub ecology: Vec<u64>,
}

/// `log2(x)` in Q16.16 raw bits, truncated, or `None` for 0. Exact for powers of two. The
/// integer part is the bit length; each fractional bit comes from squaring the mantissa.
#[must_use]
pub fn log2_q16(x: u64) -> Option<u64> {
    if x == 0 {
        return None;
    }
    let k = x.ilog2();
    // The mantissa x / 2^k in [1, 2) as Q31.
    let mut m = if k >= 31 {
        x >> (k - 31)
    } else {
        x << (31 - k)
    };
    let mut bits = u64::from(k) << 16;
    for place in (0..16).rev() {
        let squared = m * m; // Q62, at most (2^32 - 1)^2
        if squared >= 1 << 63 {
            bits |= 1 << place;
            m = squared >> 32;
        } else {
            m = squared >> 31;
        }
    }
    Some(bits)
}

/// Shannon entropy in bits of the abundances, Q16.16 raw bits: `log2 N - (sum n log2 n) / N`
/// with floor division. 0 for no organisms.
///
/// # Errors
/// [`MetricsError::Overflow`].
pub fn entropy_q16(abundances: impl Iterator<Item = u64> + Clone) -> Result<u64, MetricsError> {
    let total = abundances
        .clone()
        .try_fold(0u64, u64::checked_add)
        .ok_or(MetricsError::Overflow)?;
    let Some(log_total) = log2_q16(total) else {
        return Ok(0);
    };
    let mut weighted = 0u64;
    for n in abundances {
        if let Some(l) = log2_q16(n) {
            weighted = n
                .checked_mul(l)
                .and_then(|t| weighted.checked_add(t))
                .ok_or(MetricsError::Overflow)?;
        }
    }
    Ok(log_total.saturating_sub(weighted / total))
}

/// The MODES series of a Live run: `ceil(ticks / subwindow_ticks)` values per measure.
///
/// # Errors
/// [`MetricsError::UnknownGenotype`] or [`MetricsError::Overflow`].
pub fn modes(
    census: &Census,
    catalog: &Catalog,
    subwindow_ticks: u64,
    ticks: u64,
) -> Result<Modes, MetricsError> {
    let subwindow_ticks = subwindow_ticks.max(1);
    let count =
        usize::try_from(ticks.div_ceil(subwindow_ticks)).map_err(|_| MetricsError::Overflow)?;
    let mut out = Modes {
        change: vec![0; count],
        novelty: vec![0; count],
        complexity: vec![0; count],
        ecology: vec![0; count],
    };
    let mut previous: Option<Presence> = None;
    let mut seen = Presence::default();
    for snapshot in census.snapshots().iter().filter(|s| s.tick <= ticks) {
        let abundances = snapshot.abundances();
        let now = Presence::of(&abundances, catalog)?;
        if let (Some(before), true) = (&previous, snapshot.tick > 0) {
            let k = usize::try_from((snapshot.tick - 1) / subwindow_ticks)
                .map_err(|_| MetricsError::Overflow)?;
            let flipped = before.flips(&now);
            let novel = now.new_since(&seen);
            add(&mut out.change, k, flipped)?;
            add(&mut out.novelty, k, novel)?;
            let (weighted, total) =
                abundances.iter().try_fold((0u64, 0u64), |(w, t), (g, n)| {
                    let len = u64::try_from(catalog.genes(*g)?.len())
                        .map_err(|_| MetricsError::Overflow)?;
                    Ok::<_, MetricsError>((
                        n.checked_mul(len)
                            .and_then(|x| w.checked_add(x))
                            .ok_or(MetricsError::Overflow)?,
                        t.checked_add(*n).ok_or(MetricsError::Overflow)?,
                    ))
                })?;
            if let Some(slot) = out.complexity.get_mut(k) {
                *slot = weighted
                    .checked_mul(1 << 16)
                    .ok_or(MetricsError::Overflow)?
                    .checked_div(total)
                    .unwrap_or(0);
            }
            if let Some(slot) = out.ecology.get_mut(k) {
                *slot = entropy_q16(abundances.values().copied())?;
            }
        }
        seen.absorb(&now);
        previous = Some(now);
    }
    Ok(out)
}

fn add(series: &mut [u64], k: usize, value: u64) -> Result<(), MetricsError> {
    if let Some(slot) = series.get_mut(k) {
        *slot = slot.checked_add(value).ok_or(MetricsError::Overflow)?;
    }
    Ok(())
}

/// Which genotypes, genes and species are present at a step.
#[derive(Debug, Default)]
struct Presence {
    genotypes: BTreeSet<u32>,
    genes: BTreeSet<u64>,
    species: BTreeSet<u32>,
}

impl Presence {
    fn of(
        abundances: &std::collections::BTreeMap<u32, u64>,
        catalog: &Catalog,
    ) -> Result<Self, MetricsError> {
        let mut presence = Self::default();
        for genotype in abundances.keys() {
            presence.genotypes.insert(*genotype);
            presence.species.insert(catalog.species(*genotype)?);
            presence.genes.extend(catalog.genes(*genotype)?);
        }
        Ok(presence)
    }

    /// Genotypes and genes present in exactly one of the two.
    fn flips(&self, other: &Self) -> u64 {
        let count = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        count(
            self.genotypes
                .symmetric_difference(&other.genotypes)
                .count(),
        )
        .saturating_add(count(self.genes.symmetric_difference(&other.genes).count()))
    }

    /// Genotypes, genes and species of `self` that `seen` has never held.
    fn new_since(&self, seen: &Self) -> u64 {
        let count = |n: usize| u64::try_from(n).unwrap_or(u64::MAX);
        count(self.genotypes.difference(&seen.genotypes).count())
            .saturating_add(count(self.genes.difference(&seen.genes).count()))
            .saturating_add(count(self.species.difference(&seen.species).count()))
    }

    fn absorb(&mut self, other: &Self) {
        self.genotypes.extend(&other.genotypes);
        self.genes.extend(&other.genes);
        self.species.extend(&other.species);
    }
}

impl Modes {
    /// The sum over runs, per sub-window.
    ///
    /// # Errors
    /// [`MetricsError::Mismatch`] if the runs differ in length or there are none, and
    /// [`MetricsError::Overflow`].
    pub fn pool<'a>(runs: impl IntoIterator<Item = &'a Self>) -> Result<Self, MetricsError> {
        let mut pooled: Option<Self> = None;
        for run in runs {
            let Some(total) = pooled.as_mut() else {
                pooled = Some(run.clone());
                continue;
            };
            let same = total.change.len() == run.change.len()
                && total.novelty.len() == run.novelty.len()
                && total.complexity.len() == run.complexity.len()
                && total.ecology.len() == run.ecology.len();
            if !same {
                return Err(MetricsError::Mismatch("sub-window counts differ".into()));
            }
            for (sum, one) in [
                (&mut total.change, &run.change),
                (&mut total.novelty, &run.novelty),
                (&mut total.complexity, &run.complexity),
                (&mut total.ecology, &run.ecology),
            ] {
                for (a, b) in sum.iter_mut().zip(one) {
                    *a = a.checked_add(*b).ok_or(MetricsError::Overflow)?;
                }
            }
        }
        pooled.ok_or_else(|| MetricsError::Mismatch("no runs to pool".into()))
    }

    /// Which of `[change, novelty, complexity, ecology]` are flat, by the flat rule in the
    /// module docs. Call it on pooled series.
    #[must_use]
    pub fn flat(&self) -> [bool; 4] {
        let dead_last_half = |s: &[u64]| s[s.len() / 2..].iter().all(|v| *v == 0);
        let constant = |s: &[u64]| s.windows(2).all(|w| w[0] == w[1]);
        [
            dead_last_half(&self.change),
            dead_last_half(&self.novelty),
            constant(&self.complexity),
            constant(&self.ecology),
        ]
    }
}
