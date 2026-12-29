//! The per-tile hash and the chained root of every Macro Tick (design doc section 4.5).
//!
//! `tile_hash(i)` is BLAKE3 of the tile's canonical encoding. `global_hash` is BLAKE3 of
//! the rest of the state: the counters and the genotype table, which hold the species. The
//! root of a Macro Tick is `BLAKE3(prev_root || tick || global_hash || tile_hashes...)`,
//! and the first root of an epoch chains from the epoch's `initial_state_hash`. A
//! [`HashRecord`] holds those and the events digest of the Macro Tick.
//! [`WorldState::state_hash`] is not changed by any of this.

use crate::canon::{CanonError, Reader, Writer};
use crate::index::idx;
use crate::observe::EventDigest;
use crate::world::WorldState;

/// The default Macro Tick length in ticks (design doc section 3). Callers pass the length
/// they run with; the epoch record stores it so a replay cannot disagree.
pub const MACRO_TICK: u64 = 10_000;

/// BLAKE3 of raw rules bytes: the epoch's `rules_toml_hash`.
#[must_use]
pub fn rules_hash(bytes: &[u8]) -> [u8; 32] {
    blake3::hash(bytes).into()
}

/// The root of a Macro Tick: `BLAKE3(prev_root || tick || global_hash || tile_hashes...)`,
/// with `tick` as a little-endian `u64`.
#[must_use]
pub fn chain_root(
    prev: &[u8; 32],
    tick: u64,
    global_hash: &[u8; 32],
    tile_hashes: &[[u8; 32]],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(prev);
    hasher.update(&tick.to_le_bytes());
    hasher.update(global_hash);
    for hash in tile_hashes {
        hasher.update(hash);
    }
    hasher.finalize().into()
}

impl WorldState {
    /// The hash of tile `index`: BLAKE3 of [`crate::Tile::encode`]. `None` if there is no
    /// such tile.
    ///
    /// # Panics
    /// If the tile has pending births.
    #[must_use]
    pub fn tile_hash(&self, index: u32) -> Option<[u8; 32]> {
        let tile = self.tiles.get(idx(index))?;
        let mut bytes = Vec::new();
        tile.encode(&mut bytes);
        Some(blake3::hash(&bytes).into())
    }

    /// BLAKE3 of everything except the tiles: the counters and the genotype table.
    #[must_use]
    pub fn global_hash(&self) -> [u8; 32] {
        let mut bytes = Vec::new();
        self.encode_global(&mut bytes);
        blake3::hash(&bytes).into()
    }

    /// The hash of every tile, in `TileId` order.
    ///
    /// # Panics
    /// As [`WorldState::tile_hash`] does.
    #[must_use]
    pub fn tile_hashes(&self) -> Vec<[u8; 32]> {
        let mut bytes = Vec::new();
        self.tiles
            .iter()
            .map(|tile| {
                bytes.clear();
                tile.encode(&mut bytes);
                blake3::hash(&bytes).into()
            })
            .collect()
    }
}

/// What the chain log holds for one Macro Tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashRecord {
    /// The Macro Tick boundary.
    pub tick: u64,
    /// [`WorldState::global_hash`].
    pub global_hash: [u8; 32],
    /// Every tile's hash, in `TileId` order.
    pub tile_hashes: Vec<[u8; 32]>,
    /// [`chain_root`] of the previous root, `tick`, `global_hash` and `tile_hashes`.
    pub root: [u8; 32],
    /// The digest of the events of this Macro Tick.
    pub events_digest: [u8; 32],
}

impl HashRecord {
    /// The record for `state` at a Macro Tick boundary, chained from `prev_root`. Takes
    /// the events digest of `events`, which starts again empty.
    ///
    /// # Panics
    /// If a tile has pending births.
    #[must_use]
    pub fn new(state: &WorldState, prev_root: &[u8; 32], events: &mut EventDigest) -> Self {
        let tile_hashes = state.tile_hashes();
        let global_hash = state.global_hash();
        Self {
            tick: state.tick,
            root: chain_root(prev_root, state.tick, &global_hash, &tile_hashes),
            global_hash,
            tile_hashes,
            events_digest: events.take(),
        }
    }

    /// Appends the canonical encoding.
    ///
    /// # Panics
    /// If there are more than `u32::MAX` tiles.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut w = Writer::new(out);
        w.u64(self.tick);
        out.extend_from_slice(&self.global_hash);
        let mut w = Writer::new(out);
        w.u32(u32::try_from(self.tile_hashes.len()).expect("tile count fits u32"));
        for hash in &self.tile_hashes {
            out.extend_from_slice(hash);
        }
        out.extend_from_slice(&self.root);
        out.extend_from_slice(&self.events_digest);
    }

    /// Reads the canonical encoding. Never panics on bad input.
    ///
    /// # Errors
    /// If the input is cut short or has a forged tile count.
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, CanonError> {
        let tick = r.u64()?;
        let global_hash = hash32(r)?;
        let count = r.count(32)?;
        let tile_hashes = (0..count)
            .map(|_| hash32(r))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            tick,
            global_hash,
            tile_hashes,
            root: hash32(r)?,
            events_digest: hash32(r)?,
        })
    }
}

/// Reads 32 bytes.
pub(crate) fn hash32(r: &mut Reader<'_>) -> Result<[u8; 32], CanonError> {
    r.take(32)?.try_into().map_err(|_| CanonError::Truncated)
}
