//! The sealed store: read-only queries, denied operations and limits.

mod common;

use driftline_telemetry::{QueryError, QueryLimits, Telemetry, TelemetryConfig, TelemetryStore};
use std::time::Duration;

fn store(limits: QueryLimits) -> TelemetryStore {
    let mut world = common::world(7);
    let mut telemetry = Telemetry::new(&world, TelemetryConfig::default());
    telemetry.run(&mut world, 2);
    TelemetryStore::build(&telemetry, limits).expect("builds")
}

#[test]
fn select_and_with_select_run() {
    let s = store(QueryLimits::default());
    assert_eq!(s.query("SELECT 1 + 1").expect("runs").rows, [["2"]]);
    assert_eq!(
        s.query("SELECT 2;")
            .expect("a trailing semicolon is one statement")
            .rows,
        [["2"]]
    );
    let with = s.query("WITH t AS (SELECT count(*) AS n FROM genotypes) SELECT n > 0 FROM t");
    assert_eq!(with.expect("runs").rows, [["true"]]);
}

#[test]
fn anything_but_one_select_is_refused() {
    let s = store(QueryLimits::default());
    for sql in [
        "COPY genotypes TO '/tmp/driftline-denied.csv'",
        "ATTACH ':memory:' AS other",
        "INSTALL httpfs",
        "LOAD json",
        "SET enable_external_access = true",
        "PRAGMA database_size",
        "DELETE FROM census",
        "WITH t AS (SELECT 1) DELETE FROM census",
        "INSERT INTO census SELECT * FROM census",
        "DROP TABLE census",
        "CREATE TABLE x AS SELECT 1",
        "SELECT 1; SELECT 2",
        "SELECT 1; DROP TABLE census",
        "",
    ] {
        assert_eq!(s.query(sql), Err(QueryError::NotReadOnly), "{sql}");
    }
    assert_eq!(
        s.query("SELECT count(*) > 0 FROM census")
            .expect("runs")
            .rows,
        [["true"]]
    );
}

#[test]
fn a_syntax_error_is_a_database_error() {
    let s = store(QueryLimits::default());
    let err = s.query("SELEC").expect_err("does not parse");
    assert!(
        matches!(&err, QueryError::Db(m) if m.contains("syntax error")),
        "{err:?}"
    );
    assert!(matches!(
        s.query("SELECT * FROM missing"),
        Err(QueryError::Db(_))
    ));
}

#[test]
fn file_and_network_reads_fail() {
    let s = store(QueryLimits::default());
    for sql in [
        "SELECT * FROM read_csv('/etc/passwd')",
        "SELECT * FROM read_text('/etc/passwd')",
        "SELECT * FROM glob('/*')",
        "SELECT * FROM read_csv('http://127.0.0.1:9/x.csv')",
        "SELECT * FROM read_parquet('https://127.0.0.1:9/x.parquet')",
    ] {
        let err = s.query(sql).expect_err(sql);
        assert!(matches!(err, QueryError::Db(_)), "{sql}: {err}");
    }
    let err = s
        .query("SELECT * FROM read_text('/etc/passwd')")
        .expect_err("denied")
        .to_string();
    assert!(
        err.contains("disabled by configuration"),
        "denied by the setting, not by a missing file: {err}"
    );
}

#[test]
fn the_configuration_is_locked_even_without_the_statement_check() {
    let s = store(QueryLimits::default());
    // `query` refuses SET, so go around it to prove DuckDB's own lock holds.
    for sql in [
        "SET enable_external_access = true",
        "SET lock_configuration = false",
        "SET memory_limit = '8GB'",
    ] {
        let err = s.raw(sql).expect_err(sql);
        assert!(err.contains("locked"), "{sql}: {err}");
    }
}

#[test]
fn more_rows_than_the_cap_is_an_error_and_exactly_the_cap_is_not() {
    let s = store(QueryLimits {
        max_rows: 5,
        ..QueryLimits::default()
    });
    assert_eq!(
        s.query("SELECT * FROM range(5)")
            .expect("at the cap")
            .rows
            .len(),
        5
    );
    assert_eq!(s.query("SELECT * FROM range(6)"), Err(QueryError::RowLimit));
}

#[test]
fn a_slow_query_is_interrupted_at_the_time_limit() {
    let s = store(QueryLimits {
        timeout: Duration::from_millis(300),
        ..QueryLimits::default()
    });
    let started = std::time::Instant::now();
    let slow =
        "SELECT count(*) FROM range(3000000) a, range(3000000) b WHERE (a.range + b.range) % 7 = 1";
    assert_eq!(s.query(slow), Err(QueryError::Timeout));
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "stopped long before it would finish"
    );
    assert_eq!(
        s.query("SELECT 1").expect("the store still works").rows,
        [["1"]]
    );
}

#[test]
fn a_query_over_the_memory_limit_fails() {
    let s = store(QueryLimits {
        memory_limit: "10MB".into(),
        ..QueryLimits::default()
    });
    let big = "SELECT length(string_agg(range::VARCHAR, ',')) FROM range(30000000)";
    assert_eq!(s.query(big), Err(QueryError::Memory));
    assert_eq!(
        s.query("SELECT 1").expect("the store still works").rows,
        [["1"]]
    );
}

#[test]
fn the_limits_are_applied_to_the_connection() {
    let s = store(QueryLimits {
        threads: 2,
        ..QueryLimits::default()
    });
    let rows = |sql| s.query(sql).expect("runs").rows;
    assert_eq!(rows("SELECT current_setting('threads')"), [["2"]]);
    assert_eq!(
        rows("SELECT current_setting('enable_external_access')"),
        [["false"]]
    );
    assert_eq!(
        rows("SELECT current_setting('lock_configuration')"),
        [["true"]]
    );
}
