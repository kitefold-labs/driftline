//! The neutral shadow control (design doc section 4.8): a replay of a live run's demographic
//! tape with the selection taken out.
//!
//! [`ShadowControl::run`] builds the same world as the live run (same seed, rules and
//! founders) and, for each tape row, applies the row's counts of deaths and births to
//! organisms chosen uniformly at random. Nothing is sensed or decided, so the genome has no
//! say in who dies or who divides: selection is the only thing removed.
//!
//! # Same and different
//!
//! - **Same:** the founders ([`World::new`]), the split of energy and stores at division and
//!   the mutation operators and rates at the tile's radiation flux (both through the one
//!   birth builder `resolve` also uses), id assignment and genotype interning
//!   ([`commit_births_with`]), and `TileId` order.
//! - **Different:** who dies and who divides. Both come from [`Draws::below`] on the key of
//!   the row's `(tick, tile)` with [`SHADOW_SALT`].
//!
//! # Order inside a row
//!
//! Deaths first, then births. Victims are distinct: a partial Fisher-Yates over the tile's
//! indices, applied in ascending order through `Organisms::commit`, each releasing its
//! genotype. Parents are drawn with replacement from the survivors. A tile ends a row with
//! `before - deaths + births` organisms.
//!
//! # Mutation keys
//!
//! A live parent divides at most once a tick, so its id keys its mutation. A shadow parent
//! can be drawn twice, so each birth gets its own key instead: an entity key in the top half
//! of the id space, built from the tile and the birth's ordinal in its row, with
//! [`MUTATION_SALT`]. A repeated parent therefore does not repeat a mutation.
//!
//! # The death record
//!
//! Core has no death record of its own, because nothing in a live run dies yet. The shadow
//! reports each death as a [`DeathRecord`] and each birth as a [`BirthRecord`] to the
//! caller's [`ShadowSink`]. Core never names telemetry: `driftline-telemetry` maps tape rows
//! to [`ShadowRow`]s and builds the shadow's own tape from the sink.
//!
//! Only asexual births and deaths exist in a live run today. A tape column with no handler
//! is refused by the mapping, never skipped.

use std::collections::BTreeMap;
use std::fmt;

use crate::genotypes::GenotypeId;
use crate::index::idx;
use crate::lifecycle::{
    BirthRecord, MUTATION_SALT, PendingBirth, commit_births_with, pending_birth,
};
use crate::organisms::Organism;
use crate::rng::{DefaultGen, Draws, Key};
use crate::rules::Rules;
use crate::world::{World, WorldError};

/// Salt of the draws that pick victims and parents. It is below the top half of the salt
/// space, which belongs to mutation, and differs from the world builder's salts (0 and 1).
pub const SHADOW_SALT: u32 = 2;
/// Marks a shadow birth's mutation key: the top bit of the entity id, which no `EntityId`
/// reaches.
const BIRTH_KEY_BIT: u64 = 1 << 63;

/// The population tier of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShadowTier {
    /// Individual organisms on a tile's patch.
    Micro,
    /// Aggregated populations. Not supported yet.
    Meso,
}

/// What the shadow applies for one `(tick, tile, tier)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowRow {
    /// The tick the changes happened in; at least 1.
    pub tick: u64,
    /// Index of the tile in `TileId` order.
    pub tile: u16,
    /// The tier of the counts.
    pub tier: ShadowTier,
    /// Organisms to divide, chosen uniformly from the survivors of the row's deaths.
    pub asexual_births: u32,
    /// Organisms to remove, chosen uniformly.
    pub deaths: u32,
}

/// One organism the shadow removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeathRecord {
    /// The tick of the row.
    pub tick: u64,
    /// Index of the tile in `TileId` order.
    pub tile: u16,
    /// The victim's genotype.
    pub genotype: GenotypeId,
}

/// Receives what the shadow does, in the order it happens within a row: the deaths in
/// ascending index order, then the births.
pub trait ShadowSink {
    /// A birth was committed in `tick`.
    fn birth(&mut self, tick: u64, record: &BirthRecord<'_>);
    /// An organism died.
    fn death(&mut self, record: DeathRecord);
}

/// Why a shadow run, or the mapping into it, stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShadowError {
    /// The world could not be built from the seed, rules and shape.
    World(WorldError),
    /// A row asks for births on a tile that has no survivor to divide.
    NoParent {
        /// The row's tick.
        tick: u64,
        /// The row's tile.
        tile: u16,
    },
    /// A row asks for more deaths than the tile has organisms.
    NoVictim {
        /// The row's tick.
        tick: u64,
        /// The row's tile.
        tile: u16,
    },
    /// A row that cannot be applied: out of order, on a tick outside the run, on a tile
    /// that does not exist, or with births that would not fit the tile.
    InvalidRow {
        /// The row's tick.
        tick: u64,
        /// The row's tile.
        tile: u16,
    },
    /// A tape column or tier with no shadow handler holds a non-zero count.
    Unsupported(&'static str),
}

impl fmt::Display for ShadowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::World(e) => write!(f, "cannot build the shadow world: {e}"),
            Self::NoParent { tick, tile } => {
                write!(
                    f,
                    "tick {tick}, tile {tile}: births but no organism to divide"
                )
            }
            Self::NoVictim { tick, tile } => {
                write!(f, "tick {tick}, tile {tile}: more deaths than organisms")
            }
            Self::InvalidRow { tick, tile } => write!(
                f,
                "tick {tick}, tile {tile}: the row is out of order, outside the run, on a \
                 missing tile, or over the tile's capacity"
            ),
            Self::Unsupported(name) => write!(
                f,
                "the tape has a non-zero count in a column or tier the shadow control cannot \
                 apply: {name}"
            ),
        }
    }
}

impl std::error::Error for ShadowError {}

/// Where a finished shadow run stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowOutcome {
    /// The tick the run covered.
    pub tick: u64,
    /// The shadow world's state hash. It differs from the live run's by design.
    pub hash: [u8; 32],
    /// Organisms on each tile, in `TileId` order.
    pub tile_counts: Vec<u32>,
    /// Genotypes ever interned, extinct ones included.
    pub genotypes: u32,
    /// Genotypes with at least one living organism.
    pub live_genotypes: u32,
}

/// The shadow runner. See the module docs.
#[derive(Debug, Clone, Copy)]
pub struct ShadowControl;

impl ShadowControl {
    /// Builds the world `World::new(seed, rules, tiles, organisms)` and applies `rows` to
    /// it up to `to_tick`, reporting births and deaths to `sink`.
    ///
    /// `rows` is sorted strictly by `(tick, tile, tier)`, with ticks from 1 to `to_tick`.
    /// Ticks without a row only advance the counter, so the final tick is `to_tick`.
    ///
    /// # Errors
    /// [`ShadowError`]: the world cannot be built, a row is invalid, a tile has more deaths
    /// than organisms or births without a survivor, or a row is Meso. Nothing is applied
    /// partially in silence: the first error stops the run.
    ///
    /// # Panics
    /// If `rules` was not validated.
    pub fn run(
        seed: u64,
        rules: &Rules,
        tiles: u16,
        organisms: u32,
        rows: &[ShadowRow],
        to_tick: u64,
        sink: &mut impl ShadowSink,
    ) -> Result<ShadowOutcome, ShadowError> {
        let mut world = World::new(seed, rules, tiles, organisms).map_err(ShadowError::World)?;
        let mut last: Option<(u64, u16, ShadowTier)> = None;
        for row in rows {
            let invalid = ShadowError::InvalidRow {
                tick: row.tick,
                tile: row.tile,
            };
            let key = (row.tick, row.tile, row.tier);
            if row.tick == 0 || row.tick > to_tick || last.is_some_and(|l| l >= key) {
                return Err(invalid);
            }
            last = Some(key);
            if row.tier == ShadowTier::Meso {
                return Err(ShadowError::Unsupported("meso tier"));
            }
            apply(&mut world, row, sink)?;
        }
        let (_, state) = world.parts_mut();
        state.tick = to_tick;
        let state = world.state();
        Ok(ShadowOutcome {
            tick: to_tick,
            hash: state.state_hash(),
            tile_counts: state.tiles.iter().map(|t| t.organisms.len()).collect(),
            genotypes: state.genotypes.len(),
            live_genotypes: u32::try_from(
                state
                    .genotypes
                    .iter()
                    .filter(|(_, g)| g.live_count > 0)
                    .count(),
            )
            .expect("fewer genotypes than a u32 holds"),
        })
    }
}

/// Applies one Micro row: deaths, then births.
fn apply(
    world: &mut World,
    row: &ShadowRow,
    sink: &mut impl ShadowSink,
) -> Result<(), ShadowError> {
    let (rules, state) = world.parts_mut();
    let (tick, tile_id) = (row.tick, row.tile);
    state.tick = tick;
    let invalid = ShadowError::InvalidRow {
        tick,
        tile: tile_id,
    };
    let tile = state
        .tiles
        .get_mut(idx(u32::from(tile_id)))
        .ok_or(invalid)?;
    let before = tile.organisms.len();
    if row.deaths > before {
        return Err(ShadowError::NoVictim {
            tick,
            tile: tile_id,
        });
    }
    let survivors = before - row.deaths;
    if row.asexual_births > 0 && survivors == 0 {
        return Err(ShadowError::NoParent {
            tick,
            tile: tile_id,
        });
    }
    if u64::from(survivors) + u64::from(row.asexual_births) > u64::from(tile.organisms.capacity()) {
        return Err(invalid);
    }
    let mut draws = Draws::new::<DefaultGen>(&Key::tile(state.seed, tick, tile_id, SHADOW_SALT));

    if row.deaths > 0 {
        // Partial Fisher-Yates: the first `deaths` slots end up as distinct uniform picks.
        let mut pool: Vec<u32> = (0..before).collect();
        for i in 0..row.deaths {
            let j = i + draws.below(before - i);
            pool.swap(idx(i), idx(j));
        }
        let mut dead = pool[..idx(row.deaths)].to_vec();
        dead.sort_unstable();
        for index in &dead {
            let genotype = GenotypeId(tile.organisms.get(*index).genotype);
            sink.death(DeathRecord {
                tick,
                tile: tile_id,
                genotype,
            });
            state.genotypes.release(genotype);
        }
        tile.organisms.commit(&dead, &[]);
    }

    if row.asexual_births > 0 {
        // A parent drawn again divides what it has left, so its stores never go negative.
        let mut working: BTreeMap<u32, Organism> = BTreeMap::new();
        let mut births: Vec<PendingBirth> = Vec::new();
        for ordinal in 0..row.asexual_births {
            let index = draws.below(survivors);
            let current = working
                .get(&index)
                .copied()
                .unwrap_or_else(|| tile.organisms.get(index));
            let genome = &state
                .genotypes
                .get(GenotypeId(current.genotype))
                .expect("an organism's genotype is in the table")
                .genome;
            let id = BIRTH_KEY_BIT | (u64::from(tile_id) << 32) | u64::from(ordinal);
            let key = Key::entity(state.seed, tick, id, MUTATION_SALT);
            let birth = pending_birth(
                index,
                &current,
                genome,
                &key,
                tick,
                rules,
                tile.radiation_flux,
            );
            working.insert(
                index,
                Organism {
                    energy: current.energy - birth.child.energy,
                    c: current.c - birth.child.c,
                    n: current.n - birth.child.n,
                    p: current.p - birth.child.p,
                    ..current
                },
            );
            births.push(birth);
        }
        commit_births_with(
            &mut tile.organisms,
            &mut births,
            &mut state.genotypes,
            rules,
            &mut state.next_entity_id,
            tile_id,
            &mut |record| sink.birth(tick, record),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests;
