//! The double-buffered four-phase tick (design doc section 4.1).
//!
//! [`tick`] steps one tile and may run on any thread, because it writes only to that tile.
//! [`serial_commit`] then applies every tile's births in `TileId` order. Between the two,
//! a tile's organisms and patch are exactly as they were before the tick: the phases read
//! that state and write only the tile's buffers.
//!
//! Only sensing and division exist so far. Movement, ingestion, diffusion, death and
//! perturbations are not part of the tick yet.

use crate::Fx;
use crate::controller::ControllerState;
use crate::genotypes::GenotypeTable;
use crate::grid::SpatialGrid;
use crate::lifecycle::{PendingBirth, commit_births, resolve};
use crate::micro::MicroPatch;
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

    /// Appends the canonical encoding of the tile's state: the patch as
    /// [`MicroPatch::encode`] writes it, the organisms as [`Organisms::encode`] writes
    /// them, then `radiation_flux` as a little-endian `i32` raw. The grid, the actions and
    /// the births are buffers rebuilt every tick, and are left out.
    // shortcut: controller node values are left out although recurrent connections carry
    // them from tick to tick, so two tiles can differ and encode the same. Add them before
    // checkpoints restore a tile from these bytes.
    pub fn encode(&self, out: &mut Vec<u8>) {
        self.patch.encode(out);
        self.organisms.encode(out);
        out.extend_from_slice(&self.radiation_flux.to_raw().to_le_bytes());
    }
}

/// Phase 1, perturb and geodynamics. Nothing is scheduled yet, so it does nothing.
fn perturb(_tile: &mut Tile) {}

/// Runs the phases of one tick on one tile and returns its pending births, which stay in
/// `tile.births` for [`serial_commit`].
///
/// 1. **Perturb:** nothing yet.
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
    perturb(tile);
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

/// The serial commit step: applies the births of every tile with [`commit_births`], in
/// slice order. `tiles` must be in `TileId` order, and every tile's [`tick`] must have
/// returned. Identifier assignment then never depends on which thread stepped which tile.
///
/// # Panics
/// As [`commit_births`] does.
pub fn serial_commit(tiles: &mut [Tile], genotypes: &mut GenotypeTable, next_entity_id: &mut u64) {
    for tile in tiles {
        commit_births(
            &mut tile.organisms,
            &mut tile.births,
            genotypes,
            next_entity_id,
        );
    }
}

#[cfg(test)]
mod tests;
