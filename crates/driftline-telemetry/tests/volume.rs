//! The Parquet volume export: every file is written, and its rows read back equal the rows
//! it was made from.

mod common;

use driftline_core::World;
use driftline_telemetry::volume::{duckdb_version, export, parquet_rows};
use driftline_telemetry::{TapeRecorder, Telemetry, TelemetryConfig};

fn run(seed: u64, ticks: u64) -> (Telemetry, driftline_telemetry::DemographicTape, World) {
    let mut world = common::world(seed);
    let mut telemetry = Telemetry::new(
        &world,
        TelemetryConfig {
            census_interval: 2,
            ..TelemetryConfig::default()
        },
    );
    let mut recorder = TapeRecorder::new();
    for _ in 0..ticks {
        world.step_observed(1, &mut |tick, record| {
            telemetry.tree_mut().on_birth(tick, record);
            recorder.observe(tick, record);
        });
        let tick = world.state().tick;
        if tick.is_multiple_of(2) {
            let rows = driftline_telemetry::census::sample(tick, &world.state().tiles);
            telemetry.fold_census(tick, rows);
        }
    }
    (telemetry, recorder.finish().expect("tape"), world)
}

#[test]
fn every_file_is_written_non_empty_with_the_rows_it_was_made_from() {
    let (telemetry, tape, _) = run(7, 8);
    assert!(!tape.rows().is_empty(), "the run must have births");
    let dir = tempfile::tempdir().expect("temp dir");
    let volume = export(&telemetry, &tape, dir.path()).expect("export");
    for (table, rows) in [
        ("tape", tape.rows().len()),
        ("census", telemetry.census().len()),
        ("events", telemetry.tree().events().len()),
        ("genotypes", telemetry.tree().nodes().count()),
        ("extinct_clades", telemetry.tree().summaries().len()),
    ] {
        let file = dir.path().join(format!("{table}.parquet"));
        assert!(std::fs::metadata(&file).expect("file").len() > 0, "{table}");
        assert_eq!(
            parquet_rows(dir.path(), table).expect("read back"),
            u64::try_from(rows).expect("fits"),
            "{table} rows"
        );
    }
    assert!(volume.tape > 0 && volume.census > 0 && volume.events > 0 && volume.tree > 0);
    assert_eq!(
        volume.total(),
        volume.tape + volume.census + volume.events + volume.tree
    );
}

#[test]
fn the_same_seed_gives_the_same_rows_and_an_export_into_a_missing_dir_fails() {
    let (a, tape_a, _) = run(3, 6);
    let (b, tape_b, _) = run(3, 6);
    assert_eq!(tape_a, tape_b);
    let dir = tempfile::tempdir().expect("temp dir");
    let (x, y) = (
        export(&a, &tape_a, dir.path()).expect("export"),
        export(&b, &tape_b, dir.path()).expect("export again"),
    );
    assert_eq!(x, y, "the sizes of two same-seed exports");
    let missing = dir.path().join("nope");
    let err = export(&a, &tape_a, &missing).expect_err("no such dir");
    assert!(
        err.to_string().starts_with("parquet export failed"),
        "{err}"
    );
    let err = parquet_rows(&missing, "tape").expect_err("no such file");
    assert!(matches!(
        err,
        driftline_telemetry::volume::VolumeError::Db(_)
    ));
    assert!(duckdb_version().expect("version").starts_with('v'));
}
