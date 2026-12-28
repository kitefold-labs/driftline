use super::*;
use crate::TelemetryConfig;

#[path = "../../tests/common/mod.rs"]
mod common;

#[test]
fn the_configuration_is_locked_even_without_the_statement_check() {
    let telemetry = Telemetry::new(&common::world(7), TelemetryConfig::default());
    let s = TelemetryStore::build(&telemetry, QueryLimits::default()).expect("builds");
    // `query` refuses SET, so use the connection directly to prove DuckDB's own lock holds.
    for sql in [
        "SET enable_external_access = true",
        "SET lock_configuration = false",
        "SET memory_limit = '8GB'",
    ] {
        let err = s.conn.execute_batch(sql).expect_err(sql).to_string();
        assert!(err.contains("locked"), "{sql}: {err}");
    }
}
