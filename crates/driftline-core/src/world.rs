//! `World`: tiles, the genotype table and the entity counter, built from a seed, stepped
//! whole ticks at a time and hashed (design doc sections 4.1 and 4.5).
//!
//! # State hash
//!
//! [`World::hash`] is BLAKE3 over these bytes. Integers are little-endian and fixed-width,
//! lengths are `u32`, and there is no padding:
//!
//! 1. the seed (`u64`) and the last completed tick (`u64`);
//! 2. the tile count (`u32`), then [`Tile::encode`] of each tile in `TileId` order;
//! 3. the genotype count (`u32`), then each genotype in id order as its genome hash
//!    (32 bytes) and its live count (`u32`);
//! 4. the next entity id (`u64`).
//!
//! Stored hashes are compared across versions and platforms, so this layout is frozen: a
//! change to it, or to anything it covers, changes every hash.

use std::fmt;

use crate::Fx;
use crate::gene::{Condition, Gene, HomologyId};
use crate::genome::Genome;
use crate::genotypes::GenotypeTable;
use crate::micro::{Element, Pool, SIDE};
use crate::organisms::Organism;
use crate::rng::{DefaultGen, Draws, Key};
use crate::rules::Rules;
use crate::tick::{TickContext, Tile, serial_commit, tick};

/// Founder genotypes of a seeded world. Founder `i` of a tile carries genotype `i % 4`.
const FOUNDER_GENOTYPES: u32 = 4;
/// Connection genes in each founder genome.
const FOUNDER_GENES: u32 = 24;
/// Bits of a founder patch cell's raw amount: each inorganic pool starts below 4 units.
const PATCH_FILL_BITS: u32 = 18;
/// Salt of the tile draws that fill the patch.
const PATCH_SALT: u32 = 0;
/// Salt of the tile draws that place the founders.
const FOUNDER_SALT: u32 = 1;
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
    seed: u64,
    rules: Rules,
    /// The last completed tick; 0 for a new world.
    tick: u64,
    tiles: Vec<Tile>,
    genotypes: GenotypeTable,
    next_entity_id: u64,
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
            seed,
            rules: rules.clone(),
            tick: 0,
            tiles,
            genotypes,
            next_entity_id,
        })
    }

    /// Runs `ticks` whole ticks: [`tick`] on every tile, then [`serial_commit`].
    ///
    /// # Panics
    /// As [`tick`] and [`serial_commit`] do.
    pub fn step(&mut self, ticks: u64) {
        // shortcut: tiles are stepped one after another on the calling thread, step them
        // in parallel when a world has more than one tile to run.
        for _ in 0..ticks {
            self.tick += 1;
            let ctx = TickContext {
                genotypes: &self.genotypes,
                rules: &self.rules,
                world_seed: self.seed,
                tick: self.tick,
            };
            for tile in &mut self.tiles {
                tick(tile, &ctx);
            }
            serial_commit(
                &mut self.tiles,
                &mut self.genotypes,
                &mut self.next_entity_id,
            );
        }
    }

    /// The state hash: BLAKE3 over the canonical bytes described in the [module docs](self).
    ///
    /// # Panics
    /// If the world somehow holds more than `u32::MAX` tiles.
    #[must_use]
    pub fn hash(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.seed.to_le_bytes());
        hasher.update(&self.tick.to_le_bytes());
        let tiles = u32::try_from(self.tiles.len()).expect("tile ids are u16");
        hasher.update(&tiles.to_le_bytes());
        // One tile's bytes at a time, so a large world is never encoded whole in memory.
        let mut bytes = Vec::new();
        for tile in &self.tiles {
            bytes.clear();
            tile.encode(&mut bytes);
            hasher.update(&bytes);
        }
        hasher.update(&self.genotypes.len().to_le_bytes());
        for (_, genotype) in self.genotypes.iter() {
            hasher.update(&genotype.hash);
            hasher.update(&genotype.live_count.to_le_bytes());
        }
        hasher.update(&self.next_entity_id.to_le_bytes());
        hasher.finalize().into()
    }
}

#[cfg(test)]
mod tests;
