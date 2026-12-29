//! The double-buffered four-phase tick (design doc section 4.1).
//!
//! [`tick`] steps one tile and may run on any thread, because it writes only to that tile.
//! [`serial_commit`] then applies every tile's births in `TileId` order. Between the two,
//! a tile's organisms and patch are exactly as they were before the tick: the phases read
//! that state and write only the tile's buffers.
//!
//! Only sensing and division exist so far. Movement, ingestion, diffusion and death are not
//! part of the tick yet. Perturbations are applied by `World::step_with` before the tiles
//! are ticked, which is phase 1 of the tick.

use crate::Fx;
use crate::canon::{CanonError, Reader, Writer};
use crate::controller::ControllerState;
use crate::fx::FRAC_BITS;
use crate::genotypes::GenotypeTable;
use crate::grid::SpatialGrid;
use crate::lifecycle::{BirthRecord, PendingBirth, commit_births_with, resolve};
use crate::micro::{MicroPatch, SIDE};
use crate::organisms::Organisms;
use crate::rules::Rules;
use crate::sense::{Actions, sense_and_decide};

/// What every tile reads during one tick, and none may change.
#[derive(Debug, Clone, Copy)]
pub struct TickContext<'a> {
    /// The world's genotype table. It changes only in the serial commit.
    pub genotypes: &'a GenotypeTable,
    /// The validated rules of the epoch.
    pub rules: &'a Rules,
    /// The world's seed.
    pub world_seed: u64,
    /// The tick being run.
    pub tick: u64,
}

/// One tile's Micro state, and the buffers its tick reuses.
#[derive(Debug)]
pub struct Tile {
    /// The tile's organisms.
    pub organisms: Organisms,
    /// The tile's chemical fields.
    pub patch: MicroPatch,
    /// Local ionizing radiation; scales the mutation rates. Never negative.
    pub radiation_flux: Fx,
    /// Spatial index, rebuilt by the sense phase.
    pub grid: SpatialGrid,
    /// Controller node values, parallel to `organisms`. Paired with one genotype table.
    // shortcut: each tile's `sync` compiles every genotype born anywhere in the world, so
    // compile work and memory grow as tiles x genotypes, and a tile with no births still
    // allocates. Move to one controller cache per genotype table when that cost shows.
    pub state: ControllerState,
    /// The `ActionBuffer`: what the sense phase recorded this tick.
    pub actions: Actions,
    /// Divisions accepted this tick, waiting for the serial commit.
    pub births: Vec<PendingBirth>,
}

impl Tile {
    /// An empty tile with room for `capacity` organisms, zeroed fields and a radiation
    /// flux of 1.
    ///
    /// # Panics
    /// If `capacity * 64` does not fit in `u32`.
    #[must_use]
    pub fn with_capacity(capacity: u32) -> Self {
        Self {
            organisms: Organisms::with_capacity(capacity),
            patch: MicroPatch::new(),
            radiation_flux: Fx::ONE,
            grid: SpatialGrid::micro(capacity),
            state: ControllerState::with_capacity(capacity),
            actions: Actions::with_capacity(capacity),
            births: Vec::new(),
        }
    }

    /// Appends the canonical encoding: the radiation flux as an `i32` raw, the organisms
    /// ([`Organisms::encode`]), their controller node values ([`ControllerState::encode`]),
    /// then the patch's canonical bytes behind their `u32` length.
    ///
    /// The grid, the actions and the compiled controllers are rebuilt from this state by
    /// the next tick, so they are not written.
    ///
    /// # Panics
    /// If births are pending: a tile is encoded between ticks, after [`serial_commit`].
    pub fn encode(&self, out: &mut Vec<u8>) {
        assert!(
            self.births.is_empty(),
            "a tile is encoded between ticks, after the serial commit"
        );
        Writer::new(out).i32(self.radiation_flux.to_raw());
        self.organisms.encode(out);
        self.state.encode(&self.organisms, out);
        let mut patch = Vec::new();
        self.patch.encode(&mut patch);
        Writer::new(out).bytes(&patch);
    }

    /// Reads the canonical encoding into a tile with room for `capacity` organisms and
    /// fresh buffers. Never panics on bad input.
    ///
    /// # Errors
    /// If the input is cut short, the radiation flux is negative, the organisms or the
    /// patch are invalid, or an organism's position is off the patch.
    ///
    /// # Panics
    /// If `capacity * 64` does not fit in `u32`.
    pub fn decode(r: &mut Reader<'_>, capacity: u32) -> Result<Self, CanonError> {
        let radiation_flux = Fx::from_raw(r.i32()?);
        if radiation_flux < Fx::ZERO {
            return Err(CanonError::RadiationFlux);
        }
        let organisms = Organisms::decode(r, capacity)?;
        // The grid panics on a position outside the patch, so reject one here.
        let extent = i64::from(SIDE) << FRAC_BITS;
        let on_patch = |v: &Fx| (0..extent).contains(&i64::from(v.to_raw()));
        if !organisms.xs().iter().chain(organisms.ys()).all(on_patch) {
            return Err(CanonError::Position);
        }
        let state = ControllerState::decode(r, &organisms)?;
        let patch = MicroPatch::decode(r.bytes()?).map_err(CanonError::Patch)?;
        Ok(Self {
            organisms,
            patch,
            radiation_flux,
            grid: SpatialGrid::micro(capacity),
            state,
            actions: Actions::with_capacity(capacity),
            births: Vec::new(),
        })
    }
}

/// Runs the phases of one tick on one tile and returns its pending births, which stay in
/// `tile.births` for [`serial_commit`].
///
/// 1. **Perturb:** done before this by `World::step_with`, which applies the
///    perturbations due in the tick.
/// 2. **Sense and decide:** rebuilds the grid, then [`sense_and_decide`], which gets the
///    organisms and the patch by shared reference and writes `tile.actions`.
/// 3. **Resolve:** [`resolve`], which gets only `tile.actions`, the organisms by shared
///    reference and `ctx`, and writes `tile.births`.
/// 4. **Lifecycle:** the per-tile part is empty; births are applied by [`serial_commit`].
///
/// The tile's organisms and patch are not changed.
///
/// # Panics
/// As [`sense_and_decide`] and [`resolve`] do.
pub fn tick<'a>(tile: &'a mut Tile, ctx: &TickContext<'_>) -> &'a [PendingBirth] {
    let organisms = &tile.organisms;
    tile.grid.rebuild(organisms);
    sense_and_decide(
        organisms,
        &tile.patch,
        &tile.grid,
        ctx.genotypes,
        &mut tile.state,
        &mut tile.actions,
    );
    resolve(
        &tile.actions,
        organisms,
        tile.radiation_flux,
        ctx,
        &mut tile.births,
    );
    &tile.births
}

/// The serial commit step: applies the births of every tile with [`crate::commit_births`], in
/// slice order. `tiles` must be in `TileId` order, and every tile's [`tick`] must have
/// returned. Identifier assignment then never depends on which thread stepped which tile.
/// `rules` must be the rules of the tick's [`TickContext`].
///
/// # Panics
/// As [`crate::commit_births`] does.
pub fn serial_commit(
    tiles: &mut [Tile],
    genotypes: &mut GenotypeTable,
    rules: &Rules,
    next_entity_id: &mut u64,
) {
    serial_commit_with(tiles, genotypes, rules, next_entity_id, &mut |_| {});
}

/// [`serial_commit`] that reports every birth to `observe`, with the tile's index in
/// slice order.
///
/// # Panics
/// As [`serial_commit`] does, or if there are more than `u16::MAX + 1` tiles.
pub fn serial_commit_with(
    tiles: &mut [Tile],
    genotypes: &mut GenotypeTable,
    rules: &Rules,
    next_entity_id: &mut u64,
    observe: &mut impl FnMut(&BirthRecord<'_>),
) {
    for (index, tile) in tiles.iter_mut().enumerate() {
        commit_births_with(
            &mut tile.organisms,
            &mut tile.births,
            genotypes,
            rules,
            next_entity_id,
            u16::try_from(index).expect("tile index fits u16"),
            observe,
        );
    }
}

#[cfg(test)]
mod tests;
