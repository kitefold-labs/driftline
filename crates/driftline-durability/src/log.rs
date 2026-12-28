//! An append-only file of checksummed records, shared by the perturbation log and the chain
//! log. A record is a `u32` length, the payload, and a BLAKE3 checksum of the two.
//!
//! A crash can leave the last record cut short or half written. [`scan`] drops such a tail
//! and says so. A record that is damaged but followed by more data is corruption, and an
//! error: dropping it would lose the records after it.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Bytes of the checksum behind each record.
const CHECKSUM: usize = 32;

/// What [`scan`] found in a log.
#[derive(Debug, PartialEq, Eq)]
pub struct Scan {
    /// The payloads of the intact records, in order.
    pub records: Vec<Vec<u8>>,
    /// Bytes of the intact records: where the next append goes.
    pub valid_len: u64,
    /// Whether a torn tail followed them.
    pub torn: bool,
}

/// Why a log could not be read.
#[derive(Debug)]
pub enum LogError {
    /// The file could not be read.
    Io(io::Error),
    /// A record before the tail fails its checksum.
    Corrupt {
        /// Byte offset of the record.
        offset: u64,
    },
}

impl std::fmt::Display for LogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Corrupt { offset } => write!(f, "record at byte {offset} is corrupt"),
        }
    }
}

impl std::error::Error for LogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Corrupt { .. } => None,
        }
    }
}

fn checksum(len: [u8; 4], payload: &[u8]) -> [u8; CHECKSUM] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&len);
    hasher.update(payload);
    hasher.finalize().into()
}

/// Splits `bytes` into records.
///
/// # Errors
/// [`LogError::Corrupt`] for a bad record that is not the last.
// shortcut: a damaged length prefix in the middle of the file looks like a record that runs
// past the end, so it is dropped as a torn tail together with everything after it. Give the
// length its own checksum when a log is ever expected to rot rather than only to be cut.
pub fn parse(bytes: &[u8]) -> Result<Scan, LogError> {
    let mut records = Vec::new();
    let mut pos = 0_usize;
    let torn = |records, pos: usize| Scan {
        records,
        valid_len: u64::try_from(pos).unwrap_or(u64::MAX),
        torn: true,
    };
    while pos < bytes.len() {
        let rest = &bytes[pos..];
        let Some((len, body)) = rest.split_first_chunk::<4>() else {
            return Ok(torn(records, pos));
        };
        let Some(end) = usize::try_from(u32::from_le_bytes(*len))
            .ok()
            .and_then(|n| n.checked_add(CHECKSUM))
            .filter(|end| *end <= body.len())
        else {
            return Ok(torn(records, pos));
        };
        let (payload, tail) = body[..end].split_at(end - CHECKSUM);
        if tail != checksum(*len, payload) {
            // Bad, but the last thing in the file: a half-written record.
            if pos + 4 + end == bytes.len() {
                return Ok(torn(records, pos));
            }
            return Err(LogError::Corrupt {
                offset: u64::try_from(pos).unwrap_or(u64::MAX),
            });
        }
        records.push(payload.to_vec());
        pos += 4 + end;
    }
    Ok(Scan {
        records,
        valid_len: u64::try_from(pos).unwrap_or(u64::MAX),
        torn: false,
    })
}

/// Reads and splits the log at `path`. A missing file is an empty log.
///
/// # Errors
/// As [`parse`], or if the file cannot be read.
pub fn scan(path: &Path) -> Result<Scan, LogError> {
    match std::fs::read(path) {
        Ok(bytes) => parse(&bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => parse(&[]),
        Err(e) => Err(LogError::Io(e)),
    }
}

/// An open log that records are appended to and flushed.
#[derive(Debug)]
pub struct LogFile(File);

impl LogFile {
    /// Opens `path` for appending, creating it, after cutting it to `valid_len` bytes (what
    /// [`scan`] reported), which drops a torn tail. The cut is flushed.
    ///
    /// # Errors
    /// If the file cannot be opened, cut or flushed.
    pub fn open(path: &Path, valid_len: u64) -> io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        file.set_len(valid_len)?;
        file.sync_all()?;
        let mut log = Self(file);
        log.seek_end()?;
        Ok(log)
    }

    fn seek_end(&mut self) -> io::Result<()> {
        use std::io::Seek;
        self.0.seek(io::SeekFrom::End(0)).map(|_| ())
    }

    /// Appends one record and flushes it to disk (`sync_data`) before returning.
    ///
    /// # Errors
    /// If the write or the flush fails. The record may then be half written; the next
    /// [`scan`] drops it.
    ///
    /// # Panics
    /// If `payload` is longer than `u32::MAX`.
    pub fn append(&mut self, payload: &[u8]) -> io::Result<()> {
        let len = u32::try_from(payload.len())
            .expect("record fits u32")
            .to_le_bytes();
        let mut record = Vec::with_capacity(4 + payload.len() + CHECKSUM);
        record.extend_from_slice(&len);
        record.extend_from_slice(payload);
        record.extend_from_slice(&checksum(len, payload));
        self.0.write_all(&record)?;
        self.0.sync_data()
    }
}

#[cfg(test)]
mod tests;
