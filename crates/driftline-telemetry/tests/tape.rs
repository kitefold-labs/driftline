//! The demographic tape: zero omission, ordering, replay per tier, and a seeded run.

mod common;

use driftline_telemetry::{Counts, DemographicTape, TapeError, TapeRecorder, TapeRow, Tier};

fn births(n: u32) -> Counts {
    Counts {
        asexual_births: n,
        ..Counts::default()
    }
}

#[test]
fn all_zero_rows_are_omitted_and_non_zero_rows_stored() {
    let mut tape = DemographicTape::new();
    tape.record(1, 0, Tier::Micro, Counts::default()).unwrap();
    assert_eq!(tape.rows(), []);
    tape.record(1, 1, Tier::Micro, births(2)).unwrap();
    assert_eq!(
        tape.rows(),
        &[TapeRow {
            tick: 1,
            tile: 1,
            tier: Tier::Micro,
            counts: births(2)
        }]
    );
}

#[test]
fn out_of_order_and_duplicate_keys_are_rejected() {
    let mut tape = DemographicTape::new();
    tape.record(5, 2, Tier::Micro, births(1)).unwrap();
    for (t, tile, tier) in [(5, 2, Tier::Micro), (5, 1, Tier::Micro), (4, 9, Tier::Meso)] {
        assert_eq!(
            tape.record(t, tile, tier, births(1)),
            Err(TapeError::OutOfOrder)
        );
    }
    // A zero row is not stored, so it does not move the key; a later tier is in order.
    tape.record(5, 2, Tier::Meso, Counts::default()).unwrap();
    tape.record(5, 2, Tier::Meso, births(1)).unwrap();
    assert_eq!(tape.rows().len(), 2);
}

#[test]
fn micro_replay_uses_every_micro_column() {
    let mut tape = DemographicTape::new();
    let c = Counts {
        asexual_births: 1,
        sexual_births: 2,
        deaths: 3,
        migrations_in: 4,
        migrations_out: 5,
        promotions_out: 6,
        promotions_in: 100, // Meso only
        abiogenesis: 7,
    };
    tape.record(3, 0, Tier::Micro, c).unwrap();
    tape.record(3, 1, Tier::Micro, births(9)).unwrap(); // another tile
    tape.record(4, 0, Tier::Micro, births(1)).unwrap();
    // 50 + (1+2+4+7) - (3+5+6) = 50 + 14 - 14
    assert_eq!(tape.population(Tier::Micro, 0, 50, 3), Ok(50));
    assert_eq!(tape.population(Tier::Micro, 0, 50, 4), Ok(51));
}

#[test]
fn meso_replay_uses_every_meso_column() {
    let mut tape = DemographicTape::new();
    let c = Counts {
        asexual_births: 1,
        sexual_births: 2,
        deaths: 3,
        migrations_in: 4,
        migrations_out: 1,
        promotions_out: 100, // Micro only
        promotions_in: 8,
        abiogenesis: 100, // Micro only
    };
    tape.record(2, 0, Tier::Meso, c).unwrap();
    // Micro < Meso
    assert_eq!(
        tape.record(2, 0, Tier::Micro, births(50)),
        Err(TapeError::OutOfOrder)
    );
    // 0 + (1+2+4+8) - (1+3)
    assert_eq!(tape.population(Tier::Meso, 0, 0, 2), Ok(11));
    assert_eq!(tape.population(Tier::Micro, 0, 5, 2), Ok(5));
}

#[test]
fn replay_bounds_are_inclusive_and_empty_before_the_first_row() {
    let mut tape = DemographicTape::new();
    tape.record(10, 0, Tier::Micro, births(3)).unwrap();
    assert_eq!(tape.population(Tier::Micro, 0, 7, 9), Ok(7));
    assert_eq!(tape.population(Tier::Micro, 0, 7, 10), Ok(10));
    assert_eq!(tape.population(Tier::Micro, 0, 7, u64::MAX), Ok(10));
}

#[test]
fn replay_reports_underflow_and_overflow() {
    let mut tape = DemographicTape::new();
    let deaths = Counts {
        deaths: 2,
        ..Counts::default()
    };
    tape.record(1, 0, Tier::Micro, deaths).unwrap();
    assert_eq!(
        tape.population(Tier::Micro, 0, 1, 1),
        Err(TapeError::Underflow)
    );
    tape.record(2, 0, Tier::Micro, births(3)).unwrap();
    assert_eq!(
        tape.population(Tier::Micro, 0, u64::MAX, 2),
        Err(TapeError::Overflow)
    );
}

#[test]
fn tape_errors_say_what_went_wrong() {
    assert_eq!(
        TapeError::OutOfOrder.to_string(),
        "tape row is not after the previous row"
    );
    assert_eq!(
        TapeError::Underflow.to_string(),
        "replayed population went below zero"
    );
    assert_eq!(
        TapeError::Overflow.to_string(),
        "tape counter or population overflowed"
    );
}

/// Runs a seeded world, recording the tape and the live per-tile counts after each tick.
fn run(seed: u64, ticks: u64) -> (DemographicTape, Vec<Vec<u64>>, Vec<u64>) {
    let mut world = common::world(seed);
    let founders: Vec<u64> = world
        .state()
        .tiles
        .iter()
        .map(|t| u64::from(t.organisms.len()))
        .collect();
    let mut recorder = TapeRecorder::new();
    let mut live = Vec::new();
    for _ in 0..ticks {
        world.step_observed(1, &mut |tick, r| recorder.observe(tick, r));
        live.push(
            world
                .state()
                .tiles
                .iter()
                .map(|t| u64::from(t.organisms.len()))
                .collect(),
        );
    }
    (recorder.finish().expect("in order"), live, founders)
}

#[test]
fn replay_equals_the_live_population_at_every_tick() {
    let (tape, live, founders) = run(7, 12);
    assert!(!tape.rows().is_empty(), "the run must have births");
    for (i, counts) in live.iter().enumerate() {
        let tick = u64::try_from(i).unwrap() + 1;
        for (tile, &n) in counts.iter().enumerate() {
            let tile16 = u16::try_from(tile).unwrap();
            let replayed = tape
                .population(Tier::Micro, tile16, founders[tile], tick)
                .unwrap();
            assert_eq!(replayed, n, "tick {tick} tile {tile}");
        }
    }
}

#[test]
fn rows_are_micro_sorted_non_zero_and_final_once_written() {
    let (full, _, _) = run(7, 12);
    assert!(full.rows().iter().all(|r| !r.counts.is_zero()));
    assert!(full.rows().iter().all(|r| r.tier == Tier::Micro));
    assert!(
        full.rows()
            .windows(2)
            .all(|w| { (w[0].tick, w[0].tile, w[0].tier) < (w[1].tick, w[1].tile, w[1].tier) })
    );
    // A shorter run of the same seed is a prefix: rows never change and the tape only grows.
    let (short, _, _) = run(7, 6);
    assert!(short.rows().len() <= full.rows().len());
    assert_eq!(short.rows(), &full.rows()[..short.rows().len()]);
}

#[test]
fn same_seed_gives_identical_tapes_and_other_seeds_differ() {
    assert_eq!(run(7, 12).0, run(7, 12).0);
    assert_ne!(run(7, 12).0, run(8, 12).0);
}

#[test]
fn recorder_counts_one_row_per_tick_and_tile_with_births() {
    let (tape, live, founders) = run(7, 12);
    let total: u64 = tape
        .rows()
        .iter()
        .map(|r| u64::from(r.counts.asexual_births))
        .sum();
    let grown: u64 = live.last().unwrap().iter().sum::<u64>() - founders.iter().sum::<u64>();
    assert_eq!(total, grown);
    assert!(
        tape.rows()
            .iter()
            .all(|r| usize::from(r.tile) < founders.len())
    );
    assert!(tape.rows().iter().all(|r| (1..=12).contains(&r.tick)));
}

#[test]
fn recorder_finish_reports_births_that_arrive_out_of_order() {
    use driftline_core::{BirthRecord, GenotypeId};
    let birth = |tile| BirthRecord {
        tile,
        parent: GenotypeId(0),
        parent_b: None,
        child: GenotypeId(0),
        is_new: false,
        born: None,
    };
    let mut recorder = TapeRecorder::new();
    recorder.observe(2, &birth(0));
    recorder.observe(1, &birth(0));
    assert_eq!(recorder.finish().unwrap_err(), TapeError::OutOfOrder);
}

#[test]
fn recorder_splits_births_by_whether_there_is_a_second_parent() {
    use driftline_core::{BirthRecord, GenotypeId};
    let birth = |parent_b| BirthRecord {
        tile: 3,
        parent: GenotypeId(0),
        parent_b,
        child: GenotypeId(0),
        is_new: false,
        born: None,
    };
    let mut recorder = TapeRecorder::new();
    recorder.observe(1, &birth(Some(GenotypeId(1))));
    recorder.observe(1, &birth(None));
    recorder.observe(1, &birth(Some(GenotypeId(1))));
    assert_eq!(
        recorder.finish().unwrap().rows(),
        &[TapeRow {
            tick: 1,
            tile: 3,
            tier: Tier::Micro,
            counts: Counts {
                asexual_births: 1,
                sexual_births: 2,
                ..Counts::default()
            }
        }]
    );
}
