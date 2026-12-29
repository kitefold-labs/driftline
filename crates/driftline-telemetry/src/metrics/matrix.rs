//! The Ecological Health Matrix (design doc sections 6.2 and 10): the adaptive-signal row
//! per tier and component type, the non-plateau row per MODES measure, and the raw numbers
//! per seed and window.
//!
//! # Verdicts
//!
//! Each adaptive row is `Pass` or `Fail` by the pre-registered test and effect size
//! ([`protocol`](super::protocol)), or `NotAvailable` for a tier that does not exist yet
//! (Meso). The overall adaptive verdict is `Fail` if any available row fails, else
//! `NotAvailable` if any row is unavailable, else `Pass`. So it can never read as a pass
//! while Meso is missing. A matrix whose parameters are not the protocol's
//! ([`Provenance::NonProtocol`]) reports `NotScored` for both overall verdicts: its per-row
//! numbers are filled in, but it is not a benchmark result.
//!
//! The rows for metabolic diversity, complexity efficiency and the stability band are
//! `NotComputed`: their metrics are not defined yet.

use std::fmt::Write;

use super::MetricsError;
use super::activity::{ComponentActivity, WindowActivity};
use super::modes::Modes;
use super::protocol::{ALPHA_DENOMINATOR, EFFECT_PERCENT, RunParams, STATISTIC, TEST};
use super::stats::{PairedResult, paired};
use crate::Tier;

/// Whether a matrix is a scored result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provenance {
    /// Made with the pre-registered protocol parameters.
    Protocol,
    /// Made with other parameters (a test build). Never a scored result.
    NonProtocol {
        /// Ticks per run.
        ticks: u64,
        /// Paired seeds.
        seed_count: u32,
    },
}

/// The verdict of a row or of a whole matrix section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The test passed.
    Pass,
    /// The test ran and did not pass.
    Fail,
    /// The row's tier cannot be computed yet.
    NotAvailable,
    /// The row's metric is not defined yet.
    NotComputed,
    /// The result is not a protocol run, so it is not scored.
    NotScored,
}

impl Verdict {
    /// The name used in JSON.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::NotAvailable => "not_available",
            Self::NotComputed => "not_computed",
            Self::NotScored => "not_scored",
        }
    }
}

/// A component type whose activity is tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    /// Whole genotypes.
    Genotype,
    /// Genes, by `homology_id`.
    Gene,
}

impl Component {
    /// The name used in JSON.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Genotype => "genotype",
            Self::Gene => "gene",
        }
    }
}

/// A MODES measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    /// Components whose presence flipped.
    Change,
    /// Components first seen.
    Novelty,
    /// Mean genome length.
    Complexity,
    /// Shannon entropy of genotype abundances.
    Ecology,
}

impl Measure {
    /// The name used in JSON.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Change => "change",
            Self::Novelty => "novelty",
            Self::Complexity => "complexity",
            Self::Ecology => "ecology",
        }
    }
}

/// What one seed's Live and Shadow runs measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedRun {
    /// The seed.
    pub seed: u64,
    /// Ticks the run covered.
    pub ticks: u64,
    /// Activity of the Live run.
    pub live: ComponentActivity,
    /// Activity of the Shadow run.
    pub shadow: ComponentActivity,
    /// MODES of the Live run.
    pub modes: Modes,
}

/// The adaptive-signal row of one tier and component type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdaptiveRow {
    /// The tier.
    pub tier: Tier,
    /// The component type.
    pub component: Component,
    /// `Pass`, `Fail` or `NotAvailable`.
    pub verdict: Verdict,
    /// The test and effect size, if the row could be computed.
    pub result: Option<PairedResult>,
}

/// The non-plateau row of one MODES measure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeasureRow {
    /// The measure.
    pub measure: Measure,
    /// Whether the pooled series is flat.
    pub flat: bool,
    /// `Pass` if not flat, else `Fail`.
    pub verdict: Verdict,
    /// The pooled series, one value per sub-window.
    pub series: Vec<u64>,
}

/// The Ecological Health Matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthMatrix {
    /// Whether this is a scored protocol result.
    pub provenance: Provenance,
    /// Ticks per run (the benchmark window).
    pub ticks: u64,
    /// Paired seeds, `1..=seed_count`.
    pub seed_count: u32,
    /// The adaptive row per tier and component type.
    pub adaptive: Vec<AdaptiveRow>,
    /// The overall adaptive verdict.
    pub adaptive_verdict: Verdict,
    /// The non-plateau row per MODES measure.
    pub non_plateau: Vec<MeasureRow>,
    /// The overall non-plateau verdict.
    pub non_plateau_verdict: Verdict,
    /// Rows whose metrics are not defined yet.
    pub not_computed: Vec<&'static str>,
    /// The raw per-window numbers of every seed.
    pub seeds: Vec<SeedRun>,
}

/// Builds the matrix from the runs of seeds `1..=params.seed_count`, in any order.
///
/// # Errors
/// [`MetricsError::SeedSet`] if the seeds are not exactly that set,
/// [`MetricsError::Mismatch`] if a run's ticks or window counts do not fit `params`,
/// [`MetricsError::TooManySeeds`] and [`MetricsError::Overflow`] from the test.
pub fn build_matrix(runs: &[SeedRun], params: &RunParams) -> Result<HealthMatrix, MetricsError> {
    let seeds = checked_runs(runs, params)?;
    let provenance = params.provenance();
    let adaptive = adaptive_rows(&seeds)?;
    let non_plateau = non_plateau_rows(Modes::pool(seeds.iter().map(|r| &r.modes))?);
    let verdict_of = |rows: &[Verdict]| {
        if provenance == Provenance::Protocol {
            overall(rows)
        } else {
            Verdict::NotScored
        }
    };
    let adaptive_verdicts: Vec<Verdict> = adaptive.iter().map(|r| r.verdict).collect();
    let plateau_verdicts: Vec<Verdict> = non_plateau.iter().map(|r| r.verdict).collect();
    Ok(HealthMatrix {
        provenance,
        ticks: params.ticks(),
        seed_count: params.seed_count(),
        adaptive_verdict: verdict_of(&adaptive_verdicts),
        non_plateau_verdict: verdict_of(&plateau_verdicts),
        adaptive,
        non_plateau,
        not_computed: vec![
            "metabolic_diversity",
            "complexity_efficiency",
            "stability_band",
        ],
        seeds,
    })
}

/// The runs sorted by seed, after checking that they are exactly the seeds of `params`, each
/// with its ticks, one window and the sub-window count.
fn checked_runs(runs: &[SeedRun], params: &RunParams) -> Result<Vec<SeedRun>, MetricsError> {
    let mut seeds: Vec<SeedRun> = runs.to_vec();
    seeds.sort_by_key(|r| r.seed);
    if params.seed_count() == 0 || !seeds.iter().map(|r| r.seed).eq(params.seeds()) {
        return Err(MetricsError::SeedSet);
    }
    let windows = usize::from(params.ticks() > 0);
    let sub = usize::try_from(params.ticks().div_ceil(params.subwindow_ticks().max(1)))
        .map_err(|_| MetricsError::Overflow)?;
    for run in &seeds {
        let fits = run.ticks == params.ticks()
            && [&run.live, &run.shadow]
                .iter()
                .all(|a| a.genotypes.len() == windows && a.genes.len() == windows)
            && run.modes.change.len() == sub
            && run.modes.novelty.len() == sub
            && run.modes.complexity.len() == sub
            && run.modes.ecology.len() == sub;
        if !fits {
            return Err(MetricsError::Mismatch(format!(
                "seed {} has other ticks or window counts than {} ticks",
                run.seed,
                params.ticks()
            )));
        }
    }
    Ok(seeds)
}

/// `Fail` if any row failed, else `NotAvailable` if any is unavailable, else `Pass`.
fn overall(rows: &[Verdict]) -> Verdict {
    if rows.contains(&Verdict::Fail) {
        Verdict::Fail
    } else if rows.contains(&Verdict::NotAvailable) {
        Verdict::NotAvailable
    } else {
        Verdict::Pass
    }
}

/// The Micro rows from the paired totals at each seed's last window, and the Meso rows,
/// which cannot be computed because Meso is not built.
fn adaptive_rows(seeds: &[SeedRun]) -> Result<Vec<AdaptiveRow>, MetricsError> {
    let total = |a: &ComponentActivity, component: Component| -> u64 {
        let windows = match component {
            Component::Genotype => &a.genotypes,
            Component::Gene => &a.genes,
        };
        windows.last().map_or(0, |w| w.total_activity)
    };
    let mut rows = Vec::new();
    for component in [Component::Genotype, Component::Gene] {
        let live: Vec<u64> = seeds.iter().map(|r| total(&r.live, component)).collect();
        let shadow: Vec<u64> = seeds.iter().map(|r| total(&r.shadow, component)).collect();
        let result = paired(&live, &shadow)?;
        rows.push(AdaptiveRow {
            tier: Tier::Micro,
            component,
            verdict: if result.passes() {
                Verdict::Pass
            } else {
                Verdict::Fail
            },
            result: Some(result),
        });
    }
    for component in [Component::Genotype, Component::Gene] {
        rows.push(AdaptiveRow {
            tier: Tier::Meso,
            component,
            verdict: Verdict::NotAvailable,
            result: None,
        });
    }
    Ok(rows)
}

/// One row per measure: `Pass` if the pooled series is not flat.
fn non_plateau_rows(pooled: Modes) -> Vec<MeasureRow> {
    let flat = pooled.flat();
    [
        (Measure::Change, pooled.change),
        (Measure::Novelty, pooled.novelty),
        (Measure::Complexity, pooled.complexity),
        (Measure::Ecology, pooled.ecology),
    ]
    .into_iter()
    .zip(flat)
    .map(|((measure, series), flat)| MeasureRow {
        measure,
        flat,
        verdict: if flat { Verdict::Fail } else { Verdict::Pass },
        series,
    })
    .collect()
}

fn adaptive_json(row: &AdaptiveRow) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "    {{\"tier\": \"{}\", \"component\": \"{}\", \"verdict\": \"{}\"",
        row.tier.name(),
        row.component.name(),
        row.verdict.name()
    );
    if let Some(p) = row.result {
        let _ = write!(
            out,
            ", \"pairs\": {}, \"tail\": {}, \"positive_rank_sum2\": {}, \
             \"median_difference\": {}, \"shadow_median\": {}, \"effect_ok\": {}, \
             \"significant\": {}",
            p.test.pairs,
            p.test.tail,
            p.test.positive_rank_sum2,
            p.median_difference,
            p.shadow_median,
            p.effect_ok,
            p.test.significant()
        );
    }
    out.push('}');
    out
}

fn measure_json(row: &MeasureRow) -> String {
    format!(
        "    {{\"measure\": \"{}\", \"flat\": {}, \"verdict\": \"{}\", \"series\": {:?}}}",
        row.measure.name(),
        row.flat,
        row.verdict.name(),
        row.series
    )
}

fn windows_json(windows: &[WindowActivity]) -> String {
    let items: Vec<String> = windows
        .iter()
        .map(|w| {
            format!(
                "{{\"window_end\": {}, \"total_activity\": {}, \"new_activity\": {}, \
                 \"active_components\": {}}}",
                w.window_end, w.total_activity, w.new_activity, w.active_components
            )
        })
        .collect();
    format!("[{}]", items.join(", "))
}

fn seed_json(run: &SeedRun) -> String {
    format!(
        "    {{\"seed\": {}, \"live\": {{\"genotype\": {}, \"gene\": {}}}, \
         \"shadow\": {{\"genotype\": {}, \"gene\": {}}}}}",
        run.seed,
        windows_json(&run.live.genotypes),
        windows_json(&run.live.genes),
        windows_json(&run.shadow.genotypes),
        windows_json(&run.shadow.genes)
    )
}

impl HealthMatrix {
    /// The matrix as JSON, written by hand (no floats, no serde).
    #[must_use]
    pub fn to_json(&self) -> String {
        let provenance = match self.provenance {
            Provenance::Protocol => "{\"kind\": \"protocol\"}".to_owned(),
            Provenance::NonProtocol { ticks, seed_count } => format!(
                "{{\"kind\": \"non_protocol\", \"ticks\": {ticks}, \"seed_count\": {seed_count}}}"
            ),
        };
        let join = |rows: Vec<String>| rows.join(",\n");
        let not_computed: Vec<String> = self
            .not_computed
            .iter()
            .map(|n| format!("\"{n}\""))
            .collect();
        let mut out = String::new();
        let _ = write!(
            out,
            "{{\n  \"provenance\": {provenance},\n  \"protocol\": {{\"test\": \"{TEST}\", \
             \"statistic\": \"{STATISTIC}\", \"effect_percent\": {EFFECT_PERCENT}, \
             \"alpha_denominator\": {ALPHA_DENOMINATOR}}},\n  \"ticks\": {},\n  \
             \"seed_count\": {},\n  \"adaptive_verdict\": \"{}\",\n  \
             \"non_plateau_verdict\": \"{}\",\n  \"adaptive\": [\n{}\n  ],\n  \
             \"non_plateau\": [\n{}\n  ],\n  \"not_computed\": [{}],\n  \"seeds\": [\n{}\n  ]\n}}",
            self.ticks,
            self.seed_count,
            self.adaptive_verdict.name(),
            self.non_plateau_verdict.name(),
            join(self.adaptive.iter().map(adaptive_json).collect()),
            join(self.non_plateau.iter().map(measure_json).collect()),
            not_computed.join(", "),
            join(self.seeds.iter().map(seed_json).collect()),
        );
        out
    }
}
