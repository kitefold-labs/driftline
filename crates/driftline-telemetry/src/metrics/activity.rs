//! Evolutionary activity (Bedau-style) of genotypes and of genes, from the census.
//!
//! For a component `c` (a genotype id, or a gene's `homology_id`) let `n_c(t)` be its
//! abundance at census step `t`: a genotype's census count, or for a gene the sum of the
//! counts of the genotypes that carry it. Its activity is
//! `a_c(t) = a_c(t - 1) + n_c(t)` while `n_c(t) > 0`, and it resets to 0 when the component
//! goes extinct, so a reappearance starts a new history. There is no neutral threshold: the
//! Live-minus-Shadow paired difference is the neutral correction.
//!
//! A window is `window_ticks` ticks, `w` covering `(w * window_ticks, (w + 1) * window_ticks]`.
//! Activity builds up from the first snapshot (tick 0) and carries across windows. For each
//! window the report holds the total activity at its last census step, the new activity
//! (the sum of `n_c(t)` over the window's steps) and the number of active components at that
//! last step. A window with no census step reports zeros.
//!
//! # Genes in a tree fed with deaths
//!
//! The gene lists of a Shadow run come from a [`GenotypeTree`](crate::GenotypeTree) that
//! receives the shadow's deaths through `on_release`. Such a tree must be built with
//! `TelemetryConfig.keep_abundance = 1`, and fed deaths and births in the order the
//! shadow's sink delivers them. With the normal config the tree can prune an extinct
//! genotype, and a later birth of the same genome (`is_new` false, no genome in the record)
//! panics. With `keep_abundance = 1` every extinct node stays, with its genome. The cost: a
//! shadow tree keeps every genome of its run in memory, once per seed running in parallel.

use std::collections::BTreeMap;

use super::MetricsError;
use super::census::{Catalog, Census};

/// The activity of one component type in one window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowActivity {
    /// The last tick of the window.
    pub window_end: u64,
    /// Sum of `a_c` over components at the window's last census step.
    pub total_activity: u64,
    /// Sum of `n_c(t)` over the window's census steps.
    pub new_activity: u64,
    /// Components present at the window's last census step.
    pub active_components: u32,
}

/// Genotype and gene activity of one run, per window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentActivity {
    /// Activity of genotypes.
    pub genotypes: Vec<WindowActivity>,
    /// Activity of genes by `homology_id`.
    pub genes: Vec<WindowActivity>,
}

/// Both component types of a run, from its `census` and `catalog`, in windows of
/// `window_ticks` up to `ticks`.
///
/// # Errors
/// [`MetricsError::UnknownGenotype`] or [`MetricsError::Overflow`].
pub fn component_activity(
    census: &Census,
    catalog: &Catalog,
    window_ticks: u64,
    ticks: u64,
) -> Result<ComponentActivity, MetricsError> {
    let steps = census
        .snapshots()
        .iter()
        .filter(|s| s.tick <= ticks)
        .map(|s| (s.tick, s.abundances()));
    let genotypes = activity(steps.clone().map(Ok), window_ticks, ticks)?;
    let genes = activity(
        steps.map(|(tick, n)| catalog.gene_abundances(&n).map(|g| (tick, g))),
        window_ticks,
        ticks,
    )?;
    Ok(ComponentActivity { genotypes, genes })
}

/// Activity of a component type from its abundance at each step: `(tick, abundances)`, or
/// an error that stops the fold.
fn activity<K: Ord + Copy>(
    steps: impl Iterator<Item = Result<(u64, BTreeMap<K, u64>), MetricsError>>,
    window_ticks: u64,
    ticks: u64,
) -> Result<Vec<WindowActivity>, MetricsError> {
    let window_ticks = window_ticks.max(1);
    let windows =
        usize::try_from(ticks.div_ceil(window_ticks)).map_err(|_| MetricsError::Overflow)?;
    let mut report: Vec<WindowActivity> = (1..=windows)
        .map(|w| WindowActivity {
            window_end: (u64::try_from(w).unwrap_or(u64::MAX))
                .saturating_mul(window_ticks)
                .min(ticks),
            ..WindowActivity::default()
        })
        .collect();
    let mut running: BTreeMap<K, u64> = BTreeMap::new();
    for step in steps {
        let (tick, abundance) = step?;
        let mut next = BTreeMap::new();
        let mut step_total = 0u64;
        for (component, n) in &abundance {
            let a = running
                .get(component)
                .copied()
                .unwrap_or(0)
                .checked_add(*n)
                .ok_or(MetricsError::Overflow)?;
            next.insert(*component, a);
            step_total = step_total.checked_add(*n).ok_or(MetricsError::Overflow)?;
        }
        running = next;
        if tick == 0 {
            continue;
        }
        let w = usize::try_from((tick - 1) / window_ticks).map_err(|_| MetricsError::Overflow)?;
        let Some(slot) = report.get_mut(w) else {
            continue;
        };
        slot.new_activity = slot
            .new_activity
            .checked_add(step_total)
            .ok_or(MetricsError::Overflow)?;
        slot.total_activity = running
            .values()
            .try_fold(0u64, |sum, a| sum.checked_add(*a))
            .ok_or(MetricsError::Overflow)?;
        slot.active_components =
            u32::try_from(running.len()).map_err(|_| MetricsError::Overflow)?;
    }
    Ok(report)
}
