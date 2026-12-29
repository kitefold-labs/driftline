//! Runs the built binary's `shadow` command: a seeded world and its neutral control end on
//! the same tape, and bad arguments or rules fail the way the other commands do.

use std::process::{Command, Output};

/// The committed benchmark rules.
const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/bench/rules.toml");
const BIN: &str = env!("CARGO_BIN_EXE_driftline-cli");

fn shadow(args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("shadow")
        .args(args)
        .output()
        .expect("run")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8")
}

#[test]
fn a_shadow_matches_the_live_tape_and_prints_both_hashes_and_the_genotype_counts() {
    let out = shadow(&[
        RULES,
        "--seed",
        "3",
        "--ticks",
        "12",
        "--tiles",
        "2",
        "--organisms",
        "100",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let value = |label: &str| {
        stdout
            .lines()
            .find_map(|l| l.strip_prefix(label))
            .unwrap_or_else(|| panic!("no `{label}` line in {stdout}"))
            .trim()
            .to_owned()
    };
    let (live, shadow_hash) = (value("live hash:"), value("shadow hash:"));
    assert_eq!((live.len(), shadow_hash.len()), (64, 64));
    assert_ne!(live, shadow_hash, "selection is the only difference");
    assert!(value("genotypes:").contains("alive"));
    assert!(value("tape:").starts_with("identical"));
}

#[test]
fn the_live_hash_at_the_default_shape_is_the_one_run_reaches() {
    let args = [RULES, "--seed", "3", "--ticks", "12"];
    let out = shadow(&args);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let run = Command::new(BIN)
        .arg("run")
        .args(args)
        .output()
        .expect("run");
    assert_eq!(run.status.code(), Some(0), "{}", text(&run.stderr));
    let stdout = text(&out.stdout);
    let live = stdout.lines().find_map(|l| l.strip_prefix("live hash:"));
    assert_eq!(live.map(str::trim), Some(text(&run.stdout).trim()));
}

#[test]
fn the_same_arguments_give_the_same_output() {
    let args = [RULES, "--seed", "5", "--ticks", "6", "--organisms", "50"];
    assert_eq!(shadow(&args).stdout, shadow(&args).stdout);
}

#[test]
fn missing_or_bad_arguments_exit_2_with_usage() {
    for args in [
        vec![],
        vec![RULES],
        vec![RULES, "--seed", "1"],
        vec![RULES, "--ticks", "1"],
        vec![RULES, "--seed", "1", "--ticks", "1", "--tiles", "70000"],
        vec![
            RULES,
            "--seed",
            "1",
            "--ticks",
            "1",
            "--organisms",
            "5000000000",
        ],
        vec![RULES, "--seed", "1", "--ticks", "1", "--listen", "x"],
    ] {
        let out = shadow(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(
            text(&out.stderr).contains("driftline-cli shadow"),
            "{args:?}"
        );
    }
}

#[test]
fn a_bad_rules_file_or_world_shape_exits_1() {
    let out = shadow(&["/no/such/rules.toml", "--seed", "1", "--ticks", "1"]);
    assert_eq!(out.status.code(), Some(1));
    // More founders than the rules allow on a tile.
    let out = shadow(&[RULES, "--seed", "1", "--ticks", "1", "--organisms", "6000"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("limits.max_organisms_per_tile"));
    let dir = tempfile::tempdir().expect("tempdir");
    let bad = dir.path().join("rules.toml");
    std::fs::write(&bad, "not = [valid").expect("write");
    let out = shadow(&[bad.to_str().unwrap(), "--seed", "1", "--ticks", "1"]);
    assert_eq!(out.status.code(), Some(1));
}
