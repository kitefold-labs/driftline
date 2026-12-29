//! `driftline-cli shadow`: runs a seeded world, then its neutral shadow control, and
//! compares their demographic tapes (design doc section 4.8). The comparison itself,
//! [`compare_runs`], is shared with the server's `RunShadowControl`.

use driftline_core::rules::Rules;
use driftline_core::{ShadowControl, ShadowError, ShadowOutcome, World};
use driftline_telemetry::{TapeMismatch, TapeRecorder, TapeRow, compare, shadow_rows};

use super::{Failure, hex};

/// What a shadow run found.
#[derive(Debug)]
pub(crate) struct Comparison {
    /// What the shadow world ended as.
    pub(crate) outcome: ShadowOutcome,
    /// The first row where the shadow's own tape differs from the live one, if any.
    pub(crate) mismatch: Option<TapeMismatch>,
    /// The tape rows of the shadow.
    pub(crate) rows: usize,
}

/// Why a comparison could not be made.
#[derive(Debug)]
pub(crate) enum CompareError {
    /// The shadow could not be run on the tape.
    Shadow(ShadowError),
    /// The shadow's own tape could not be recorded.
    Tape(driftline_telemetry::TapeError),
}

impl std::fmt::Display for CompareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Shadow(e) => e.fmt(f),
            Self::Tape(e) => write!(f, "the shadow's tape is invalid: {e}"),
        }
    }
}

/// Runs the shadow of the world `World::new(seed, rules, tiles, organisms)` over the live
/// tape `live` up to `to_tick`, and compares the shadow's own tape, built from its sink,
/// with `live`. Pure in its arguments: it builds its own world and touches no other.
///
/// # Errors
/// [`CompareError`] if the tape holds a column the shadow cannot apply, or a row cannot be
/// applied to the world.
pub(crate) fn compare_runs(
    seed: u64,
    rules: &Rules,
    tiles: u16,
    organisms: u32,
    live: &[TapeRow],
    to_tick: u64,
) -> Result<Comparison, CompareError> {
    let rows = shadow_rows(live).map_err(CompareError::Shadow)?;
    let mut recorder = TapeRecorder::new();
    let outcome = ShadowControl::run(seed, rules, tiles, organisms, &rows, to_tick, &mut recorder)
        .map_err(CompareError::Shadow)?;
    let tape = recorder.finish().map_err(CompareError::Tape)?;
    Ok(Comparison {
        outcome,
        mismatch: compare(live, tape.rows()).err(),
        rows: tape.rows().len(),
    })
}

/// `shadow`: prints both final state hashes, the comparison and the genotype counts.
/// Fails if the tapes differ or the shadow cannot be run.
pub(crate) fn run(
    path: &str,
    rules: &Rules,
    seed: u64,
    ticks: u64,
    (tiles, organisms): (u16, u32),
) -> Result<(), Failure> {
    let fail = |e: &dyn std::fmt::Display| Failure::Failed(format!("{path}: {e}"));
    let mut world = World::new(seed, rules, tiles, organisms).map_err(|e| fail(&e))?;
    let mut recorder = TapeRecorder::new();
    world.step_observed(ticks, &mut |tick, record| recorder.observe(tick, record));
    let live = recorder.finish().map_err(|e| fail(&e))?;
    let genotypes = &world.state().genotypes;

    let comparison =
        compare_runs(seed, rules, tiles, organisms, live.rows(), ticks).map_err(|e| fail(&e))?;
    println!("live hash:   {}", hex(&world.hash()));
    println!("shadow hash: {}", hex(&comparison.outcome.hash));
    println!(
        "genotypes:   live {} ({} alive), shadow {} ({} alive)",
        genotypes.len(),
        genotypes.iter().filter(|(_, g)| g.live_count > 0).count(),
        comparison.outcome.genotypes,
        comparison.outcome.live_genotypes
    );
    match comparison.mismatch {
        None => {
            println!("tape:        identical, {} rows", comparison.rows);
            Ok(())
        }
        Some(mismatch) => Err(Failure::Failed(format!("the tapes differ: {mismatch}"))),
    }
}

#[cfg(test)]
mod tests {
    use driftline_telemetry::{Counts, Tier};

    use super::*;

    const RULES: &str = include_str!("../bench/rules.toml");

    fn row(tick: u64, counts: Counts) -> TapeRow {
        TapeRow {
            tick,
            tile: 0,
            tier: Tier::Micro,
            counts,
        }
    }

    fn births(n: u32) -> Counts {
        Counts {
            asexual_births: n,
            ..Counts::default()
        }
    }

    fn compare_rows(rows: &[TapeRow]) -> Result<Comparison, CompareError> {
        compare_runs(1, &RULES.parse().unwrap(), 1, 50, rows, 4)
    }

    #[test]
    fn a_tape_with_a_column_the_shadow_cannot_apply_is_an_unsupported_failure() {
        let unsupported = Counts {
            abiogenesis: 1,
            ..Counts::default()
        };
        let error = compare_rows(&[row(1, unsupported)]).unwrap_err();
        assert!(matches!(
            error,
            CompareError::Shadow(ShadowError::Unsupported("abiogenesis"))
        ));
        assert!(error.to_string().contains("abiogenesis"));
    }

    #[test]
    fn matching_tapes_have_no_mismatch_and_a_row_the_shadow_cannot_store_is_one() {
        let ok = compare_rows(&[row(1, births(3)), row(3, births(1))]).unwrap();
        assert_eq!((ok.mismatch, ok.rows), (None, 2));
        // The tape never stores an all-zero row, so a live tape with one cannot be matched.
        let zero = compare_rows(&[row(1, Counts::default())]).unwrap();
        assert_eq!(zero.mismatch.map(|m| (m.tick, m.column)), Some((1, "row")));
    }

    #[test]
    fn a_row_the_world_cannot_take_is_a_shadow_failure() {
        let error = compare_rows(&[row(1, births(5_000))]).unwrap_err();
        assert!(matches!(
            error,
            CompareError::Shadow(ShadowError::InvalidRow { .. })
        ));
        let out_of_order = compare_rows(&[row(2, births(1)), row(1, births(1))]);
        assert!(out_of_order.is_err());
    }

    #[test]
    fn a_shadow_tape_error_is_reported_with_its_cause() {
        let error = CompareError::Tape(driftline_telemetry::TapeError::OutOfOrder);
        assert!(
            error
                .to_string()
                .starts_with("the shadow's tape is invalid")
        );
    }
}
