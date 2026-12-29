//! The files of a data directory:
//!
//! - `wal.log`: the perturbation log;
//! - `chain.log`: epoch records and hash records;
//! - `checkpoints/<tick>.ckpt`: checkpoints, named by tick;
//! - `rules/<hash>.toml`: the raw rules bytes of each epoch, named by their BLAKE3.
//!
//! Checkpoints and rules are written to a temporary file, flushed, renamed into place, and
//! the directory is flushed, so a crash leaves either the whole file or none of it.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use driftline_core::rules_hash;

/// Name of the perturbation log.
pub const WAL: &str = "wal.log";
/// Name of the chain log.
pub const CHAIN: &str = "chain.log";
const CHECKPOINTS: &str = "checkpoints";
const RULES: &str = "rules";

/// The files under one data directory.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

/// A hash as lowercase hex.
#[must_use]
pub fn hex(hash: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    hash.iter().fold(String::new(), |mut out, byte| {
        // Writing to a `String` cannot fail.
        let _ = write!(out, "{byte:02x}");
        out
    })
}

impl Store {
    /// The store in `dir`.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    /// The data directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Path of the perturbation log.
    #[must_use]
    pub fn wal_path(&self) -> PathBuf {
        self.dir.join(WAL)
    }

    /// Path of the chain log.
    #[must_use]
    pub fn chain_path(&self) -> PathBuf {
        self.dir.join(CHAIN)
    }

    fn checkpoint_path(&self, tick: u64) -> PathBuf {
        self.dir.join(CHECKPOINTS).join(format!("{tick:020}.ckpt"))
    }

    fn rules_path(&self, hash: &[u8; 32]) -> PathBuf {
        self.dir.join(RULES).join(format!("{}.toml", hex(hash)))
    }

    /// Writes `bytes` to `path` so that it is either all there or not there at all.
    fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
        let parent = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let mut name = path.file_name().unwrap_or_default().to_owned();
        name.push(".tmp");
        let temp = parent.join(name);
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        // The rename is only durable once the directory is flushed. Windows cannot open a
        // directory to flush it, so it relies on the rename alone.
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        Ok(())
    }

    /// Writes the checkpoint of `tick`.
    ///
    /// # Errors
    /// If any write, flush or rename fails.
    pub fn write_checkpoint(&self, tick: u64, bytes: &[u8]) -> io::Result<()> {
        Self::write_atomic(&self.checkpoint_path(tick), bytes)
    }

    /// Reads the checkpoint of `tick`.
    ///
    /// # Errors
    /// If it cannot be read.
    pub fn read_checkpoint(&self, tick: u64) -> io::Result<Vec<u8>> {
        fs::read(self.checkpoint_path(tick))
    }

    /// The ticks that have a checkpoint file, ascending. A leftover temporary file is not
    /// one.
    ///
    /// # Errors
    /// If the directory cannot be read. A missing directory has no checkpoints.
    pub fn checkpoint_ticks(&self) -> io::Result<Vec<u64>> {
        let entries = match fs::read_dir(self.dir.join(CHECKPOINTS)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut ticks = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            if let Some(tick) = name
                .to_str()
                .and_then(|n| n.strip_suffix(".ckpt"))
                .and_then(|n| n.parse().ok())
            {
                ticks.push(tick);
            }
        }
        ticks.sort_unstable();
        Ok(ticks)
    }

    /// Stores raw rules bytes under their hash and returns the hash.
    ///
    /// # Errors
    /// If any write, flush or rename fails.
    pub fn write_rules(&self, bytes: &[u8]) -> io::Result<[u8; 32]> {
        let hash = rules_hash(bytes);
        Self::write_atomic(&self.rules_path(&hash), bytes)?;
        Ok(hash)
    }

    /// The rules stored under `hash`, or `None` if there are none.
    ///
    /// # Errors
    /// If the file exists but cannot be read.
    pub fn read_rules(&self, hash: &[u8; 32]) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.rules_path(hash)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
}
