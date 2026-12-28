//! The epoch record (design doc section 4.5): the stamp of a stretch of ticks that one set
//! of rules and one engine build produce exactly. Replay is promised only within one epoch.

use crate::canon::{CanonError, Reader, Writer};
use crate::chain::{hash32, rules_hash};
use crate::world::{SCHEMA_VERSION, WorldState};

/// The stamp of an epoch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Epoch {
    /// Counts up from 0.
    pub epoch_id: u64,
    /// The Macro Tick boundary the epoch starts at; 0 for the first.
    pub start_tick: u64,
    /// The engine build, as the caller names it (a git commit).
    pub engine_git_sha: String,
    /// The schema version of the encoded state.
    pub schema_version: u32,
    /// BLAKE3 of the raw bytes of the epoch's rules.
    pub rules_toml_hash: [u8; 32],
    /// The state hash at `start_tick`; the first root of the epoch chains from it.
    pub initial_state_hash: [u8; 32],
    /// Macro Tick length in ticks, which a replay must use as well.
    pub macro_tick: u64,
}

impl Epoch {
    /// The stamp of the epoch that starts with `state`, under the rules `rules_bytes`.
    ///
    /// # Panics
    /// If `state` has tiles with pending births.
    #[must_use]
    pub fn new(
        epoch_id: u64,
        engine_git_sha: &str,
        rules_bytes: &[u8],
        state: &WorldState,
        macro_tick: u64,
    ) -> Self {
        Self {
            epoch_id,
            start_tick: state.tick,
            engine_git_sha: engine_git_sha.to_owned(),
            schema_version: SCHEMA_VERSION,
            rules_toml_hash: rules_hash(rules_bytes),
            initial_state_hash: state.state_hash(),
            macro_tick,
        }
    }

    /// Appends the canonical encoding.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut w = Writer::new(out);
        w.u64(self.epoch_id);
        w.u64(self.start_tick);
        w.bytes(self.engine_git_sha.as_bytes());
        w.u32(self.schema_version);
        w.u64(self.macro_tick);
        out.extend_from_slice(&self.rules_toml_hash);
        out.extend_from_slice(&self.initial_state_hash);
    }

    /// Reads the canonical encoding. Never panics on bad input.
    ///
    /// # Errors
    /// If the input is cut short or the commit is not UTF-8.
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, CanonError> {
        let (epoch_id, start_tick) = (r.u64()?, r.u64()?);
        let engine_git_sha =
            String::from_utf8(r.bytes()?.to_vec()).map_err(|_| CanonError::Text)?;
        let schema_version = r.u32()?;
        let macro_tick = r.u64()?;
        Ok(Self {
            epoch_id,
            start_tick,
            engine_git_sha,
            schema_version,
            rules_toml_hash: hash32(r)?,
            initial_state_hash: hash32(r)?,
            macro_tick,
        })
    }
}
