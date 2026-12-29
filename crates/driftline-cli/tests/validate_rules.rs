//! Runs the built binary against rules files on disk.

use std::path::PathBuf;
use std::process::{Command, Output};

const VALID: &str = "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 65536\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
     [division]\nmin_energy = 8\nmin_store = 2\n\
     [mutation]\npoint_ppm = 2000\nweight_ppm = 5000\nduplication_ppm = 500\n\
     deletion_ppm = 500\nconnection_ppm = 1000\ncondition_ppm = 200\nmax_ppm = 500000\n[speciation]\ntau_speciation = 16384\nunshared_take_ppm = 500000\n";

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_driftline-cli"))
        .args(args)
        .output()
        .expect("run driftline-cli")
}

/// Writes `text` to a temporary rules file and validates it.
fn validate(name: &str, text: &str) -> Output {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, text).expect("write the rules file");
    run(&["validate-rules", path.to_str().expect("UTF-8 temp path")])
}

fn stderr(out: Output) -> String {
    String::from_utf8(out.stderr).expect("UTF-8 stderr")
}

#[test]
fn valid_file_exits_zero() {
    let out = validate("valid.toml", VALID);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn unknown_key_prints_the_key_and_exits_non_zero() {
    let out = validate("unknown.toml", &format!("{VALID}max_enrgy = 1\n"));
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(out);
    assert!(stderr.contains("unknown field `max_enrgy`"), "{stderr}");
}

#[test]
fn overflowing_value_prints_the_key_and_exits_non_zero() {
    let text = VALID.replace("max_energy = 1024", "max_energy = 40000");
    let out = validate("overflow.toml", &text);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(out);
    assert!(
        stderr.contains("limits.max_energy = 40000 is out of range"),
        "{stderr}"
    );
}

#[test]
fn out_of_range_rate_prints_the_key_and_exits_non_zero() {
    let text = VALID.replace("diffusion_rate = 8192", "diffusion_rate = 20000");
    let out = validate("rate.toml", &text);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(out);
    assert!(
        stderr.contains("chemistry.diffusion_rate = 20000 is out of range"),
        "{stderr}"
    );
}

#[test]
fn out_of_range_mutation_rate_prints_the_key_and_exits_non_zero() {
    let text = VALID.replace("point_ppm = 2000", "point_ppm = 1000001");
    let out = validate("mutation.toml", &text);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(out);
    assert!(
        stderr.contains("mutation.point_ppm = 1000001 is out of range: must be 0 to 1000000"),
        "{stderr}"
    );
}

#[test]
fn out_of_range_division_threshold_prints_the_key_and_exits_non_zero() {
    let text = VALID.replace("min_energy = 8", "min_energy = -1");
    let out = validate("division.toml", &text);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(out);
    assert!(
        stderr.contains("division.min_energy = -1 is out of range"),
        "{stderr}"
    );
}

#[test]
fn missing_division_section_names_it_and_exits_non_zero() {
    let text = VALID.replace("[division]\nmin_energy = 8\nmin_store = 2\n", "");
    let out = validate("no-division.toml", &text);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(out);
    assert!(stderr.contains("missing field `division`"), "{stderr}");
}

#[test]
fn missing_file_exits_non_zero() {
    let out = run(&["validate-rules", "does-not-exist.toml"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn wrong_argument_count_prints_usage_and_exits_two() {
    for args in [&[][..], &["validate-rules"], &["validate-rules", "a", "b"]] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let stderr = stderr(out);
        assert!(
            stderr.contains("usage: driftline-cli validate-rules"),
            "{stderr}"
        );
    }
}

#[test]
fn unknown_command_is_named_and_exits_two() {
    let out = run(&["simulate", "rules.toml"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = stderr(out);
    assert!(stderr.contains("unknown command `simulate`"), "{stderr}");
    assert!(stderr.contains("usage:"), "{stderr}");
}
