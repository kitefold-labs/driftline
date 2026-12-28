//! `WorldState`: the root of the canonical encoding, with the world-state hash and
//! checkpoints (design doc section 4.5). `World`: a `WorldState` and its rules, built from
//! a seed and stepped whole ticks at a time (section 4.1).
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

use std::fmt;

use crate::Fx;
use crate::canon::{CanonError, Reader, Writer};
use crate::gene::{Condition, Gene, HomologyId};
use crate::genome::Genome;
use crate::genotypes::GenotypeTable;
use crate::index::idx;
use crate::lifecycle::BirthRecord;
use crate::micro::{Element, Pool, SIDE};
use crate::observe::{AppliedPerturbation, Observer};
use crate::organisms::Organism;
use crate::perturbation::{Perturbation, PerturbationError};
use crate::rng::{DefaultGen, Draws, Key};
use crate::rules::Rules;
use crate::tick::{TickContext, Tile, serial_commit_with, tick};

/// First four bytes of an encoded world: `DRFT`.
const MAGIC: u32 = u32::from_le_bytes(*b"DRFT");
/// Version of the layout in the module docs. A change to the layout needs a new number.
pub const SCHEMA_VERSION: u32 = 2;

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
        self.encode_global(out);
        Writer::new(out).u32(u32::try_from(self.tiles.len()).expect("tile count fits u32"));
        for tile in &self.tiles {
            tile.encode(out);
        }
    }

    /// Appends the part of the encoding that is not in any tile: the magic, the schema
    /// version, the counters and the genotype table. The hash chain covers it apart from
    /// the tiles, because a species threshold changes only this part.
    pub(crate) fn encode_global(&self, out: &mut Vec<u8>) {
        let mut w = Writer::new(out);
        w.u32(MAGIC);
        w.u32(SCHEMA_VERSION);
        w.u64(self.tick);
        w.u64(self.seed);
        w.u64(self.next_entity_id);
        self.genotypes.encode(out);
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
    // tile by tile when worlds get too large to copy. `tile_hash` exists per tile, but this
    // hash still encodes the whole state and is not their chained root.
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

/// Founder genotypes of a seeded world. Founder `i` of a tile carries genotype `i % 4`.
const FOUNDER_GENOTYPES: u32 = 4;
/// Connection genes in each founder genome.
const FOUNDER_GENES: u32 = 24;
/// Bits of a founder patch cell's raw amount: each inorganic pool starts below 4 units.
const PATCH_FILL_BITS: u32 = 18;
/// Salt of the tile draws that fill the patch.
pub(crate) const PATCH_SALT: u32 = 0;
/// Salt of the tile draws that place the founders.
pub(crate) const FOUNDER_SALT: u32 = 1;
/// Most organisms one [`Tile`] can be built for: its controller state indexes 64 node
/// values per organism with a `u32`.
const MAX_TILE_CAPACITY: u32 = u32::MAX / 64;

/// Why [`World::new`] refused to build a world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldError {
    /// More founders per tile than the rules allow organisms on a tile.
    TooManyOrganisms {
        /// Founders asked for, per tile.
        organisms: u32,
        /// `limits.max_organisms_per_tile`.
        max: i64,
    },
    /// The rules allow more organisms on a tile than a tile can store.
    TileTooLarge {
        /// `limits.max_organisms_per_tile`.
        max_organisms_per_tile: i64,
        /// The most a tile can store.
        max: u32,
    },
}

impl fmt::Display for WorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyOrganisms { organisms, max } => write!(
                f,
                "{organisms} organisms per tile is above limits.max_organisms_per_tile = {max}"
            ),
            Self::TileTooLarge {
                max_organisms_per_tile,
                max,
            } => write!(
                f,
                "limits.max_organisms_per_tile = {max_organisms_per_tile} is more than a tile \
                 can store: at most {max}"
            ),
        }
    }
}

impl std::error::Error for WorldError {}

/// A whole world: its tiles in `TileId` order and the state they share.
#[derive(Debug)]
pub struct World {
    rules: Rules,
    state: WorldState,
}

/// A draw below `whole + 1` units as an `Fx`: an amount from 0 to a validated rules maximum.
fn amount_up_to(draws: &mut Draws, whole: i64) -> Fx {
    let max = i32::try_from(whole)
        .ok()
        .and_then(Fx::checked_from_int)
        .and_then(|max| u32::try_from(max.to_raw()).ok())
        .expect("limits fit Fx in validated rules");
    fx(draws.below(max + 1))
}

/// A drawn raw value that is known to be below 2^31.
fn fx(raw: u32) -> Fx {
    Fx::from_raw(i32::try_from(raw).expect("drawn below 2^31"))
}

/// Founder genome `index`: random connections between the 64 controller nodes, drawn from
/// the world stream with salt `index`. Homology ids are `index * 24 + gene`, so no two
/// founder genes share one and building the genome cannot fail.
fn founder_genome(seed: u64, index: u32) -> Genome {
    let mut draws = Draws::new::<DefaultGen>(&Key::world(seed, 0, index));
    let node = |draws: &mut Draws| u8::try_from(draws.below(64)).expect("below 64");
    let genes = (0..FOUNDER_GENES)
        .map(|gene| {
            let (from, to) = (node(&mut draws), node(&mut draws));
            let [a, b, ..] = draws.next_u32().to_le_bytes();
            let id = HomologyId(u64::from(index * FOUNDER_GENES + gene));
            Gene::connection(id, Condition::Always, from, to, i16::from_le_bytes([a, b]))
        })
        .collect();
    Genome::new(genes).expect("founder homology ids are distinct")
}

impl World {
    /// A world of `tiles` tiles with `organisms` founders each, at tick 0. It is a pure
    /// function of the arguments, in integer arithmetic only:
    ///
    /// - **Patch:** every inorganic cell of tile `t` gets an amount below 4 units from the
    ///   stream of `Key::tile(seed, 0, t, 0)`, in field then row-major order. Detritus is 0.
    /// - **Founders:** position, heading, energy (0 to `limits.max_energy`) and C, N and P
    ///   (each 0 to `limits.max_store`) come from `Key::tile(seed, 0, t, 1)`, in that order
    ///   per founder. Ids count up from 0 through the tiles in order.
    /// - **Genomes:** four founder genomes of 24 random connection genes each, from
    ///   `Key::world(seed, 0, genotype)`.
    ///
    /// Each tile has room for `limits.max_organisms_per_tile` organisms and a radiation
    /// flux of 1.
    ///
    /// # Errors
    /// If `organisms` is above `limits.max_organisms_per_tile`, or that limit is more than
    /// a tile can store.
    ///
    /// # Panics
    /// If `rules` was not validated.
    pub fn new(seed: u64, rules: &Rules, tiles: u16, organisms: u32) -> Result<Self, WorldError> {
        let max = rules.limits.max_organisms_per_tile;
        if i64::from(organisms) > max {
            return Err(WorldError::TooManyOrganisms { organisms, max });
        }
        let capacity = u32::try_from(max)
            .ok()
            .filter(|capacity| *capacity <= MAX_TILE_CAPACITY)
            .ok_or(WorldError::TileTooLarge {
                max_organisms_per_tile: max,
                max: MAX_TILE_CAPACITY,
            })?;

        let founders: Vec<Genome> = (0..FOUNDER_GENOTYPES)
            .map(|index| founder_genome(seed, index))
            .collect();
        let mut genotypes = GenotypeTable::new();
        genotypes.set_tau(rules.speciation.tau());
        let mut next_entity_id = 0;
        let tiles = (0..tiles)
            .map(|tile_id| {
                let mut tile = Tile::with_capacity(capacity);
                let mut draws = Draws::new::<DefaultGen>(&Key::tile(seed, 0, tile_id, PATCH_SALT));
                for element in Element::ALL {
                    for y in 0..SIDE {
                        for x in 0..SIDE {
                            let amount = fx(draws.next_u32() >> (32 - PATCH_FILL_BITS));
                            tile.patch
                                .set(Pool::Inorganic, element, x, y, amount)
                                .expect("the cell is on the patch");
                        }
                    }
                }
                let mut draws =
                    Draws::new::<DefaultGen>(&Key::tile(seed, 0, tile_id, FOUNDER_SALT));
                let rows: Vec<Organism> = (0..organisms)
                    .zip(founders.iter().cycle())
                    .map(|(_, genome)| {
                        let id = next_entity_id;
                        next_entity_id += 1;
                        Organism {
                            id,
                            genotype: genotypes.intern(genome.clone()).0,
                            birth_tick: 0,
                            x: fx(draws.below(SIDE << 16)),
                            y: fx(draws.below(SIDE << 16)),
                            heading: u16::try_from(draws.below(1 << 16)).expect("below 2^16"),
                            energy: amount_up_to(&mut draws, rules.limits.max_energy),
                            c: amount_up_to(&mut draws, rules.limits.max_store),
                            n: amount_up_to(&mut draws, rules.limits.max_store),
                            p: amount_up_to(&mut draws, rules.limits.max_store),
                        }
                    })
                    .collect();
                tile.organisms.commit(&[], &rows);
                tile
            })
            .collect();

        Ok(Self {
            rules: rules.clone(),
            state: WorldState {
                tick: 0,
                seed,
                next_entity_id,
                genotypes,
                tiles,
            },
        })
    }

    /// Runs `ticks` whole ticks: [`tick`] on every tile, then [`crate::serial_commit`].
    ///
    /// # Panics
    /// As [`tick`] and [`crate::serial_commit`] do.
    pub fn step(&mut self, ticks: u64) {
        self.step_observed(ticks, &mut |_, _| {});
    }

    /// [`World::step`] that reports every birth to `observe` with the tick it happened
    /// in, in commit order. The record borrows the genotype table for the call only.
    ///
    /// # Panics
    /// As [`World::step`] does.
    pub fn step_observed(&mut self, ticks: u64, observe: &mut impl FnMut(u64, &BirthRecord<'_>)) {
        struct Births<'a, F>(&'a mut F);
        impl<F: FnMut(u64, &BirthRecord<'_>)> Observer for Births<'_, F> {
            fn birth(&mut self, tick: u64, record: &BirthRecord<'_>) {
                (self.0)(tick, record);
            }
        }
        self.step_with(ticks, &[], &mut Births(observe))
            .expect("no perturbations were given");
    }

    /// [`World::step_observed`] with perturbations. `due` is sorted by
    /// `(apply_tick, tile, seq)`; each is applied in phase 1 of its `apply_tick`, before
    /// that tick's sensing, and reported to `observer`, as are the births. Entries with an
    /// `apply_tick` after the last tick run are left for a later call. With an empty `due`
    /// this is [`World::step_observed`].
    ///
    /// # Errors
    /// [`PerturbationError`] if an entry is out of order or already past, names a tile or
    /// cell that does not exist, or would overflow its pool. The world is then partway
    /// through a tick and must be discarded: rebuild it from a checkpoint.
    ///
    /// # Panics
    /// As [`World::step`] does.
    pub fn step_with(
        &mut self,
        ticks: u64,
        due: &[Perturbation],
        observer: &mut impl Observer,
    ) -> Result<(), PerturbationError> {
        // shortcut: tiles are stepped one after another on the calling thread, step them
        // in parallel when a world has more than one tile to run.
        let state = &mut self.state;
        let mut due = due;
        let mut last = None;
        for _ in 0..ticks {
            state.tick += 1;
            while let Some((p, rest)) = due.split_first() {
                if p.apply_tick > state.tick {
                    break;
                }
                if p.apply_tick < state.tick || last.is_some_and(|key| key >= p.key()) {
                    return Err(PerturbationError::Unordered { seq: p.seq });
                }
                last = Some(p.key());
                let tile = state
                    .tiles
                    .get_mut(idx(u32::from(p.tile)))
                    .ok_or(PerturbationError::TileOutOfRange { tile: p.tile })?;
                p.apply(tile)?;
                let applied = AppliedPerturbation {
                    tick: state.tick,
                    kind: p.kind,
                    tile: p.tile,
                };
                observer.perturbation(applied, p);
                due = rest;
            }
            let ctx = TickContext {
                genotypes: &state.genotypes,
                rules: &self.rules,
                world_seed: state.seed,
                tick: state.tick,
            };
            for tile in &mut state.tiles {
                tick(tile, &ctx);
            }
            let tick = state.tick;
            serial_commit_with(
                &mut state.tiles,
                &mut state.genotypes,
                &mut state.next_entity_id,
                &mut |record| observer.birth(tick, record),
            );
        }
        Ok(())
    }

    /// A world that continues `state` under `rules`, for a state decoded from a
    /// checkpoint. The species threshold is rules, not state, so it is set from `rules`
    /// here, before any tick runs; without it a restored world could found different
    /// species than the one that was saved.
    #[must_use]
    pub fn from_state(mut state: WorldState, rules: &Rules) -> Self {
        state.genotypes.set_tau(rules.speciation.tau());
        Self {
            rules: rules.clone(),
            state,
        }
    }

    /// Replaces the rules, for the start of a new epoch at a Macro Tick boundary. Sets the
    /// species threshold from them. It applies only to genotypes interned from now on;
    /// existing species and representatives are not reassigned, which would rewrite
    /// hashed state.
    pub fn set_rules(&mut self, rules: &Rules) {
        self.state.genotypes.set_tau(rules.speciation.tau());
        self.rules = rules.clone();
    }

    /// The rules and the mutable state, for the shadow control, which edits a world that
    /// it built itself.
    pub(crate) fn parts_mut(&mut self) -> (&Rules, &mut WorldState) {
        (&self.rules, &mut self.state)
    }

    /// The world's state: what is hashed and checkpointed.
    #[must_use]
    pub fn state(&self) -> &WorldState {
        &self.state
    }

    /// The state hash: [`WorldState::state_hash`] of the world's state.
    ///
    /// # Panics
    /// As [`WorldState::state_hash`] does.
    #[must_use]
    pub fn hash(&self) -> [u8; 32] {
        self.state.state_hash()
    }
}

#[cfg(test)]
mod tests;
