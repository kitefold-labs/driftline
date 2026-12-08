//! Runs the built binary's `run` and `bench` commands on the committed benchmark rules.

use std::path::PathBuf;
use std::process::{Command, Output};

/// The committed rules of the benchmark world: 5,000 founders on a tile that holds 5,000.
const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/bench/rules.toml");

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_driftline-cli"))
        .args(args)
        .output()
        .expect("run driftline-cli")
}

/// A path for a scratch file, as a string.
fn temp(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    path.to_str().expect("UTF-8 temp path").to_owned()
}

/// Writes `text` to a scratch file and returns its path.
fn file(name: &str, text: &str) -> String {
    let path = temp(name);
    std::fs::write(&path, text).expect("write the scratch file");
    path
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("UTF-8 stdout")
}

fn stderr(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).expect("UTF-8 stderr")
}

/// The state hash `run` prints for the benchmark rules.
fn run_hash(seed: &str, ticks: &str) -> String {
    let out = cli(&["run", RULES, "--seed", seed, "--ticks", ticks]);
    assert!(out.status.success(), "{out:?}");
    let text = stdout(&out);
    let hash = text.trim_end();
    assert_eq!(text, format!("{hash}\n"), "one line");
    assert!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "{hash}"
    );
    hash.to_owned()
}

/// The value of a number or string field in a `bench` report.
fn field<'a>(report: &'a str, key: &str) -> &'a str {
    let start = format!("  \"{key}\": ");
    let line = report
        .lines()
        .find_map(|line| line.strip_prefix(start.as_str()))
        .unwrap_or_else(|| panic!("no {key} in {report}"));
    line.trim_end_matches(',').trim_matches('"')
}

/// `bench` on the benchmark rules for seed 3 and 2 ticks, with extra arguments.
fn bench(extra: &[&str]) -> Output {
    let mut args = vec!["bench", RULES, "--seed", "3", "--ticks", "2"];
    args.extend_from_slice(extra);
    cli(&args)
}

#[test]
fn run_prints_the_same_hash_every_time() {
    let first = run_hash("3", "2");
    assert_eq!(run_hash("3", "2"), first);
    // Flags may come in either order.
    let out = cli(&["run", RULES, "--ticks", "2", "--seed", "3"]);
    assert_eq!(stdout(&out).trim_end(), first);
}

#[test]
fn run_hash_depends_on_the_seed_and_the_tick_count() {
    let base = run_hash("3", "2");
    assert_ne!(run_hash("4", "2"), base);
    assert_ne!(run_hash("3", "1"), base);
}

/// With room on the tile the founders divide, so the rules reach the hash.
#[test]
fn run_hash_depends_on_the_rules() {
    let rules = std::fs::read_to_string(RULES).expect("read the benchmark rules");
    let roomy = rules.replace(
        "max_organisms_per_tile = 5000",
        "max_organisms_per_tile = 6000",
    );
    assert_ne!(roomy, rules);
    let path = file("roomy.toml", &roomy);
    let out = cli(&["run", &path, "--seed", "3", "--ticks", "2"]);
    assert!(out.status.success(), "{out:?}");
    assert_ne!(stdout(&out).trim_end(), run_hash("3", "2"));
}

#[test]
fn run_with_a_bad_rules_file_keeps_the_validation_error_and_exits_one() {
    let rules = std::fs::read_to_string(RULES).expect("read the benchmark rules");
    let path = file(
        "run-bad.toml",
        &rules.replace("max_energy = 1024", "max_energy = 40000"),
    );
    for command in ["run", "bench"] {
        let out = cli(&[command, &path, "--seed", "1", "--ticks", "1"]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let expected = format!("error: {path}: limits.max_energy = 40000 is out of range");
        assert!(stderr(&out).contains(&expected), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
    }
    let out = cli(&["run", "does-not-exist.toml", "--seed", "1", "--ticks", "1"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(&out);
    assert!(
        stderr.contains("error: cannot read does-not-exist.toml"),
        "{stderr}"
    );
}

#[test]
fn rules_too_small_for_the_founders_exit_one() {
    let rules = std::fs::read_to_string(RULES).expect("read the benchmark rules");
    let path = file(
        "small.toml",
        &rules.replace(
            "max_organisms_per_tile = 5000",
            "max_organisms_per_tile = 4999",
        ),
    );
    for command in ["run", "bench"] {
        let out = cli(&[command, &path, "--seed", "1", "--ticks", "1"]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let stderr = stderr(&out);
        assert!(
            stderr.contains(
                "error: 5000 founders per tile do not fit limits.max_organisms_per_tile = 4999"
            ),
            "{stderr}"
        );
    }
}

#[test]
fn bad_arguments_print_usage_and_exit_two() {
    let cases: [(&[&str], &str); 12] = [
        (&["run"], ""),
        (&["run", RULES], ""),
        (&["run", RULES, "--seed", "1"], ""),
        (&["bench", RULES, "--ticks", "1"], ""),
        (
            &["run", RULES, "--seed", "1", "--ticks"],
            "--ticks needs a value",
        ),
        (
            &["run", RULES, "--seed", "1", "--ticks", "1", "extra"],
            "unknown argument `extra`",
        ),
        (
            &["run", RULES, "--seed", "x", "--ticks", "1"],
            "--seed needs a whole number, not `x`",
        ),
        (
            &["run", RULES, "--seed", "1", "--ticks", "-1"],
            "--ticks needs a whole number, not `-1`",
        ),
        (
            &["run", RULES, "--seed", "1", "--seed", "2", "--ticks", "1"],
            "--seed is given twice",
        ),
        // `run` has no baseline.
        (
            &[
                "run",
                RULES,
                "--seed",
                "1",
                "--ticks",
                "1",
                "--baseline",
                "b",
            ],
            "unknown argument `--baseline`",
        ),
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
                "101",
            ],
            "--max-slowdown at most 100",
        ),
    ];
    for (args, message) in cases {
        let out = cli(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        let stderr = stderr(&out);
        assert!(stderr.contains(message), "{args:?}: {stderr}");
        assert!(
            stderr.contains("usage: driftline-cli"),
            "{args:?}: {stderr}"
        );
        assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
    }
}

#[test]
fn bench_reports_the_run_hash_and_the_throughput_as_json() {
    let path = temp("report.json");
    let out = bench(&["--out", &path]);
    assert!(out.status.success(), "{out:?}");
    let report = stdout(&out);
    assert!(
        report.starts_with("{\n") && report.ends_with("\n}\n"),
        "{report}"
    );
    // Five runs of the same world agreed, and it is the world `run` steps.
    assert_eq!(field(&report, "hash"), run_hash("3", "2"));
    assert!(
        field(&report, "ticks_per_second")
            .parse::<u64>()
            .expect("a number")
            > 0
    );
    for (key, value) in [
        ("seed", "3"),
        ("ticks", "2"),
        ("tiles", "1"),
        ("organisms", "5000"),
        ("runs", "5"),
    ] {
        assert_eq!(field(&report, key), value, "{key}");
    }
    assert_ne!(field(&report, "commit"), "");
    assert!(field(&report, "rustc").starts_with("rustc "), "{report}");
    // The file holds what was printed.
    let written = std::fs::read_to_string(&path).expect("read the report");
    assert_eq!(written, report);
}

#[test]
fn bench_twice_gives_the_same_hash() {
    let hash = |out: Output| field(&stdout(&out), "hash").to_owned();
    assert_eq!(hash(bench(&[])), hash(bench(&[])));
}

#[test]
fn bench_passes_a_lenient_baseline() {
    let hash = run_hash("3", "2");
    let baseline = file(
        "lenient.toml",
        &format!("# Any machine is this fast.\nticks_per_second = 1\nhash = \"{hash}\"\n"),
    );
    let out = bench(&["--baseline", &baseline]);
    assert!(out.status.success(), "{out:?}");
    // A baseline no machine reaches passes once any slowdown is allowed.
    let fast = file(
        "fast-allowed.toml",
        &format!("ticks_per_second = 1000000000000\nhash = \"{hash}\"\n"),
    );
    let out = bench(&["--baseline", &fast, "--max-slowdown", "100"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn bench_fails_a_baseline_it_is_too_slow_for() {
    let hash = run_hash("3", "2");
    let baseline = file(
        "fast.toml",
        &format!("ticks_per_second = 1000000000000\nhash = \"{hash}\"\n"),
    );
    for (extra, percent) in [(&[][..], "25%"), (&["--max-slowdown", "99"][..], "99%")] {
        let mut args = vec!["--baseline", baseline.as_str()];
        args.extend_from_slice(extra);
        let out = bench(&args);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let stderr = stderr(&out);
        assert!(
            stderr.contains(&format!(
                "ticks/s is more than {percent} below the baseline's 1000000000000"
            )),
            "{stderr}"
        );
        // The report is still printed, so the failing number is on record.
        assert!(stdout(&out).contains("\"ticks_per_second\""), "{out:?}");
    }
}

#[test]
fn bench_fails_a_baseline_with_another_hash() {
    let wrong = "0".repeat(64);
    let baseline = file(
        "wrong-hash.toml",
        &format!("ticks_per_second = 1\nhash = \"{wrong}\"\n"),
    );
    let out = bench(&["--baseline", &baseline]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(&out);
    let expected = format!(
        "error: state hash {} differs from the baseline's {wrong}",
        run_hash("3", "2")
    );
    assert!(stderr.contains(&expected), "{stderr}");
}

#[test]
fn bench_rejects_a_baseline_it_cannot_use() {
    let cases = [
        ("not toml", "TOML parse error"),
        ("hash = \"00\"\n", "ticks_per_second must be a whole number"),
        (
            "ticks_per_second = -5\nhash = \"00\"\n",
            "ticks_per_second must be a whole number",
        ),
        ("ticks_per_second = 5\nhash = 7\n", "hash must be a string"),
    ];
    for (text, message) in cases {
        let baseline = file("unusable.toml", text);
        let out = bench(&["--baseline", &baseline]);
        assert_eq!(out.status.code(), Some(1), "{text}: {out:?}");
        let stderr = stderr(&out);
        assert!(stderr.contains(&format!("error: {baseline}: ")), "{stderr}");
        assert!(stderr.contains(message), "{text}: {stderr}");
        // It fails before any run, so there is no report.
        assert!(out.stdout.is_empty(), "{text}: {out:?}");
    }
    let out = bench(&["--baseline", "does-not-exist.toml"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(&out);
    assert!(
        stderr.contains("error: cannot read does-not-exist.toml"),
        "{stderr}"
    );
}

#[test]
fn bench_reports_a_report_file_it_cannot_write() {
    let path = temp("no-such-directory/report.json");
    let out = bench(&["--out", &path]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stderr = stderr(&out);
    assert!(
        stderr.contains(&format!("error: cannot write {path}")),
        "{stderr}"
    );
}
