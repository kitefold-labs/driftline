//! `World`: tiles built from a seed, the whole-world step and the state hash (design doc
//! sections 4.1 and 4.5).
//!
//! # State hash format
//!
//! [`World::state_hash`] is BLAKE3 over the bytes below. Every integer is little-endian
//! and fixed-width, and there is no padding:
//!
//! 1. the tick, as a `u64`;
//! 2. the tile count, as a `u32`, then every tile in `TileId` order as [`Tile::encode`]
//!    writes it;
//! 3. the genotype count, as a `u32`, then for every genotype in id order its 32-byte
//!    genome hash and its live count, as a `u32`;
//! 4. the next entity id, as a `u64`.
//!
//! Stored hashes are compared with this output, so any change to the format, or to what
//! [`World::new`] draws, changes every hash and needs the committed ones updated.

use std::fmt;

use crate::controller::MAX_NODES;
use crate::gene::{Condition, Gene, GeneKind, HomologyId};
use crate::genome::Genome;
use crate::genotypes::GenotypeTable;
use crate::micro::{Element, Pool, SIDE};
use crate::organisms::Organism;
use crate::rng::{DefaultGen, Draws, Key};
use crate::rules::Rules;
use crate::tick::{TickContext, Tile, serial_commit, tick};
use crate::{Fx, index::idx};

/// Most organisms a [`Tile`] can be built for: its controller state indexes
/// `capacity * MAX_NODES` nodes with a `u32`.
const MAX_TILE_CAPACITY: u32 = u32::MAX / MAX_NODES as u32;

/// Founder genomes: one without genes, then two with [`NEURAL_GENES`] genes each.
const FOUNDER_GENOMES: u32 = 3;
/// Genes in a founder genome that has any.
const NEURAL_GENES: u64 = 24;
/// Largest raw amount [`World::new`] puts in an inorganic cell, exclusive: 4 units.
const PATCH_FILL: u32 = 4 << 16;
/// Salt of a tile's patch draws at tick 0.
const PATCH_SALT: u32 = 0;
/// Salt of a tile's founder draws at tick 0.
const FOUNDER_SALT: u32 = 1;

/// Why [`World::new`] could not build a world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldError {
    /// More founders per tile were asked for than the rules allow on a tile.
    TooManyFounders {
        /// Founders asked for, per tile.
        organisms: u32,
        /// `limits.max_organisms_per_tile`.
        max: i64,
    },
    /// The rules allow more organisms on a tile than a tile can store.
    TileTooLarge {
        /// `limits.max_organisms_per_tile`.
        max: i64,
        /// The most a tile can store.
        limit: u32,
    },
}

impl fmt::Display for WorldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyFounders { organisms, max } => write!(
                f,
                "{organisms} founders per tile do not fit limits.max_organisms_per_tile = {max}"
            ),
            Self::TileTooLarge { max, limit } => write!(
                f,
                "limits.max_organisms_per_tile = {max} is more than a tile can store: \
                 at most {limit}"
            ),
        }
    }
}

impl std::error::Error for WorldError {}

/// A world of Micro tiles in `TileId` order, with the genotype table and the entity
/// counter they share.
#[derive(Debug)]
pub struct World {
    seed: u64,
    rules: Rules,
    /// Ticks run so far.
    tick: u64,
    tiles: Vec<Tile>,
    genotypes: GenotypeTable,
    next_entity_id: u64,
}

impl World {
    /// A world at tick 0 that is a pure function of its arguments: `tiles` tiles, each
    /// with room for `limits.max_organisms_per_tile` organisms and holding `organisms`
    /// founders.
    ///
    /// - **Genomes:** three founder genomes, drawn with [`Key::world`]: one with no genes,
    ///   one with 24 random connection genes, and one with 1 radiation-repair gene and 23
    ///   random connection genes. Founder `i` of a tile carries genome `i % 3`.
    /// - **Patch:** every inorganic cell of each element holds a uniform amount below 4
    ///   units, drawn with [`Key::tile`]. Detritus starts empty.
    /// - **Founders:** ids count up tile by tile. Position and heading are uniform over
    ///   the patch and the full turn; energy is uniform up to `limits.max_energy` and
    ///   each store up to `limits.max_store`, inclusive. These too use [`Key::tile`].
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
            return Err(WorldError::TooManyFounders { organisms, max });
        }
        let capacity = u32::try_from(max)
            .ok()
            .filter(|capacity| *capacity <= MAX_TILE_CAPACITY)
            .ok_or(WorldError::TileTooLarge {
                max,
                limit: MAX_TILE_CAPACITY,
            })?;
        // Exclusive bound of a uniform raw draw up to a whole-unit limit, inclusive.
        let bound = |whole: i64| {
            let raw = i32::try_from(whole)
                .ok()
                .and_then(Fx::checked_from_int)
                .expect("limits fit Fx in validated rules")
                .to_raw();
            u32::try_from(raw).expect("limits are not negative in validated rules") + 1
        };
        let (energy_bound, store_bound) = (
            bound(rules.limits.max_energy),
            bound(rules.limits.max_store),
        );
        let fx = |raw: u32| Fx::from_raw(i32::try_from(raw).expect("drawn below 2^31"));

        let founders: Vec<Genome> = (0..FOUNDER_GENOMES)
            .map(|g| founder_genome(seed, g))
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
                            let amount = fx(draws.below(PATCH_FILL));
                            tile.patch
                                .set(Pool::Inorganic, element, x, y, amount)
                                .expect("in bounds");
                        }
                    }
                }
                let mut draws =
                    Draws::new::<DefaultGen>(&Key::tile(seed, 0, tile_id, FOUNDER_SALT));
                let rows: Vec<Organism> = (0..organisms)
                    .map(|i| {
                        let id = next_entity_id;
                        next_entity_id += 1;
                        let genome = &founders[idx(i % FOUNDER_GENOMES)];
                        Organism {
                            id,
                            genotype: genotypes.intern(genome.clone()).0,
                            birth_tick: 0,
                            x: fx(draws.below(SIDE << 16)),
                            y: fx(draws.below(SIDE << 16)),
                            heading: u16::try_from(draws.below(1 << 16)).expect("below 2^16"),
                            energy: fx(draws.below(energy_bound)),
                            c: fx(draws.below(store_bound)),
                            n: fx(draws.below(store_bound)),
                            p: fx(draws.below(store_bound)),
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
        // shortcut: tiles are stepped one after another on the calling thread, step them in
        // parallel when multi-tile worlds need the throughput.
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

    /// The tiles, in `TileId` order.
    #[must_use]
    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    /// BLAKE3 of the world's state, in the format the module documentation defines.
    ///
    /// # Panics
    /// If the world somehow holds more than `u32::MAX` tiles.
    #[must_use]
    pub fn state_hash(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.tick.to_le_bytes());
        let tiles = u32::try_from(self.tiles.len()).expect("tile ids are 16 bits");
        hasher.update(&tiles.to_le_bytes());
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

/// Founder genome `index` of the world: none has genes at index 0; the others hold
/// [`NEURAL_GENES`] genes with homology ids counting from 0, of which the first
/// `index - 1` are radiation-repair genes and the rest random connections between any two
/// of the 64 controller nodes.
fn founder_genome(seed: u64, index: u32) -> Genome {
    let Some(repair) = index.checked_sub(1) else {
        return Genome::new(Vec::new()).expect("no genes");
    };
    let mut draws = Draws::new::<DefaultGen>(&Key::world(seed, 0, index));
    let genes = (0..NEURAL_GENES)
        .map(|id| {
            if id < u64::from(repair) {
                let kind = GeneKind::RadiationRepair;
                return Gene::new(HomologyId(id), kind, Condition::Always, 0)
                    .expect("a repair gene has no parameters");
            }
            let [source, target, lo, hi] = draws.next_u32().to_le_bytes();
            let weight = i16::from_le_bytes([lo, hi]);
            Gene::connection(
                HomologyId(id),
                Condition::Always,
                source % MAX_NODES,
                target % MAX_NODES,
                weight,
            )
        })
        .collect();
    Genome::new(genes).expect("distinct homology ids")
}

#[cfg(test)]
mod tests;
