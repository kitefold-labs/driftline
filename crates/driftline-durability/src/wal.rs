//! The perturbation write-ahead log: one record per perturbation, flushed before the
//! perturbation can be scheduled (design doc section 4.5).

use std::fmt;
use std::io;
use std::path::Path;

use driftline_core::canon::Reader;
use driftline_core::{Perturbation, PerturbationError};

use crate::log::{LogError, LogFile, scan};

/// Why the log could not be read or written.
#[derive(Debug)]
pub enum WalError {
    /// A record before the tail is corrupt, or the file cannot be read.
    Log(LogError),
    /// A write failed.
    Io(io::Error),
    /// A record is not a perturbation.
    Decode(PerturbationError),
    /// A `seq` is not the one that should come next.
    Sequence {
        /// The `seq` that should be next.
        expected: u64,
        /// The `seq` found.
        found: u64,
    },
}

impl fmt::Display for WalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Log(e) => write!(f, "perturbation log: {e}"),
            Self::Io(e) => write!(f, "perturbation log: {e}"),
            Self::Decode(e) => write!(f, "perturbation log: {e}"),
            Self::Sequence { expected, found } => {
                write!(
                    f,
                    "perturbation log: expected seq {expected}, found {found}"
                )
            }
        }
    }
}

impl std::error::Error for WalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Log(e) => Some(e),
            Self::Io(e) => Some(e),
            Self::Decode(e) => Some(e),
            Self::Sequence { .. } => None,
        }
    }
}

/// The perturbations in `records`, checking that `seq` counts up from 0.
fn decode(records: &[Vec<u8>]) -> Result<Vec<Perturbation>, WalError> {
    let mut entries = Vec::with_capacity(records.len());
    for (expected, payload) in (0_u64..).zip(records) {
        let mut reader = Reader::new(payload);
        let p = Perturbation::decode(&mut reader).map_err(WalError::Decode)?;
        reader
            .finish()
            .map_err(|e| WalError::Decode(PerturbationError::Encoding(e)))?;
        if p.seq != expected {
            return Err(WalError::Sequence {
                expected,
                found: p.seq,
            });
        }
        entries.push(p);
    }
    Ok(entries)
}

/// An open perturbation log.
#[derive(Debug)]
pub struct Wal {
    log: LogFile,
    next_seq: u64,
}

impl Wal {
    /// Reads the perturbations in the log at `path` without changing the file, and says
    /// whether a torn tail follows them. A missing file is an empty log.
    ///
    /// # Errors
    /// [`WalError`] if a record before the tail is corrupt or not a perturbation, or the
    /// `seq` values do not count up from 0.
    pub fn read(path: &Path) -> Result<(Vec<Perturbation>, bool), WalError> {
        let found = scan(path).map_err(WalError::Log)?;
        Ok((decode(&found.records)?, found.torn))
    }

    /// Opens the log at `path`, creating it if there is none, and cuts a torn tail from
    /// the file. Returns it with the perturbations it holds and whether a tail was cut.
    ///
    /// # Errors
    /// As [`Wal::read`].
    pub fn open(path: &Path) -> Result<(Self, Vec<Perturbation>, bool), WalError> {
        let found = scan(path).map_err(WalError::Log)?;
        let entries = decode(&found.records)?;
        let log = LogFile::open(path, found.valid_len).map_err(WalError::Io)?;
        let next_seq = u64::try_from(entries.len()).unwrap_or(u64::MAX);
        Ok((Self { log, next_seq }, entries, found.torn))
    }

    /// The `seq` the next perturbation gets.
    #[must_use]
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Appends `p` and flushes it to disk before returning.
    ///
    /// # Errors
    /// [`WalError::Sequence`] if `p.seq` is not [`Wal::next_seq`], and [`WalError::Io`] if
    /// the write fails.
    pub fn append(&mut self, p: &Perturbation) -> Result<(), WalError> {
        if p.seq != self.next_seq {
            return Err(WalError::Sequence {
                expected: self.next_seq,
                found: p.seq,
            });
        }
        let mut payload = Vec::new();
        p.encode(&mut payload);
        self.log.append(&payload).map_err(WalError::Io)?;
        self.next_seq += 1;
        Ok(())
    }
}
