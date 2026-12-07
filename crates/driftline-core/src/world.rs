//! `WorldState`: the root of the canonical encoding, with the world-state hash and
//! checkpoints (design doc section 4.5).
//!
//! One byte encoding serves both. [`WorldState::state_hash`] is BLAKE3 over the bytes of
//! [`WorldState::encode`], and a checkpoint is those bytes compressed with zstd, so a
//! restored world has the hash of the world that was saved.
//!
//! Layout, all little-endian with no padding:
//!
//! - the magic `DRFT` and the `u32` [`SCHEMA_VERSION`];
//! - `tick`, `seed` and `next_entity_id`, each a `u64`;
//! - the genotype table ([`GenotypeTable::encode`]);
//! - a `u32` tile count, then every tile in order ([`Tile::encode`]).
//!
//! Only state is written. Buffers and caches (the spatial grid, the actions, compiled
//! controllers, genome hashes, the hash index of the genotype table, storage capacity and
//! the commit count of `Organisms`) are left out and rebuilt, so the bytes and the hash
//! do not depend on them.

use crate::canon::{CanonError, Reader, Writer};
use crate::genotypes::GenotypeTable;
use crate::index::idx;
use crate::tick::Tile;

/// First four bytes of an encoded world: `DRFT`.
const MAGIC: u32 = u32::from_le_bytes(*b"DRFT");
/// Version of the layout in the module docs. A change to the layout needs a new number.
pub const SCHEMA_VERSION: u32 = 1;

/// The world state that exists so far: the tiles, the genotype table and the counters
/// the serial commit and the PRNG keys need. The design doc's `PlanetState` will hold more.
#[derive(Debug)]
pub struct WorldState {
    /// The last tick that was run; 0 for a new world.
    pub tick: u64,
    /// The world's seed.
    pub seed: u64,
    /// The next `EntityId` the serial commit hands out; above every id in use.
    pub next_entity_id: u64,
    /// The world's genotype table.
    pub genotypes: GenotypeTable,
    /// The tiles, in `TileId` order.
    pub tiles: Vec<Tile>,
}

impl WorldState {
    /// Appends the canonical encoding (see the module docs).
    ///
    /// # Panics
    /// If a tile has pending births, or there are more than `u32::MAX` tiles.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut w = Writer::new(out);
        w.u32(MAGIC);
        w.u32(SCHEMA_VERSION);
        w.u64(self.tick);
        w.u64(self.seed);
        w.u64(self.next_entity_id);
        self.genotypes.encode(out);
        Writer::new(out).u32(u32::try_from(self.tiles.len()).expect("tile count fits u32"));
        for tile in &self.tiles {
            tile.encode(out);
        }
    }

    /// Reads the canonical encoding. Never panics on bad input.
    ///
    /// The encoding does not carry storage sizes, so the caller gives them: each tile is
    /// built with room for `capacity` organisms, as [`Tile::with_capacity`] does, and at
    /// most `max_tiles` tiles are accepted. Together they bound what a forged input can
    /// make this allocate. To continue a run exactly, pass the capacity the saved world
    /// had: the division step never fills a tile past it.
    ///
    /// Beyond the layout, this checks what the tick relies on: organism ids ascend within
    /// a tile and are unique in the world, `next_entity_id` is above them all, every
    /// organism's genotype is in the table, each live count is the number of organisms
    /// with that genotype, positions are on the patch and no radiation flux is negative.
    ///
    /// # Errors
    /// If the input is malformed or breaks one of those rules.
    ///
    /// # Panics
    /// If `capacity * 64` does not fit in `u32`.
    pub fn decode(bytes: &[u8], max_tiles: u32, capacity: u32) -> Result<Self, CanonError> {
        let mut r = Reader::new(bytes);
        if r.u32()? != MAGIC {
            return Err(CanonError::Magic);
        }
        let version = r.u32()?;
        if version != SCHEMA_VERSION {
            return Err(CanonError::Version(version));
        }
        let (tick, seed, next_entity_id) = (r.u64()?, r.u64()?, r.u64()?);
        let genotypes = GenotypeTable::decode(&mut r)?;
        let tile_count = r.u32()?;
        if tile_count > max_tiles {
            return Err(CanonError::Capacity);
        }
        let tiles = (0..tile_count)
            .map(|_| Tile::decode(&mut r, capacity))
            .collect::<Result<Vec<_>, _>>()?;
        r.finish()?;

        // `u64` counts: the organisms of every tile together can outnumber `u32`.
        let mut carriers = vec![0_u64; idx(genotypes.len())];
        let mut ids = Vec::new();
        for tile in &tiles {
            for index in 0..tile.organisms.len() {
                let genotype = tile.organisms.get(index).genotype;
                *carriers
                    .get_mut(idx(genotype))
                    .ok_or(CanonError::UnknownGenotype)? += 1;
            }
            ids.extend_from_slice(tile.organisms.ids());
        }
        if genotypes
            .iter()
            .zip(&carriers)
            .any(|((_, genotype), count)| u64::from(genotype.live_count) != *count)
        {
            return Err(CanonError::LiveCount);
        }
        ids.sort_unstable();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err(CanonError::OrganismIds);
        }
        if ids.last().is_some_and(|last| *last >= next_entity_id) {
            return Err(CanonError::NextEntityId);
        }
        Ok(Self {
            tick,
            seed,
            next_entity_id,
            genotypes,
            tiles,
        })
    }

    /// The world-state hash: BLAKE3 over the canonical encoding. It depends only on the
    /// state, so it is the same on every platform.
    ///
    /// # Panics
    /// As [`WorldState::encode`] does.
    // shortcut: encodes the whole world into one buffer to hash it, feed a blake3::Hasher
    // tile by tile when the per-tile hash chain arrives or worlds get too large to copy.
    #[must_use]
    pub fn state_hash(&self) -> [u8; 32] {
        let mut bytes = Vec::new();
        self.encode(&mut bytes);
        blake3::hash(&bytes).into()
    }

    /// A checkpoint: the canonical encoding compressed with zstd, with zstd's content
    /// checksum so that a damaged checkpoint is rejected. The compressed bytes may differ
    /// between zstd versions; the state hash does not, because it is taken over the
    /// encoding before compression.
    ///
    /// # Panics
    /// As [`WorldState::encode`] does, or if zstd cannot allocate its context.
    #[must_use]
    pub fn checkpoint(&self) -> Vec<u8> {
        use std::io::Write;

        let mut bytes = Vec::new();
        self.encode(&mut bytes);
        let compress = || {
            let mut encoder = zstd::Encoder::new(Vec::new(), zstd::DEFAULT_COMPRESSION_LEVEL)?;
            encoder.include_checksum(true)?;
            encoder.write_all(&bytes)?;
            encoder.finish()
        };
        compress().expect("compressing from memory into memory cannot fail")
    }

    /// Restores a [`WorldState::checkpoint`]. Never panics on bad input.
    ///
    /// Decompression stops once the output passes `max_bytes`, so a small checkpoint
    /// cannot expand without limit. `max_tiles` and `capacity` are as in
    /// [`WorldState::decode`].
    ///
    /// # Errors
    /// [`CanonError::Compression`] if the bytes are not a zstd stream,
    /// [`CanonError::TooLarge`] if they decompress past `max_bytes`, and otherwise as
    /// [`WorldState::decode`].
    ///
    /// # Panics
    /// If `capacity * 64` does not fit in `u32`.
    pub fn restore(
        checkpoint: &[u8],
        max_bytes: u64,
        max_tiles: u32,
        capacity: u32,
    ) -> Result<Self, CanonError> {
        use std::io::Read;

        let decoder = zstd::Decoder::new(checkpoint).map_err(|_| CanonError::Compression)?;
        let mut bytes = Vec::new();
        // One byte past the limit is enough to tell that the limit was passed.
        decoder
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| CanonError::Compression)?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
            return Err(CanonError::TooLarge);
        }
        Self::decode(&bytes, max_tiles, capacity)
    }
}
