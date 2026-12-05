//! The sense phase: each organism reads its surroundings, runs one controller step and
//! records the actions it chose (design doc section 4.3).
//!
//! Nothing here changes `Organisms` or `MicroPatch`. Actions are plain data for a later
//! phase to apply; that phase, not the controller, decides whether an organism physically
//! can ingest or divide.
//!
//! Inputs are in the world frame: core has no sine or cosine yet, so gradient and
//! neighbour offsets are along the patch's x and y axes, not relative to the heading.
//! Every input is within -1..=1. Light, temperature, genetic similarity, signals and bond
//! count are not sensed yet: their reserved input nodes read 0.

use crate::controller::{ControllerState, node};
use crate::genotypes::{GenotypeId, GenotypeTable};
use crate::grid::SpatialGrid;
use crate::index::idx;
use crate::micro::{Element, MicroPatch, Pool};
use crate::organisms::Organisms;
use crate::{Fx, Wide, activation};

/// A neighbour this close or closer is in contact. Never reaches past one grid cell.
// shortcut: this and the three scales below are fixed here, move them to rules.toml when
// the phase that applies actions sets real body sizes and store limits.
pub const CONTACT_RADIUS: Fx = Fx::ONE;
/// Gradients are multiplied by `2^6 = 64` before clamping, so a slope of 1/64 unit per
/// patch cell or steeper reads as 1. Without it a shallow field would read as almost 0.
pub const GRADIENT_SHIFT: u32 = 6;
/// Energy is divided by `2^10 = 1024` so that it reads as 0 to 1.
pub const ENERGY_SHIFT: u32 = 10;
/// Each element store is divided by `2^9 = 512` so that it reads as 0 to 1.
pub const STORE_SHIFT: u32 = 9;

/// The square of a distance, in raw units squared. Exact: `|d|` is below `2^31`.
fn squared(d: Fx) -> i64 {
    i64::from(d.to_raw()) * i64::from(d.to_raw())
}

/// `raw` as an `Fx`, clamped to -1..=1.
fn unit(raw: i64) -> Fx {
    Wide::from_raw(raw).clamp(-Wide::ONE, Wide::ONE).narrow()
}

/// Slope of one inorganic field at patch cell `(x, y)` along x (`along_x`) or y, per patch
/// cell, scaled and clamped. A central difference; at the patch edge, where one side is
/// missing, the one-sided difference. Zero if the cell is off the patch.
fn gradient(patch: &MicroPatch, element: Element, x: u32, y: u32, along_x: bool) -> Fx {
    let get = |step: Option<u32>| {
        let (x, y) = if along_x { (step?, y) } else { (x, step?) };
        patch.get(Pool::Inorganic, element, x, y)
    };
    let at = if along_x { x } else { y };
    let Some(here) = get(Some(at)) else {
        return Fx::ZERO;
    };
    let (behind, ahead) = (get(at.checked_sub(1)), get(at.checked_add(1)));
    // Cells the difference spans: 2 for a central difference, 1 at an edge.
    let span = i64::from(behind.is_some()) + i64::from(ahead.is_some());
    let rise = ahead.unwrap_or(here) - behind.unwrap_or(here);
    unit((i64::from(rise.to_raw()) << GRADIENT_SHIFT) / span.max(1))
}

/// The nearest other organism within one grid cell of the organism at `index`, as
/// `(squared distance, x offset, y offset)`. Ties go to the lowest index, which is the
/// lowest `EntityId`.
fn nearest(organisms: &Organisms, grid: &SpatialGrid, index: u32) -> Option<(i64, Fx, Fx)> {
    let (xs, ys) = (organisms.xs(), organisms.ys());
    let (x, y) = (xs[idx(index)], ys[idx(index)]);
    // At most 2^30, then shifted to raw units squared: at most 2^62.
    let reach = i64::from(grid.cell_size() * grid.cell_size()) << 32;
    grid.neighbours(organisms, x, y)
        .filter(|other| *other != index)
        .map(|other| {
            let (dx, dy) = (xs[idx(other)] - x, ys[idx(other)] - y);
            (squared(dx) + squared(dy), other, dx, dy)
        })
        .filter(|(distance, ..)| *distance <= reach)
        // The grid yields cells in row-major order, not index order, so compare both.
        .min_by_key(|(distance, other, ..)| (*distance, *other))
        .map(|(distance, _, dx, dy)| (distance, dx, dy))
}

/// Writes the inputs of the organism at `index` into `inputs`, one per input node, in the
/// order of [`node`].
///
/// - **Gradients:** the slope of each inorganic field at the organism's patch cell.
/// - **Energy and stores:** scaled by [`ENERGY_SHIFT`] and [`STORE_SHIFT`].
/// - **Neighbour:** the offset to the nearest other organism as a fraction of the grid
///   cell width, and its squared distance as a fraction of the squared cell width (there
///   is no square root in core). Only organisms within one cell width are seen. With none
///   in range the offset is 0 and the distance 1.
/// - **Contact:** 1 if that neighbour is within [`CONTACT_RADIUS`], else 0.
/// - **Reserved inputs** (light, temperature, similarity, signal, bond count): 0.
///
/// # Panics
/// If `inputs` is shorter than [`crate::controller::INPUTS`], `index` is not below
/// `organisms.len()`, the grid is stale, or the organism's position is off the grid.
pub fn sense(
    organisms: &Organisms,
    patch: &MicroPatch,
    grid: &SpatialGrid,
    index: u32,
    inputs: &mut [Fx],
) {
    let mut set = |node: u8, value: Fx| inputs[idx(u32::from(node))] = value;
    let o = organisms.get(index);

    // The neighbour comes first, because the grid query is what rejects a position off the
    // grid. The cell is at most 2^15 units, so its square fits u32 at 2^30.
    let cell = grid.cell_size();
    let (contact, dx, dy, distance) = match nearest(organisms, grid, index) {
        Some((squared_distance, dx, dy)) => (
            squared_distance <= squared(CONTACT_RADIUS),
            unit(i64::from(dx.to_raw()) / i64::from(cell)),
            unit(i64::from(dy.to_raw()) / i64::from(cell)),
            // Squared raw units carry 32 fraction bits; the result keeps 16.
            unit(squared_distance / (i64::from(cell * cell) << 16)),
        ),
        None => (false, Fx::ZERO, Fx::ZERO, Fx::ONE),
    };
    set(node::CONTACT, if contact { Fx::ONE } else { Fx::ZERO });
    set(node::NEIGHBOUR_X, dx);
    set(node::NEIGHBOUR_Y, dy);
    set(node::NEIGHBOUR_DISTANCE, distance);

    let whole = |v: Fx| u32::try_from(v.to_int()).expect("the grid query rejects negatives");
    let (x, y) = (whole(o.x), whole(o.y));
    for (element, first) in
        Element::ALL
            .into_iter()
            .zip([node::GRADIENT_C_X, node::GRADIENT_N_X, node::GRADIENT_P_X])
    {
        set(first, gradient(patch, element, x, y, true));
        set(first + 1, gradient(patch, element, x, y, false));
    }

    let scaled = |v: Fx, shift: u32| activation(Fx::from_raw(v.to_raw() / (1 << shift)));
    set(node::ENERGY, scaled(o.energy, ENERGY_SHIFT));
    set(node::STORE_C, scaled(o.c, STORE_SHIFT));
    set(node::STORE_N, scaled(o.n, STORE_SHIFT));
    set(node::STORE_P, scaled(o.p, STORE_SHIFT));

    for reserved in [
        node::LIGHT,
        node::TEMPERATURE,
        node::NEIGHBOUR_SIMILARITY,
        node::SIGNAL_IN,
        node::BOND_COUNT,
    ] {
        set(reserved, Fx::ZERO);
    }
}

/// The actions each organism chose this tick: one row per organism, parallel to
/// [`Organisms`]. Plain data; nothing is applied here.
#[derive(Debug)]
pub struct Actions {
    thrust: Vec<Fx>,
    turn: Vec<Fx>,
    ingest: Vec<bool>,
    divide: Vec<bool>,
}

impl Actions {
    /// An empty record with room for `capacity` organisms, so recording allocates nothing.
    #[must_use]
    pub fn with_capacity(capacity: u32) -> Self {
        let cap = idx(capacity);
        Self {
            thrust: Vec::with_capacity(cap),
            turn: Vec::with_capacity(cap),
            ingest: Vec::with_capacity(cap),
            divide: Vec::with_capacity(cap),
        }
    }

    /// Thrust per organism, -1 to 1.
    #[must_use]
    pub fn thrust(&self) -> &[Fx] {
        &self.thrust
    }

    /// Turn per organism, -1 to 1.
    #[must_use]
    pub fn turn(&self) -> &[Fx] {
        &self.turn
    }

    /// Whether each organism asked to ingest.
    #[must_use]
    pub fn ingest(&self) -> &[bool] {
        &self.ingest
    }

    /// Whether each organism asked to divide.
    #[must_use]
    pub fn divide(&self) -> &[bool] {
        &self.divide
    }

    fn clear(&mut self) {
        self.thrust.clear();
        self.turn.clear();
        self.ingest.clear();
        self.divide.clear();
    }

    /// Appends the actions read from one organism's output nodes.
    fn push(&mut self, nodes: &[Fx]) {
        let out = |node: u8| nodes[idx(u32::from(node))];
        self.thrust.push(out(node::THRUST));
        self.turn.push(out(node::TURN));
        self.ingest.push(out(node::INGEST) > Fx::ZERO);
        self.divide.push(out(node::DIVIDE) > Fx::ZERO);
    }
}

/// The sense phase for one tile: for every organism in index order, read its inputs, run
/// one propagation step of its genome's controller and record its actions.
///
/// `organisms`, `patch`, `grid` and `genotypes` are only read. `state` and `actions` are the
/// only things written, and `actions` is replaced, not appended to. `ingest` and `divide`
/// say what the organism asked for, not what it can afford.
///
/// Allocates only when `genotypes` holds a genotype `state` has not compiled yet, or when
/// `actions` was built with less capacity than there are organisms.
///
/// # Panics
/// If the grid is stale or a position is off it, if there are more organisms than `state`
/// has capacity for, or if an organism's genotype is not in `genotypes`.
pub fn sense_and_decide(
    organisms: &Organisms,
    patch: &MicroPatch,
    grid: &SpatialGrid,
    genotypes: &GenotypeTable,
    state: &mut ControllerState,
    actions: &mut Actions,
) {
    state.sync(organisms, genotypes);
    actions.clear();
    for index in 0..organisms.len() {
        sense(organisms, patch, grid, index, state.inputs_mut(index));
        let genotype = GenotypeId(organisms.get(index).genotype);
        actions.push(state.step(index, genotype));
    }
}

#[cfg(test)]
mod tests;
