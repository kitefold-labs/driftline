//! Runs the built binary's `run` and `bench` commands on the committed benchmark rules.

use std::path::PathBuf;
use std::process::{Command, Output};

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

/// Writes `text` to a file in the test's temporary directory and returns its path.
fn temp_file(name: &str, text: &str) -> String {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, text).expect("write the file");
    path.to_str().expect("UTF-8 temp path").to_owned()
}

/// The state hash `run` prints for a seed and tick count.
fn run_hash(seed: &str, ticks: &str) -> String {
    let out = cli(&["run", RULES, "--seed", seed, "--ticks", ticks]);
    assert!(out.status.success(), "{out:?}");
    let text = stdout(&out);
    let hash = text.strip_suffix('\n').expect("one line");
    assert_eq!(hash.len(), 64, "{hash}");
    assert!(
        hash.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "{hash}"
    );
    hash.to_owned()
}

/// The report of a two-tick benchmark run without a baseline.
fn bench_report() -> serde_json::Value {
    let out = cli(&["bench", RULES, "--seed", "9", "--ticks", "2"]);
    assert!(out.status.success(), "{out:?}");
    serde_json::from_str(&stdout(&out)).expect("the report is JSON")
}

/// Benchmarks the same two ticks against `baseline`.
fn bench_against(name: &str, baseline: &serde_json::Value, max_slowdown: &str) -> Output {
    let path = temp_file(name, &baseline.to_string());
    cli(&[
        "bench",
        RULES,
        "--seed",
        "9",
        "--ticks",
        "2",
        "--baseline",
        &path,
        "--max-slowdown",
        max_slowdown,
    ])
}

#[test]
fn run_prints_the_same_hash_for_the_same_seed_ticks_and_rules() {
    let first = run_hash("9", "2");
    assert_eq!(run_hash("9", "2"), first);
    // The options may come in either order.
    let out = cli(&["run", RULES, "--ticks", "2", "--seed", "9"]);
    assert_eq!(stdout(&out), format!("{first}\n"));
}

#[test]
fn run_hash_depends_on_seed_ticks_and_rules() {
    let base = run_hash("9", "2");
    assert_ne!(run_hash("10", "2"), base);
    assert_ne!(run_hash("9", "0"), base);

    let text = std::fs::read_to_string(RULES).expect("read the benchmark rules");
    let roomier = text.replace(
        "max_organisms_per_tile = 5000",
        "max_organisms_per_tile = 5100",
    );
    let path = temp_file("roomier.toml", &roomier);
    let out = cli(&["run", &path, "--seed", "9", "--ticks", "2"]);
    assert!(out.status.success(), "{out:?}");
    assert_ne!(stdout(&out), format!("{base}\n"));
}

#[test]
fn run_with_bad_arguments_prints_usage_and_exits_two() {
    let cases: [(&[&str], &str); 9] = [
        (&["run"], "usage:"),
        (&["run", RULES], "--seed is required"),
        (&["run", RULES, "--seed", "1"], "--ticks is required"),
        (
            &["run", RULES, "--seed", "1", "--ticks"],
            "--ticks needs a value",
        ),
        (
            &["run", RULES, "--seed", "-1", "--ticks", "1"],
            "--seed must be a whole number from 0 to 18446744073709551615, not `-1`",
        ),
        (
            &["run", RULES, "--seed", "1", "--ticks", "1", "--seed", "2"],
            "--seed is given twice",
        ),
        (
            &["run", RULES, "--seed", "1", "--ticks", "1", "--tiles", "2"],
            "unknown option `--tiles`",
        ),
        (
            &[
                "run",
                RULES,
                "--seed",
                "1",
                "--ticks",
                "1",
                "--baseline",
                "b.json",
            ],
            "unknown option `--baseline`",
        ),
        (
            &["run", RULES, "extra", "--seed", "1"],
            "unexpected argument `extra`",
        ),
    ];
    for (args, message) in cases {
        let out = cli(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let stderr = stderr(&out);
        assert!(stderr.contains(message), "{args:?}: {stderr}");
        assert!(
            stderr.contains("driftline-cli run <rules.toml> --seed N --ticks N"),
            "{stderr}"
        );
        assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
    }
}

#[test]
fn run_with_a_bad_rules_file_prints_the_rules_error_and_exits_one() {
    let text = std::fs::read_to_string(RULES).expect("read the benchmark rules");
    let path = temp_file("run-unknown.toml", &format!("{text}max_enrgy = 1\n"));
    let out = cli(&["run", &path, "--seed", "1", "--ticks", "1"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let message = stderr(&out);
    assert!(
        message.starts_with(&format!("error: {path}: ")),
        "{message}"
    );
    assert!(message.contains("unknown field `max_enrgy`"), "{message}");

    let out = cli(&["run", "does-not-exist.toml", "--seed", "1", "--ticks", "1"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let message = stderr(&out);
    assert!(
        message.contains("error: cannot read does-not-exist.toml"),
        "{message}"
    );
}

#[test]
fn rules_without_room_for_the_founders_exit_one_and_say_so() {
    let text = std::fs::read_to_string(RULES).expect("read the benchmark rules");
    let small = text.replace(
        "max_organisms_per_tile = 5000",
        "max_organisms_per_tile = 4999",
    );
    let path = temp_file("small.toml", &small);
    for command in ["run", "bench"] {
        let out = cli(&[command, &path, "--seed", "1", "--ticks", "1"]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let message = stderr(&out);
        assert!(
            message
                .contains("5000 organisms per tile is above limits.max_organisms_per_tile = 4999"),
            "{message}"
        );
        assert!(out.stdout.is_empty(), "{out:?}");
    }
}

#[test]
fn bench_reports_speed_hash_commit_and_compiler_as_json() {
    let report = bench_report();
    assert!(report["ticks_per_second"].as_u64().expect("a whole number") > 0);
    assert_eq!(report["hash"], run_hash("9", "2"));
    assert_eq!(report["seed"], 9);
    assert_eq!(report["ticks"], 2);
    assert_eq!(report["organisms"], 5000);
    assert_eq!(report["runs"], 5);
    let commit = report["commit"].as_str().expect("a string");
    assert!(
        commit == "unknown"
            || (commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())),
        "{commit}"
    );
    let rustc = report["rustc"].as_str().expect("a string");
    assert!(rustc.starts_with("rustc "), "{rustc}");
}

#[test]
fn bench_gives_the_same_hash_on_two_runs() {
    assert_eq!(bench_report()["hash"], bench_report()["hash"]);
}

#[test]
fn bench_passes_against_its_own_report_with_a_lenient_threshold() {
    let mut baseline = bench_report();
    // Other keys in a baseline file are ignored.
    baseline["runner"] = "this machine".into();
    let out = bench_against("lenient.json", &baseline, "100");
    assert!(out.status.success(), "{out:?}");
    let report: serde_json::Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    assert_eq!(report["hash"], baseline["hash"]);
}

#[test]
fn bench_fails_when_the_hash_differs_from_the_baseline() {
    let mut baseline = bench_report();
    let hash = baseline["hash"].as_str().expect("a string").to_owned();
    baseline["hash"] = hash.replace(&hash[..1], "g").into();
    let out = bench_against("hash.json", &baseline, "100");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let message = stderr(&out);
    assert!(
        message.contains(&format!(
            "error: state hash {hash} differs from the baseline's"
        )),
        "{message}"
    );
    // The report is still printed, so the new numbers are not lost.
    assert!(stdout(&out).contains(&hash), "{out:?}");
}

#[test]
fn bench_fails_when_slower_than_the_baseline_by_more_than_the_threshold() {
    let mut baseline = bench_report();
    let measured = baseline["ticks_per_second"]
        .as_u64()
        .expect("a whole number");
    // No machine runs a million times faster on the second try.
    baseline["ticks_per_second"] = (measured * 1_000_000).into();
    for max_slowdown in ["0", "99"] {
        let out = bench_against("slow.json", &baseline, max_slowdown);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let message = stderr(&out);
        assert!(
            message.contains(&format!(
                "is more than {max_slowdown}% below the baseline's"
            )),
            "{message}"
        );
    }
    // At 100% nothing is too slow; only the hash is checked.
    let out = bench_against("slow.json", &baseline, "100");
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn bench_uses_the_default_threshold_without_max_slowdown() {
    let mut baseline = bench_report();
    let measured = baseline["ticks_per_second"]
        .as_u64()
        .expect("a whole number");
    baseline["ticks_per_second"] = (measured * 1_000_000).into();
    let path = temp_file("default.json", &baseline.to_string());
    let out = cli(&[
        "bench",
        RULES,
        "--seed",
        "9",
        "--ticks",
        "2",
        "--baseline",
        &path,
    ]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let message = stderr(&out);
    assert!(
        message.contains("is more than 50% below the baseline's"),
        "{message}"
    );
}

#[test]
fn bench_with_an_unreadable_baseline_exits_one() {
    let out = cli(&[
        "bench",
        RULES,
        "--seed",
        "9",
        "--ticks",
        "2",
        "--baseline",
        "no-such.json",
    ]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        stderr(&out).contains("error: cannot read no-such.json"),
        "{out:?}"
    );

    let path = temp_file("broken.json", "{\"hash\": \"00\"}");
    let out = cli(&[
        "bench",
        RULES,
        "--seed",
        "9",
        "--ticks",
        "2",
        "--baseline",
        &path,
    ]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let message = stderr(&out);
    assert!(
        message.contains("missing field `ticks_per_second`"),
        "{message}"
    );
    // Nothing was benchmarked against a baseline that cannot be read.
    assert!(out.stdout.is_empty(), "{out:?}");
}

#[test]
fn bench_with_bad_arguments_prints_usage_and_exits_two() {
    let cases: [(&[&str], &str); 4] = [
        (
            &["bench", RULES, "--seed", "1", "--ticks", "0"],
            "--ticks must be at least 1",
        ),
        (
            &[
                "bench",
                RULES,
                "--seed",
                "1",
                "--ticks",
                "1",
                "--max-slowdown",
                "10",
            ],
            "--max-slowdown needs --baseline",
        ),
        (
            &[
                "bench",
                RULES,
                "--seed",
                "1",
                "--ticks",
                "1",
                "--baseline",
                "b",
                "--max-slowdown",
                "101",
            ],
            "--max-slowdown must be 0 to 100",
        ),
        (
            &[
                "bench",
                RULES,
                "--seed",
                "1",
                "--ticks",
                "1",
                "--out",
                "report.json",
            ],
            "unknown option `--out`",
        ),
    ];
    for (args, message) in cases {
        let out = cli(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let stderr = stderr(&out);
        assert!(stderr.contains(message), "{args:?}: {stderr}");
        assert!(
            stderr.contains("driftline-cli bench <rules.toml>"),
            "{stderr}"
        );
    }
}
