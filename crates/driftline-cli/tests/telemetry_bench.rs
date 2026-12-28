//! Runs the built binary's `telemetry-bench` command on tiny runs: the report's fields,
//! the births it counts, determinism, and the usage and failure exits.

use std::process::{Command, Output};

use driftline_core::World;
use serde_json::Value;

/// The rules `telemetry-bench` is measured with: capacity 200 per tile.
const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/bench/telemetry-rules.toml");
const BIN: &str = env!("CARGO_BIN_EXE_driftline-cli");

fn bench(args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("telemetry-bench")
        .args(args)
        .output()
        .expect("run")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

fn report(args: &[&str]) -> Value {
    let out = bench(args);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("one JSON report")
}

fn u(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or_else(|| panic!("{key} in {v}"))
}

#[test]
fn the_report_has_every_field_and_births_equal_the_growth_of_the_population() {
    let r = report(&[
        RULES,
        "--seed",
        "1",
        "--ticks",
        "300",
        "--tiles",
        "3",
        "--organisms",
        "50",
    ]);
    assert_eq!(r["regime"], "asexual");
    assert_eq!(r["rules"], RULES);
    assert_eq!(
        (
            u(&r, "seed"),
            u(&r, "ticks"),
            u(&r, "tiles"),
            u(&r, "organisms")
        ),
        (1, 300, 3, 50)
    );
    assert_eq!(
        (u(&r, "max_organisms_per_tile"), u(&r, "census_interval")),
        (200, 100)
    );

    let bytes = &r["bytes"];
    let parts: u64 = ["tape", "census", "events", "tree"]
        .iter()
        .map(|k| u(bytes, k))
        .sum();
    assert!(
        ["tape", "census", "events", "tree"]
            .iter()
            .all(|k| u(bytes, k) > 0)
    );
    assert_eq!(u(bytes, "total"), parts);
    assert_eq!(u(&r, "bytes_per_tick"), parts / 300);
    assert_eq!(u(&r, "bytes_per_tick_per_tile"), parts / 900);

    // Founders are not births: births are the population now minus the founders.
    let rules = std::fs::read_to_string(RULES).expect("rules");
    let mut world = World::new(1, &rules.parse().expect("rules"), 3, 50).expect("world");
    world.step(300);
    let population: u64 = world
        .state()
        .tiles
        .iter()
        .map(|t| u64::from(t.organisms.len()))
        .sum();
    let births = u(&r, "births");
    assert!(births > 0);
    assert_eq!(births, population - 150);
    let last = u(&r, "last_birth_tick");
    assert!((1..=300).contains(&last));

    // Nothing dies, so nothing is pruned, and every node ever made is still there.
    let (created, retained) = (u(&r, "created"), u(&r, "retained"));
    assert_eq!(
        (created, u(&r, "pruned"), u(&r, "pruned_ppm")),
        (retained, 0, 0)
    );
    assert!(created > 1);
    assert_eq!(r["rules_hash"].as_str().map(str::len), Some(64));
    assert!(r["duckdb"].as_str().is_some_and(|v| v.starts_with('v')));
    assert!(r["commit"].as_str().is_some_and(|c| !c.is_empty()));
}

#[test]
fn a_run_that_starts_full_has_no_births() {
    let r = report(&[
        RULES,
        "--seed",
        "1",
        "--ticks",
        "20",
        "--tiles",
        "2",
        "--organisms",
        "200",
    ]);
    assert_eq!(u(&r, "births"), 0);
    assert!(r["last_birth_tick"].is_null());
    assert!(
        u(&r["bytes"], "total") > 0,
        "the census and events still have rows"
    );
}

#[test]
fn the_same_seed_twice_gives_the_same_counts() {
    let args = [
        RULES,
        "--seed",
        "2",
        "--ticks",
        "150",
        "--tiles",
        "2",
        "--organisms",
        "50",
    ];
    let (a, b) = (report(&args), report(&args));
    for key in [
        "births",
        "last_birth_tick",
        "created",
        "retained",
        "pruned",
        "pruned_ppm",
        "rules_hash",
    ] {
        assert_eq!(a[key], b[key], "{key}");
    }
}

#[test]
fn bad_arguments_exit_2_with_the_usage_text() {
    for args in [
        vec![],
        vec![RULES],
        vec![RULES, "--ticks", "5"],
        vec![RULES, "--seed", "1"],
        vec![RULES, "--seed", "1", "--ticks", "0"],
        vec![RULES, "--seed", "1", "--ticks", "5", "--tiles", "0"],
        vec![RULES, "--seed", "1", "--ticks", "5", "--bogus", "1"],
    ] {
        let out = bench(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(text(&out.stderr).contains("telemetry-bench"), "{args:?}");
    }
}

#[test]
fn a_missing_or_invalid_rules_file_or_world_fails_with_exit_1() {
    let missing = bench(&["/no/such/rules.toml", "--seed", "1", "--ticks", "5"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(text(&missing.stderr).contains("/no/such/rules.toml"));

    let dir = tempfile::tempdir().expect("temp dir");
    let bad = dir.path().join("bad.toml");
    std::fs::write(&bad, "[limits]\n").expect("write");
    let bad = bad.to_str().expect("UTF-8");
    assert_eq!(
        bench(&[bad, "--seed", "1", "--ticks", "5"]).status.code(),
        Some(1)
    );

    // More founders than a tile holds.
    let over = bench(&[RULES, "--seed", "1", "--ticks", "5", "--organisms", "201"]);
    assert_eq!(over.status.code(), Some(1), "{}", text(&over.stderr));
}

#[test]
fn an_unusable_temp_dir_fails_with_exit_1() {
    let out = Command::new(BIN)
        .args([
            "telemetry-bench",
            RULES,
            "--seed",
            "1",
            "--ticks",
            "5",
            "--tiles",
            "1",
        ])
        .args(["--organisms", "5"])
        .env("TMPDIR", "/no/such/temp/dir")
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("temp dir"),
        "{}",
        text(&out.stderr)
    );
}
