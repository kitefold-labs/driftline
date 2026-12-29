//! A sealed, in-process DuckDB store over a run's telemetry (design doc section 4.6).
//!
//! The store is loaded once and then sealed: external file and network access are turned
//! off, memory and threads are capped, and the configuration is locked. After that the
//! only way in is [`TelemetryStore::query`], which runs one `SELECT` under a row cap and
//! a time limit. A sealed store never changes; a newer snapshot is a new store.
//!
//! Tables: `genotypes`, `census`, `events` and `extinct_clades`. Genomes are not loaded;
//! `genotypes.hash` names them, and the [`crate::GenotypeTree`] holds them.

use crate::event::SimEvent;
use crate::{CensusRow, Telemetry};
use duckdb::types::Value;
use duckdb::{Connection, params};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Limits a sealed store enforces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryLimits {
    /// DuckDB memory limit, such as `"256MB"`.
    pub memory_limit: String,
    /// DuckDB worker threads.
    pub threads: u32,
    /// Most rows a query may return.
    pub max_rows: u64,
    /// Longest a query may run.
    pub timeout: Duration,
}

impl Default for QueryLimits {
    fn default() -> Self {
        Self {
            memory_limit: "256MB".into(),
            threads: 1,
            max_rows: 10_000,
            timeout: Duration::from_secs(5),
        }
    }
}

/// Loading the store failed.
#[derive(Debug)]
pub struct StoreError(duckdb::Error);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "telemetry store: {}", self.0)
    }
}

impl std::error::Error for StoreError {}

impl From<duckdb::Error> for StoreError {
    fn from(e: duckdb::Error) -> Self {
        Self(e)
    }
}

/// Why a query was refused or stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryError {
    /// Not exactly one `SELECT` (or `WITH ... SELECT`) statement.
    NotReadOnly,
    /// The result had more rows than the cap.
    RowLimit,
    /// The query ran past its time limit and was interrupted.
    Timeout,
    /// The query needed more memory than the limit.
    Memory,
    /// DuckDB rejected or failed the query; the message is its own.
    Db(String),
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotReadOnly => f.write_str("only a single SELECT statement is allowed"),
            Self::RowLimit => f.write_str("the result has more rows than the limit"),
            Self::Timeout => f.write_str("the query ran past its time limit"),
            Self::Memory => f.write_str("the query needed more memory than the limit"),
            Self::Db(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for QueryError {}

/// A query's result: every value as text, `NULL` for a null.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryResult {
    /// Column names.
    pub columns: Vec<String>,
    /// Rows, in the order the query returned them.
    pub rows: Vec<Vec<String>>,
}

/// A sealed telemetry database.
pub struct TelemetryStore {
    conn: Connection,
    limits: QueryLimits,
}

impl fmt::Debug for TelemetryStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TelemetryStore")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

pub(crate) const SCHEMA: &str = "
CREATE TABLE genotypes (genotype UINTEGER, hash BLOB, parent_a UINTEGER, parent_b UINTEGER,
    species UINTEGER, origin_tick UBIGINT, origin_tile USMALLINT, live_count UINTEGER,
    peak_abundance UINTEGER, last_seen UBIGINT);
CREATE TABLE census (tick UBIGINT, tile USMALLINT, genotype UINTEGER, tier VARCHAR,
    count UINTEGER);
CREATE TABLE events (seq UBIGINT, tick UBIGINT, event VARCHAR, tile USMALLINT,
    genotype UINTEGER, hash BLOB, parent_a UINTEGER, parent_b UINTEGER, species UINTEGER,
    parent_species UINTEGER, perturbation_kind UINTEGER, epoch_id UBIGINT);
CREATE TABLE extinct_clades (clade_root UINTEGER, genotypes UBIGINT,
    peak_abundance UINTEGER, first_tick UBIGINT, last_tick UBIGINT);
";

impl TelemetryStore {
    /// Loads `telemetry` (rows in tick, tile and genotype order, so two same-seed runs give
    /// identical tables) and seals the store with `limits`.
    ///
    /// # Errors
    /// If DuckDB fails to load the rows or accept a setting.
    pub fn build(telemetry: &Telemetry, limits: QueryLimits) -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        load(&conn, telemetry)?;
        // The JSON extension is linked in but loads on first use; do it before sealing.
        conn.query_row("SELECT json_serialize_sql('SELECT 1')", [], |_| Ok(()))?;
        conn.execute_batch(&format!(
            "SET enable_external_access = false;
             SET autoinstall_known_extensions = false;
             SET autoload_known_extensions = false;
             SET memory_limit = '{}';
             SET threads = {};
             SET lock_configuration = true;",
            limits.memory_limit.replace('\'', "''"),
            limits.threads
        ))?;
        Ok(Self { conn, limits })
    }

    /// Runs one `SELECT` statement.
    ///
    /// # Errors
    /// [`QueryError::NotReadOnly`] if `sql` is not exactly one `SELECT` or `WITH ... SELECT`
    /// statement; [`QueryError::RowLimit`], [`QueryError::Timeout`] and
    /// [`QueryError::Memory`] when a limit stops it; [`QueryError::Db`] for any other
    /// DuckDB error, such as a syntax error or a read of a file.
    ///
    /// # Panics
    /// If the timer thread panics.
    pub fn query(&self, sql: &str) -> Result<QueryResult, QueryError> {
        self.require_select(sql)?;
        let timed_out = Arc::new(AtomicBool::new(false));
        let (done, wait) = mpsc::channel::<()>();
        let (handle, flag, timeout) = (
            self.conn.interrupt_handle(),
            Arc::clone(&timed_out),
            self.limits.timeout,
        );
        let timer = std::thread::spawn(move || {
            // Dropping `done` ends the wait early; only a real timeout interrupts.
            if wait.recv_timeout(timeout) == Err(mpsc::RecvTimeoutError::Timeout) {
                flag.store(true, Ordering::SeqCst);
                handle.interrupt();
            }
        });
        let result = self.run(sql);
        drop(done);
        timer.join().expect("timer thread does not panic");
        result.map_err(|e| match e {
            QueryError::Db(_) if timed_out.load(Ordering::SeqCst) => QueryError::Timeout,
            QueryError::Db(m) if m.contains("Out of Memory") => QueryError::Memory,
            e => e,
        })
    }

    /// Lets DuckDB's own parser decide: `json_serialize_sql` serializes `SELECT` statements
    /// only and reports an error for anything else, including `WITH ... DELETE`. Exactly
    /// one statement must come back, so `SELECT 1; SELECT 2` is refused too. Text that does
    /// not parse at all is a [`QueryError::Db`] with the parser's message.
    fn require_select(&self, sql: &str) -> Result<(), QueryError> {
        let (statements, error_type, message): (i64, Option<String>, Option<String>) = self
            .conn
            .query_row(
                "SELECT coalesce(json_array_length(json_extract(s, '$.statements')), 0),
                        json_extract_string(s, '$.error_type'),
                        json_extract_string(s, '$.error_message')
                 FROM (SELECT json_serialize_sql(?) AS s)",
                [sql],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| QueryError::Db(e.to_string()))?;
        if error_type.as_deref() == Some("parser") {
            Err(QueryError::Db(message.unwrap_or_default()))
        } else if statements == 1 {
            Ok(())
        } else {
            Err(QueryError::NotReadOnly)
        }
    }

    fn run(&self, sql: &str) -> Result<QueryResult, QueryError> {
        let db = |e: duckdb::Error| QueryError::Db(e.to_string());
        let mut stmt = self.conn.prepare(sql).map_err(db)?;
        let mut rows = stmt.query([]).map_err(db)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(db)? {
            if u64::try_from(out.len()).unwrap_or(u64::MAX) >= self.limits.max_rows {
                return Err(QueryError::RowLimit);
            }
            let n = row.as_ref().column_count();
            let values = (0..n)
                .map(|i| row.get::<_, Value>(i).map(|v| show(&v)))
                .collect::<Result<Vec<_>, _>>()
                .map_err(db)?;
            out.push(values);
        }
        let columns = rows
            .as_ref()
            .map_or_else(Vec::new, duckdb::Statement::column_names);
        Ok(QueryResult { columns, rows: out })
    }
}

/// A value as text; `NULL` for a null, lowercase hex for a blob.
fn show(v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Text(s) => s.clone(),
        Value::Blob(b) => b.iter().fold(String::new(), |s, x| s + &format!("{x:02x}")),
        Value::Boolean(x) => x.to_string(),
        Value::TinyInt(x) => x.to_string(),
        Value::SmallInt(x) => x.to_string(),
        Value::Int(x) => x.to_string(),
        Value::BigInt(x) => x.to_string(),
        Value::HugeInt(x) => x.to_string(),
        Value::UTinyInt(x) => x.to_string(),
        Value::USmallInt(x) => x.to_string(),
        Value::UInt(x) => x.to_string(),
        Value::UBigInt(x) => x.to_string(),
        Value::Float(x) => x.to_string(),
        Value::Double(x) => x.to_string(),
        other => format!("{other:?}"),
    }
}

/// One event as a row of the `events` table: columns an event does not have are `None`.
#[derive(Default)]
struct EventRow {
    name: &'static str,
    tick: u64,
    tile: Option<u16>,
    genotype: Option<u32>,
    hash: Option<[u8; 32]>,
    parent_a: Option<u32>,
    parent_b: Option<u32>,
    species: Option<u32>,
    parent_species: Option<u32>,
    perturbation_kind: Option<u32>,
    epoch_id: Option<u64>,
}

impl EventRow {
    fn of(e: &SimEvent) -> Self {
        let base = Self::default();
        match e {
            SimEvent::GenotypeCreated {
                tick,
                tile,
                genotype,
                hash,
                parent_a,
                parent_b,
                species,
            } => Self {
                name: "GenotypeCreated",
                tick: *tick,
                tile: Some(*tile),
                genotype: Some(genotype.0),
                hash: Some(*hash),
                parent_a: parent_a.map(|p| p.0),
                parent_b: parent_b.map(|p| p.0),
                species: Some(*species),
                ..base
            },
            SimEvent::GenotypeExtinct { tick, genotype } => Self {
                name: "GenotypeExtinct",
                tick: *tick,
                genotype: Some(genotype.0),
                ..base
            },
            SimEvent::SpeciesFounded {
                tick,
                species,
                parent_species,
                founder,
            } => Self {
                name: "SpeciesFounded",
                tick: *tick,
                genotype: Some(founder.0),
                species: Some(*species),
                parent_species: *parent_species,
                ..base
            },
            SimEvent::Abiogenesis {
                tick,
                tile,
                genotype,
            } => Self {
                name: "Abiogenesis",
                tick: *tick,
                tile: Some(*tile),
                genotype: Some(genotype.0),
                ..base
            },
            SimEvent::Perturbation { tick, kind, tile } => Self {
                name: "Perturbation",
                tick: *tick,
                tile: Some(*tile),
                perturbation_kind: Some(*kind),
                ..base
            },
            SimEvent::EpochTransition { tick, epoch_id } => Self {
                name: "EpochTransition",
                tick: *tick,
                epoch_id: Some(*epoch_id),
                ..base
            },
        }
    }
}

pub(crate) fn load(conn: &Connection, t: &Telemetry) -> duckdb::Result<()> {
    let mut genotypes = conn.appender("genotypes")?;
    for (id, n) in t.tree().nodes() {
        genotypes.append_row(params![
            id.0,
            &n.hash[..],
            n.parent_a.map(|p| p.0),
            n.parent_b.map(|p| p.0),
            n.species,
            n.origin_tick,
            n.origin_tile,
            n.live_count,
            n.peak_abundance,
            n.last_seen
        ])?;
    }
    let mut census = conn.appender("census")?;
    for CensusRow {
        tick,
        tile,
        genotype,
        tier,
        count,
    } in t.census()
    {
        census.append_row(params![tick, tile, genotype, tier.name(), count])?;
    }
    let mut events = conn.appender("events")?;
    for (seq, e) in (0_u64..).zip(t.tree().events()) {
        let r = EventRow::of(e);
        events.append_row(params![
            seq,
            r.tick,
            r.name,
            r.tile,
            r.genotype,
            r.hash.as_ref().map(|h| &h[..]),
            r.parent_a,
            r.parent_b,
            r.species,
            r.parent_species,
            r.perturbation_kind,
            r.epoch_id
        ])?;
    }
    let mut clades = conn.appender("extinct_clades")?;
    for c in t.tree().summaries() {
        clades.append_row(params![
            c.clade_root.0,
            c.genotypes,
            c.peak_abundance,
            c.first_tick,
            c.last_tick
        ])?;
    }
    // Dropping an appender flushes it too, but ignores a failure.
    for appender in [&mut genotypes, &mut census, &mut events, &mut clades] {
        appender.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
