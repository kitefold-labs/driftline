//! `run --data-dir`, `replay` and `recover` on the built binary, including a run that is
//! killed with SIGKILL and resumed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use driftline_durability::{Config, Durable, Shape};

/// The committed benchmark rules: the tile is full from the start, so ticks stay cheap.
const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/bench/rules.toml");

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_driftline-cli"))
        .args(args)
        .output()
        .expect("run driftline-cli")
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("UTF-8 stdout")
}

fn stderr(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).expect("UTF-8 stderr")
}

fn path(dir: &Path) -> &str {
    dir.to_str().expect("UTF-8 path")
}

/// `run` on a data directory with a Macro Tick of 2 and a checkpoint every 3 of them.
fn run_in(dir: &Path, ticks: &str, extra: &[&str]) -> Output {
    let mut args = vec![
        "run",
        RULES,
        "--seed",
        "5",
        "--ticks",
        ticks,
        "--data-dir",
        path(dir),
    ];
    args.extend_from_slice(extra);
    cli(&args)
}

fn data_dir() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp dir")
}

const DURABLE: [&str; 4] = ["--macro-tick", "2", "--checkpoint-every", "3"];

#[test]
fn a_durable_run_prints_the_hash_a_plain_run_prints() {
    let dir = data_dir();
    let plain = cli(&["run", RULES, "--seed", "5", "--ticks", "6"]);
    let durable = run_in(dir.path(), "6", &DURABLE);
    assert!(durable.status.success(), "{}", stderr(&durable));
    assert_eq!(stdout(&durable), stdout(&plain));
}

#[test]
fn replay_verifies_the_run_and_says_what_it_checked() {
    let dir = data_dir();
    assert!(run_in(dir.path(), "8", &DURABLE).status.success());
    let out = cli(&["replay", path(dir.path())]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.starts_with("verified 4 Macro Ticks in 1 epoch(s) up to tick 8, root "),
        "{text}"
    );
    let out = cli(&["replay", path(dir.path()), "--to-tick", "5"]);
    assert!(
        stdout(&out).starts_with("verified 2 Macro Ticks in 1 epoch(s) up to tick 4, "),
        "{}",
        stdout(&out)
    );
}

#[test]
fn replay_fails_on_a_tampered_chain() {
    let dir = data_dir();
    assert!(run_in(dir.path(), "6", &DURABLE).status.success());
    let ckpt = dir.path().join("checkpoints");
    // Replace the start checkpoint of the epoch with another world's: the run no longer
    // matches the chain it was recorded with.
    let other = data_dir();
    let out = cli(&[
        "run",
        RULES,
        "--seed",
        "6",
        "--ticks",
        "0",
        "--data-dir",
        path(other.path()),
        "--macro-tick",
        "2",
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    std::fs::copy(
        other
            .path()
            .join("checkpoints")
            .join(format!("{:020}.ckpt", 0)),
        ckpt.join(format!("{:020}.ckpt", 0)),
    )
    .expect("copies");
    let out = cli(&["replay", path(dir.path())]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("does not match the log"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn recover_resumes_and_a_run_continues_from_where_it_was() {
    let dir = data_dir();
    assert!(run_in(dir.path(), "7", &DURABLE).status.success());
    let out = cli(&["recover", path(dir.path())]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).starts_with("recovered to tick 6 from the checkpoint at tick 6, hash "),
        "{}",
        stdout(&out)
    );
    // Running on to the same tick gives the hash of a straight run.
    let more = run_in(dir.path(), "10", &[]);
    assert!(more.status.success(), "{}", stderr(&more));
    let plain = cli(&["run", RULES, "--seed", "5", "--ticks", "10"]);
    assert_eq!(stdout(&more), stdout(&plain));
}

#[test]
fn a_resumed_run_with_other_rules_starts_a_new_epoch() {
    let dir = data_dir();
    assert!(run_in(dir.path(), "4", &DURABLE).status.success());
    let other = std::fs::read_to_string(RULES)
        .expect("reads")
        .replace("tau_speciation = 16384", "tau_speciation = 100");
    let other_path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("other-rules.toml");
    std::fs::write(&other_path, other).expect("writes");
    let out = cli(&[
        "run",
        path(&other_path),
        "--seed",
        "5",
        "--ticks",
        "8",
        "--data-dir",
        path(dir.path()),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(!stderr(&out).contains("not applied"), "{}", stderr(&out));
    let out = cli(&["replay", path(dir.path())]);
    assert!(
        stdout(&out).starts_with("verified 4 Macro Ticks in 2 epoch(s) up to tick 8"),
        "{}{}",
        stdout(&out),
        stderr(&out)
    );
}

#[test]
fn a_rules_change_that_no_boundary_applied_is_reported() {
    let dir = data_dir();
    assert!(run_in(dir.path(), "4", &DURABLE).status.success());
    let other = std::fs::read_to_string(RULES)
        .expect("reads")
        .replace("tau_speciation = 16384", "tau_speciation = 100");
    let other_path = dir.path().join("other-rules.toml");
    std::fs::write(&other_path, other).expect("writes");
    // The next boundary is tick 6, so the run stops before the change takes effect.
    let out = cli(&[
        "run",
        path(&other_path),
        "--seed",
        "5",
        "--ticks",
        "5",
        "--data-dir",
        path(dir.path()),
    ]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("the rules change was not applied"),
        "{}",
        stderr(&out)
    );
    // With the same rules there is nothing to report.
    let out = run_in(dir.path(), "5", &[]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stderr(&out), "");
}

#[test]
fn resuming_a_run_of_another_engine_build_warns() {
    let dir = data_dir();
    let config = Config {
        macro_tick: 2,
        ..Config::new("other-build")
    };
    let shape = Shape {
        seed: 5,
        tiles: 1,
        organisms: 5_000,
    };
    let rules = std::fs::read(RULES).expect("reads");
    drop(Durable::create(dir.path(), &rules, shape, config, &mut ()).expect("creates"));
    for out in [
        cli(&["recover", path(dir.path())]),
        run_in(dir.path(), "2", &[]),
    ] {
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(
            stderr(&out).contains("epoch 0 was started by engine build other-build"),
            "{}",
            stderr(&out)
        );
    }
}

#[test]
fn a_resumed_run_refuses_another_seed_a_past_tick_and_new_run_options() {
    let dir = data_dir();
    assert!(run_in(dir.path(), "4", &DURABLE).status.success());
    let out = cli(&[
        "run",
        RULES,
        "--seed",
        "6",
        "--ticks",
        "6",
        "--data-dir",
        path(dir.path()),
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("has seed 5, not 6"),
        "{}",
        stderr(&out)
    );
    let out = run_in(dir.path(), "2", &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("already at tick 4"),
        "{}",
        stderr(&out)
    );
    let out = run_in(dir.path(), "6", &["--perturb", "5,0,10"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn usage_errors_exit_2_and_failures_exit_1() {
    let dir = data_dir();
    let d = path(dir.path());
    for args in [
        vec!["replay"],
        vec!["recover"],
        vec!["replay", d, "--to-tick", "x"],
        vec!["replay", d, "--bogus", "1"],
        vec!["recover", d, "--to-tick", "1"],
        vec![
            "run",
            RULES,
            "--seed",
            "5",
            "--ticks",
            "2",
            "--macro-tick",
            "2",
        ],
        vec![
            "run",
            RULES,
            "--seed",
            "5",
            "--ticks",
            "2",
            "--data-dir",
            d,
            "--perturb",
            "1,2",
        ],
        vec![
            "run",
            RULES,
            "--seed",
            "5",
            "--ticks",
            "2",
            "--data-dir",
            d,
            "--perturb",
            "a,b,c",
        ],
        vec![
            "run",
            RULES,
            "--seed",
            "5",
            "--ticks",
            "2",
            "--data-dir",
            d,
            "--perturb",
            "1,2,3,4",
        ],
    ] {
        let out = cli(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains("usage:"), "{args:?}");
    }
    // An empty directory holds no run.
    for command in ["replay", "recover"] {
        let out = cli(&[command, d]);
        assert_eq!(out.status.code(), Some(1), "{command}");
        assert!(stderr(&out).contains("holds no run"), "{}", stderr(&out));
    }
    // Rules that do not validate, and a data directory that is a file.
    let out = cli(&[
        "run",
        "/nonexistent/rules.toml",
        "--seed",
        "1",
        "--ticks",
        "1",
        "--data-dir",
        d,
    ]);
    assert_eq!(out.status.code(), Some(1));
    let file = dir.path().join("file");
    std::fs::write(&file, b"x").expect("writes");
    let out = run_in(&file.join("inside"), "2", &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).starts_with("error: "), "{}", stderr(&out));
}

#[test]
fn a_perturbation_flag_is_applied_in_its_tick_and_replays() {
    let dir = data_dir();
    let plain = cli(&["run", RULES, "--seed", "5", "--ticks", "6"]);
    let out = run_in(
        dir.path(),
        "6",
        &["--macro-tick", "2", "--perturb", "3,0,5000"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_ne!(
        stdout(&out),
        stdout(&plain),
        "the perturbation changed the state"
    );
    let out = cli(&["replay", path(dir.path())]);
    assert!(out.status.success(), "{}", stderr(&out));
}

/// Starts a run that would take far longer than the test, kills it with SIGKILL once its
/// chain log is `kill_at` bytes long (and its perturbation log is not empty, if `perturb`),
/// resumes it to tick 24 and returns the hash that prints.
#[cfg(unix)]
fn killed_and_resumed(kill_at: u64, perturb: bool) -> String {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let dir = data_dir();
    let mut args = vec![
        "run",
        RULES,
        "--seed",
        "5",
        "--ticks",
        "100000",
        "--data-dir",
        path(dir.path()),
        "--macro-tick",
        "2",
        "--checkpoint-every",
        "3",
    ];
    if perturb {
        args.extend(["--perturb", "9,0,5000"]);
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_driftline-cli"))
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawns");
    let size = |name: &str| std::fs::metadata(dir.path().join(name)).map_or(0, |m| m.len());
    let start = Instant::now();
    while size("chain.log") < kill_at || (perturb && size("wal.log") == 0) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the run never got that far"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    // `Child::kill` is SIGKILL on unix: the process gets no chance to flush or clean up.
    child.kill().expect("kills");
    child.wait().expect("reaps");

    let resumed = run_in(dir.path(), "24", &["--checkpoint-every", "3"]);
    assert!(resumed.status.success(), "{}", stderr(&resumed));
    let check = cli(&["replay", path(dir.path())]);
    assert!(check.status.success(), "{}", stderr(&check));
    stdout(&resumed)
}

#[cfg(unix)]
#[test]
fn a_run_killed_at_any_point_resumes_with_a_matching_chain() {
    let straight = |perturb: bool| {
        let dir = data_dir();
        let extra: &[&str] = if perturb {
            &["--perturb", "9,0,5000"]
        } else {
            &[]
        };
        let mut args = DURABLE.to_vec();
        args.extend_from_slice(extra);
        let out = run_in(dir.path(), "24", &args);
        assert!(out.status.success(), "{}", stderr(&out));
        stdout(&out)
    };
    let (plain, perturbed) = (straight(false), straight(true));
    assert_ne!(plain, perturbed);
    // The epoch record alone is a few hundred bytes; each hash record about 150 more.
    // These cut the run before the first boundary, mid-way and later, with and without a
    // perturbation waiting in the log.
    for kill_at in [1, 400, 700, 1200] {
        assert_eq!(
            killed_and_resumed(kill_at, false),
            plain,
            "killed at {kill_at} bytes"
        );
        assert_eq!(
            killed_and_resumed(kill_at, true),
            perturbed,
            "killed at {kill_at} bytes, perturbed"
        );
    }
}
