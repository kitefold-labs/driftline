//! A measurement export of telemetry volume (design doc section 4.6): writes the tape,
//! census, events and genotype tree as zstd-compressed Parquet files and reports their
//! sizes.
//!
//! This is not a production writer. It loads the rows into an unsealed in-memory DuckDB
//! connection with the store's own table definitions and loader, runs `COPY ... TO` once per
//! table, and reads the file sizes. The sealed [`crate::TelemetryStore`] is unchanged.

use std::fmt;
use std::path::Path;

use duckdb::{Connection, params};

use crate::store::{SCHEMA, load};
use crate::{DemographicTape, Telemetry};

const TAPE_SCHEMA: &str = "
CREATE TABLE tape (tick UBIGINT, tile USMALLINT, tier VARCHAR, asexual_births UINTEGER,
    sexual_births UINTEGER, deaths UINTEGER, migrations_in UINTEGER, migrations_out UINTEGER,
    promotions_out UINTEGER, promotions_in UINTEGER, abiogenesis UINTEGER);
";

/// Compressed bytes of each exported file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    /// `tape.parquet`.
    pub tape: u64,
    /// `census.parquet`.
    pub census: u64,
    /// `events.parquet`.
    pub events: u64,
    /// `genotypes.parquet` and `extinct_clades.parquet`: the tree and what was folded out of
    /// it.
    pub tree: u64,
}

impl Volume {
    /// The sum of all files.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.tape + self.census + self.events + self.tree
    }
}

/// Why an export failed.
#[derive(Debug)]
pub enum VolumeError {
    /// DuckDB could not load the rows or write a file.
    Db(String),
    /// A file could not be measured.
    Io(String),
}

impl fmt::Display for VolumeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(m) => write!(f, "parquet export failed: {m}"),
            Self::Io(m) => write!(f, "cannot measure the parquet files: {m}"),
        }
    }
}

impl std::error::Error for VolumeError {}

impl From<duckdb::Error> for VolumeError {
    fn from(e: duckdb::Error) -> Self {
        Self::Db(e.to_string())
    }
}

/// The names of the exported tables, which are also the file stems in `dir`.
const TABLES: [&str; 5] = ["tape", "census", "events", "genotypes", "extinct_clades"];

/// Writes `tape`, `telemetry`'s census, events and tree to `dir` as `<table>.parquet`
/// (zstd) and returns the compressed bytes. `dir` must exist.
///
/// # Errors
/// [`VolumeError`] if DuckDB cannot write a file (including a missing or unwritable `dir`)
/// or a file cannot be measured.
pub fn export(
    telemetry: &Telemetry,
    tape: &DemographicTape,
    dir: &Path,
) -> Result<Volume, VolumeError> {
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(SCHEMA)?;
    conn.execute_batch(TAPE_SCHEMA)?;
    load(&conn, telemetry)?;
    let mut rows = conn.appender("tape")?;
    for r in tape.rows() {
        let c = &r.counts;
        rows.append_row(params![
            r.tick,
            r.tile,
            r.tier.name(),
            c.asexual_births,
            c.sexual_births,
            c.deaths,
            c.migrations_in,
            c.migrations_out,
            c.promotions_out,
            c.promotions_in,
            c.abiogenesis
        ])?;
    }
    rows.flush()?;
    for table in TABLES {
        let file = dir.join(format!("{table}.parquet"));
        let file = file
            .to_str()
            .ok_or_else(|| VolumeError::Io(format!("{} is not valid UTF-8", file.display())))?;
        conn.execute_batch(&format!(
            "COPY {table} TO '{}' (FORMAT PARQUET, COMPRESSION ZSTD);",
            file.replace('\'', "''")
        ))?;
    }
    let size = |table: &str| {
        let file = dir.join(format!("{table}.parquet"));
        std::fs::metadata(&file)
            .map(|m| m.len())
            .map_err(|e| VolumeError::Io(format!("{}: {e}", file.display())))
    };
    Ok(Volume {
        tape: size("tape")?,
        census: size("census")?,
        events: size("events")?,
        tree: size("genotypes")? + size("extinct_clades")?,
    })
}

/// The rows of `<dir>/<table>.parquet`, as DuckDB reads them back.
///
/// # Errors
/// [`VolumeError::Db`] if the file is missing or is not Parquet.
pub fn parquet_rows(dir: &Path, table: &str) -> Result<u64, VolumeError> {
    let file = dir.join(format!("{table}.parquet"));
    let file = file
        .to_str()
        .ok_or_else(|| VolumeError::Io(format!("{} is not valid UTF-8", file.display())))?;
    let n: i64 = Connection::open_in_memory()?.query_row(
        &format!(
            "SELECT count(*) FROM read_parquet('{}')",
            file.replace('\'', "''")
        ),
        [],
        |r| r.get(0),
    )?;
    u64::try_from(n).map_err(|e| VolumeError::Db(e.to_string()))
}

/// The version of the bundled DuckDB, for recording next to a measurement.
///
/// # Errors
/// [`VolumeError::Db`] if DuckDB cannot answer.
pub fn duckdb_version() -> Result<String, VolumeError> {
    Ok(Connection::open_in_memory()?.query_row("SELECT version()", [], |r| r.get(0))?)
}
