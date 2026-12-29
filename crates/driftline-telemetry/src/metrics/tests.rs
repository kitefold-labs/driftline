//! Unit tests of the metrics: the pinned protocol, the integer `log2` and entropy, the exact
//! rank test, and the matrix builder on hand-built runs.

use super::activity::{ComponentActivity, WindowActivity};
use super::matrix::{Component, Measure, Provenance, SeedRun, Verdict, build_matrix};
use super::modes::{Modes, entropy_q16, log2_q16};
use super::protocol::{self, RunParams};
use super::stats::{MAX_PAIRS, lower_median, paired, signed_rank};
use super::{MetricsError, protocol::SEED_COUNT};
use crate::Tier;

#[test]
fn the_protocol_constants_are_the_pre_registered_ones() {
    // Changing a value here changes what "fixed in advance" means: maintainers only.
    assert_eq!(
        protocol::TEST,
        "one-sided paired Wilcoxon signed-rank, exact, zero differences dropped"
    );
    assert_eq!(
        protocol::STATISTIC,
        "total activity at the window end, Live minus Shadow"
    );
    assert_eq!(protocol::EFFECT_PERCENT, 10);
    assert_eq!(SEED_COUNT, 20);
    assert_eq!(protocol::ALPHA_DENOMINATOR, 100);
    assert_eq!(protocol::WINDOW_TICKS, 100_000);
    assert_eq!(protocol::SUBWINDOW_TICKS, 10_000);
    assert_eq!(protocol::CENSUS_INTERVAL, 100);
    let p = RunParams::protocol();
    assert_eq!(
        (
            p.ticks(),
            p.seed_count(),
            p.subwindow_ticks(),
            p.census_interval()
        ),
        (100_000, 20, 10_000, 100)
    );
    assert_eq!(p.seeds().collect::<Vec<_>>(), (1..=20).collect::<Vec<_>>());
    assert_eq!(p.provenance(), Provenance::Protocol);
}

#[cfg(feature = "test-protocol")]
#[test]
fn an_override_derives_its_sub_window_and_census_and_is_not_the_protocol() {
    let p = RunParams::overridden(500, 3);
    assert_eq!(
        (
            p.ticks(),
            p.seed_count(),
            p.subwindow_ticks(),
            p.census_interval()
        ),
        (500, 3, 50, 50)
    );
    assert_eq!(
        p.provenance(),
        Provenance::NonProtocol {
            ticks: 500,
            seed_count: 3
        }
    );
    let big = RunParams::overridden(5_000, 3);
    assert_eq!((big.subwindow_ticks(), big.census_interval()), (500, 100));
    let tiny = RunParams::overridden(5, 1);
    assert_eq!((tiny.subwindow_ticks(), tiny.census_interval()), (1, 1));
    // The protocol's own numbers are the protocol, however they were built.
    assert_eq!(RunParams::overridden(100_000, 20), RunParams::protocol());
}

#[test]
fn log2_is_exact_for_powers_of_two_and_the_floor_elsewhere() {
    assert_eq!(log2_q16(0), None);
    assert_eq!(log2_q16(1), Some(0));
    assert_eq!(log2_q16(2), Some(1 << 16));
    assert_eq!(log2_q16(1 << 40), Some(40 << 16));
    // floor(log2(x) * 65536), checked against an independent calculation.
    for (x, expected) in [
        (3, 103_872),
        (5, 152_169),
        (6, 169_408),
        (7, 183_982),
        (10, 217_705),
        (100, 435_411),
        (5_000, 805_287),
        ((1 << 40) + 1, 2_621_440),
        (u64::from(u32::MAX), 2_097_151),
    ] {
        assert_eq!(log2_q16(x), Some(expected), "log2({x})");
    }
}

#[test]
fn entropy_has_exact_values() {
    let h = |ns: &[u64]| entropy_q16(ns.iter().copied()).unwrap();
    assert_eq!(h(&[]), 0);
    assert_eq!(h(&[7]), 0, "one genotype has no entropy");
    assert_eq!(h(&[0, 5]), 0, "absent genotypes do not count");
    assert_eq!(h(&[2, 2]), 1 << 16);
    assert_eq!(h(&[1, 1, 1, 1]), 2 << 16);
    assert_eq!(h(&[3, 1]), 53_168);
    assert_eq!(h(&[1, 1, 2]), 98_304);
    assert_eq!(
        entropy_q16([u64::MAX, 1].into_iter()),
        Err(MetricsError::Overflow)
    );
}

#[test]
fn the_exact_rank_test_matches_hand_counted_p_values() {
    let test = |d: &[i64]| signed_rank(d).unwrap();
    // All positive: only the all-positive pattern is as extreme, p = 1 / 2^n.
    assert_eq!((test(&[1, 2, 3]).pairs, test(&[1, 2, 3]).tail), (3, 1));
    // Ranks 1, 2, 3 with the 3 negative: 5 of 8 patterns are at least as large.
    assert_eq!(test(&[1, 2, -3]).tail, 5);
    // All negative: every pattern is at least as large, p = 1.
    assert_eq!(test(&[-1, -2, -3]).tail, 8);
    // Zero differences are dropped, so an all-zero set has p = 1.
    let none = test(&[0, 0]);
    assert_eq!((none.pairs, none.tail, none.positive_rank_sum2), (0, 1, 0));
    assert_eq!(
        test(&[0, 5, 0, 7]).tail,
        1,
        "two non-zero pairs, both positive"
    );
}

#[test]
fn tied_magnitudes_share_the_average_rank_in_doubled_integers() {
    // |d| = 1, 1, 2: the ties take positions 1 and 2, doubled rank 3 each; the 2 takes 6.
    let all_positive = signed_rank(&[1, 1, 2]).unwrap();
    assert_eq!(all_positive.positive_rank_sum2, 12);
    assert_eq!(all_positive.tail, 1);
    // One tied element negative: observed 3 + 6 = 9; patterns of {3, 3, 6} with sum >= 9
    // are {3,6} twice and {3,3,6}: 3 of 8.
    let mixed = signed_rank(&[-1, 1, 2]).unwrap();
    assert_eq!((mixed.positive_rank_sum2, mixed.tail), (9, 3));
}

#[test]
fn significance_needs_p_below_one_in_a_hundred() {
    // n = 6 all positive: p = 1/64 = 0.0156, not below 0.01. n = 7: 1/128 = 0.0078.
    assert!(!signed_rank(&[1, 2, 3, 4, 5, 6]).unwrap().significant());
    assert!(signed_rank(&[1, 2, 3, 4, 5, 6, 7]).unwrap().significant());
    // tail * 100 == 2^n never happens (25 does not divide 2^n), so the strict `<` cannot be
    // seen here. All negative is p = 1, never significant.
    assert!(!signed_rank(&[-1; 5]).unwrap().significant());
}

#[test]
fn more_pairs_than_the_counts_can_hold_are_refused() {
    let many: Vec<i64> = (1..=i64::from(MAX_PAIRS) + 1).collect();
    assert_eq!(
        signed_rank(&many),
        Err(MetricsError::TooManySeeds(MAX_PAIRS + 1))
    );
    let max: Vec<i64> = (1..=i64::from(MAX_PAIRS)).collect();
    assert_eq!(signed_rank(&max).unwrap().tail, 1);
}

#[test]
fn the_median_is_the_lower_middle_element() {
    assert_eq!(lower_median::<u64>(&[]), None);
    assert_eq!(lower_median(&[5]), Some(5));
    assert_eq!(lower_median(&[4, 1, 3, 2]), Some(2));
    assert_eq!(lower_median(&[3, 1, 2]), Some(2));
}

#[test]
fn the_effect_size_needs_a_positive_median_difference_of_ten_percent() {
    let shadow = [100u64; 7];
    // Median difference exactly 10 = 10% of 100: passes the effect and the test.
    let at = paired(&[110; 7], &shadow).unwrap();
    assert!(at.effect_ok && at.test.significant() && at.passes());
    assert_eq!((at.median_difference, at.shadow_median), (10, 100));
    // One short of 10%.
    let below = paired(&[109; 7], &shadow).unwrap();
    assert!(!below.effect_ok && below.test.significant() && !below.passes());
    // A big effect that is not significant: only two pairs.
    let two = paired(&[500, 500], &[100, 100]).unwrap();
    assert!(two.effect_ok && !two.test.significant() && !two.passes());
    // Nothing happened on a zero baseline: no effect.
    let zero = paired(&[0; 7], &[0; 7]).unwrap();
    assert!(!zero.effect_ok && !zero.passes());
    // Live below Shadow.
    assert!(!paired(&[90; 7], &shadow).unwrap().passes());
    assert_eq!(paired(&[1], &[1, 2]), Err(MetricsError::SeedSet));
    assert_eq!(paired(&[], &[]), Err(MetricsError::SeedSet));
    assert_eq!(paired(&[u64::MAX], &[0]), Err(MetricsError::Overflow));
    assert_eq!(
        paired(&[u64::MAX / 4; 3], &[u64::MAX / 4; 3]).map(|p| p.effect_ok),
        Err(MetricsError::Overflow),
        "the percent product overflows"
    );
}

fn window(total: u64) -> Vec<WindowActivity> {
    vec![WindowActivity {
        window_end: protocol::WINDOW_TICKS,
        total_activity: total,
        new_activity: total,
        active_components: 1,
    }]
}

fn varied(base: u64) -> Modes {
    Modes {
        change: (0..10).map(|i| base + i).collect(),
        novelty: (0..10).map(|i| base + i).collect(),
        complexity: (0..10).map(|i| 65_536 * (base + i)).collect(),
        ecology: (0..10).map(|i| 65_536 * (base + i)).collect(),
    }
}

fn run(seed: u64, live: u64, shadow: u64, modes: Modes) -> SeedRun {
    let activity = |total| ComponentActivity {
        genotypes: window(total),
        genes: window(total),
    };
    SeedRun {
        seed,
        ticks: protocol::WINDOW_TICKS,
        live: activity(live),
        shadow: activity(shadow),
        modes,
    }
}

/// Twenty protocol runs where Live beats Shadow by `excess` percent, with varying seeds.
fn protocol_runs(excess: u64) -> Vec<SeedRun> {
    (1..=u64::from(SEED_COUNT))
        .map(|seed| {
            let shadow = 1_000 + seed;
            run(seed, shadow + shadow * excess / 100, shadow, varied(seed))
        })
        .collect()
}

#[test]
fn a_protocol_matrix_with_a_clear_excess_passes_micro_and_stays_not_available_for_meso() {
    let matrix = build_matrix(&protocol_runs(50), &RunParams::protocol()).unwrap();
    assert_eq!(matrix.provenance, Provenance::Protocol);
    let rows: Vec<_> = matrix
        .adaptive
        .iter()
        .map(|r| (r.tier, r.component, r.verdict))
        .collect();
    assert_eq!(
        rows,
        [
            (Tier::Micro, Component::Genotype, Verdict::Pass),
            (Tier::Micro, Component::Gene, Verdict::Pass),
            (Tier::Meso, Component::Genotype, Verdict::NotAvailable),
            (Tier::Meso, Component::Gene, Verdict::NotAvailable),
        ]
    );
    // Meso is missing, so the overall verdict cannot be a pass.
    assert_eq!(matrix.adaptive_verdict, Verdict::NotAvailable);
    assert_eq!(matrix.non_plateau_verdict, Verdict::Pass);
    assert_eq!(matrix.not_computed.len(), 3);
    assert_eq!(matrix.seeds.len(), 20);
    assert!(matrix.adaptive[2].result.is_none());
}

#[test]
fn a_failing_available_row_makes_the_overall_verdict_fail() {
    let matrix = build_matrix(&protocol_runs(0), &RunParams::protocol()).unwrap();
    assert_eq!(matrix.adaptive[0].verdict, Verdict::Fail);
    assert_eq!(matrix.adaptive_verdict, Verdict::Fail);
}

#[test]
fn a_flat_measure_fails_the_non_plateau_row() {
    let mut runs = protocol_runs(50);
    for r in &mut runs {
        // Nothing new in the last half of the sub-windows.
        for v in &mut r.modes.novelty[5..] {
            *v = 0;
        }
    }
    let matrix = build_matrix(&runs, &RunParams::protocol()).unwrap();
    let novelty = &matrix.non_plateau[1];
    assert_eq!(
        (novelty.measure, novelty.flat, novelty.verdict),
        (Measure::Novelty, true, Verdict::Fail)
    );
    assert_eq!(matrix.non_plateau_verdict, Verdict::Fail);
    assert_eq!(matrix.non_plateau[0].verdict, Verdict::Pass);
}

#[test]
fn the_seed_set_must_be_exactly_the_protocol_seeds() {
    let params = RunParams::protocol();
    let mut short = protocol_runs(50);
    short.pop();
    assert_eq!(build_matrix(&short, &params), Err(MetricsError::SeedSet));
    let mut wrong_id = protocol_runs(50);
    wrong_id[19].seed = 21;
    assert_eq!(build_matrix(&wrong_id, &params), Err(MetricsError::SeedSet));
    let mut duplicate = protocol_runs(50);
    duplicate[19].seed = 1;
    assert_eq!(
        build_matrix(&duplicate, &params),
        Err(MetricsError::SeedSet)
    );
    assert_eq!(build_matrix(&[], &params), Err(MetricsError::SeedSet));
    // Order does not matter.
    let mut reversed = protocol_runs(50);
    reversed.reverse();
    assert!(build_matrix(&reversed, &params).is_ok());
}

#[test]
fn a_run_that_does_not_fit_the_parameters_is_rejected() {
    let params = RunParams::protocol();
    let mut ticks = protocol_runs(50);
    ticks[3].ticks = 99;
    assert!(matches!(
        build_matrix(&ticks, &params),
        Err(MetricsError::Mismatch(_))
    ));
    let mut windows = protocol_runs(50);
    windows[3].live.genes.clear();
    assert!(matches!(
        build_matrix(&windows, &params),
        Err(MetricsError::Mismatch(_))
    ));
    let mut series = protocol_runs(50);
    series[3].modes.ecology.pop();
    assert!(matches!(
        build_matrix(&series, &params),
        Err(MetricsError::Mismatch(_))
    ));
}

#[cfg(feature = "test-protocol")]
#[test]
fn an_override_accepts_its_own_seed_set_and_is_never_scored() {
    let params = RunParams::overridden(protocol::WINDOW_TICKS, 7);
    assert_eq!(
        params.provenance(),
        Provenance::NonProtocol {
            ticks: protocol::WINDOW_TICKS,
            seed_count: 7
        }
    );
    let mut runs = protocol_runs(50);
    runs.truncate(7);
    // With a different sub-window the series are the wrong length; use ten of them.
    let matrix = build_matrix(&runs, &params).unwrap();
    assert_eq!(matrix.provenance, params.provenance());
    assert_eq!(matrix.adaptive_verdict, Verdict::NotScored);
    assert_eq!(matrix.non_plateau_verdict, Verdict::NotScored);
    // Per-row numbers are still filled in.
    assert_eq!(matrix.adaptive[0].verdict, Verdict::Pass);
    assert!(matrix.adaptive[0].result.is_some());
    let json = matrix.to_json();
    assert!(json.contains("\"kind\": \"non_protocol\"") && json.contains("\"seed_count\": 7"));
    // The 20-seed set is not the overridden set.
    assert_eq!(
        build_matrix(&protocol_runs(50), &params),
        Err(MetricsError::SeedSet)
    );
}

#[test]
fn the_json_carries_provenance_verdicts_and_the_numbers() {
    let json = build_matrix(&protocol_runs(50), &RunParams::protocol())
        .unwrap()
        .to_json();
    for needle in [
        "\"provenance\": {\"kind\": \"protocol\"}",
        "\"adaptive_verdict\": \"not_available\"",
        "\"non_plateau_verdict\": \"pass\"",
        "\"tier\": \"meso\", \"component\": \"gene\", \"verdict\": \"not_available\"",
        "\"measure\": \"change\"",
        "\"not_computed\": [\"metabolic_diversity\"",
        "\"seed\": 20",
        "\"total_activity\": 1020",
    ] {
        assert!(json.contains(needle), "missing {needle} in {json}");
    }
    assert!(!json.contains('.'), "no floats");
}
