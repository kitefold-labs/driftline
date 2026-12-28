//! Census rows and the retention policy.

mod common;

use driftline_telemetry::census::{compact, sample};
use driftline_telemetry::{CensusRow, TelemetryConfig, Tier};

fn row(tick: u64) -> CensusRow {
    CensusRow {
        tick,
        tile: 0,
        genotype: 0,
        tier: Tier::Micro,
        count: 1,
    }
}

fn ticks(rows: &[CensusRow]) -> Vec<u64> {
    rows.iter().map(|r| r.tick).collect()
}

#[test]
fn rows_per_tile_sum_to_its_population_in_tile_then_genotype_order() {
    let mut world = common::world(7);
    world.step(5);
    let rows = sample(5, &world.state().tiles);
    for (i, tile) in world.state().tiles.iter().enumerate() {
        let total: u32 = rows
            .iter()
            .filter(|r| usize::from(r.tile) == i)
            .map(|r| r.count)
            .sum();
        assert_eq!(total, tile.organisms.len(), "tile {i}");
    }
    assert!(
        rows.iter()
            .all(|r| r.tick == 5 && r.count > 0 && r.tier == Tier::Micro)
    );
    assert!(
        rows.windows(2)
            .all(|w| (w[0].tile, w[0].genotype) < (w[1].tile, w[1].genotype))
    );
    assert!(
        rows.iter().any(|r| r.genotype > 0),
        "the run must have new genotypes"
    );
}

fn config(hot_ticks: u64, macro_ticks: u64) -> TelemetryConfig {
    TelemetryConfig {
        hot_ticks,
        macro_ticks,
        ..TelemetryConfig::default()
    }
}

#[test]
fn the_latest_hot_ticks_stay_whole_and_the_boundary_tick_is_exact() {
    // Now is 20 and the hot window is 5 ticks: 16..=20 are hot, 15 is the first cold tick.
    let rows: Vec<_> = (0..=20).map(row).collect();
    let out = compact(rows, 20, &config(5, 100));
    assert_eq!(
        ticks(&out),
        [15, 16, 17, 18, 19, 20],
        "one window of 100 keeps its last cold row"
    );
}

#[test]
fn older_rows_keep_the_last_sample_of_each_macro_window() {
    let rows: Vec<_> = (0..=30).map(row).collect();
    let out = compact(rows, 30, &config(5, 10));
    // Cold ticks are 0..=25; windows [0,10) [10,20) [20,30) end at 9, 19 and 25.
    assert_eq!(ticks(&out), [9, 19, 25, 26, 27, 28, 29, 30]);
}

#[test]
fn nothing_is_cold_before_the_hot_window_fills_and_compaction_is_idempotent() {
    let rows: Vec<_> = (0..=4).map(row).collect();
    assert_eq!(compact(rows.clone(), 4, &config(5, 2)).len(), 5);
    let rows: Vec<_> = (0..=30).map(row).collect();
    let once = compact(rows, 30, &config(5, 10));
    assert_eq!(compact(once.clone(), 30, &config(5, 10)), once);
}

#[test]
fn a_zero_macro_window_is_treated_as_one_tick() {
    let rows: Vec<_> = (0..=3).map(row).collect();
    assert_eq!(compact(rows, 3, &config(1, 0)).len(), 4);
}
