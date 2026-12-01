//! Runs the built binary against rules files on disk.

use std::path::PathBuf;
use std::process::{Command, Output};

const VALID: &str = "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 65536\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\n";

fn validate(name: &str, text: &str) -> Output {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, text).expect("write the rules file");
    Command::new(env!("CARGO_BIN_EXE_driftline-cli"))
        .arg("validate-rules")
        .arg(&path)
        .output()
        .expect("run driftline-cli")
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
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("unknown field `max_enrgy`"), "{stderr}");
}

#[test]
fn overflowing_value_prints_the_key_and_exits_non_zero() {
    let text = VALID.replace("max_energy = 1024", "max_energy = 40000");
    let out = validate("overflow.toml", &text);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = String::from_utf8(out.stderr).unwrap();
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
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("chemistry.diffusion_rate = 20000 is out of range"),
        "{stderr}"
    );
}

#[test]
fn missing_file_exits_non_zero() {
    let out = Command::new(env!("CARGO_BIN_EXE_driftline-cli"))
        .args(["validate-rules", "does-not-exist.toml"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_driftline-cli"))
        .args(args)
        .output()
        .expect("run driftline-cli")
}

#[test]
fn wrong_argument_count_prints_usage_and_exits_two() {
    for args in [&[][..], &["validate-rules"], &["validate-rules", "a", "b"]] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let stderr = String::from_utf8(out.stderr).unwrap();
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
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.contains("unknown command `simulate`"), "{stderr}");
    assert!(stderr.contains("usage:"), "{stderr}");
}
