//! `MicroPatch`: the 128x128 chemical grid of one tile (design doc sections 3.1 and 4.2).
//!
//! Six `Fx` fields per cell: inorganic then detritus pools, each for C, N and P. Every
//! transfer is computed once as a single amount, debited from its source and credited to its
//! destination, rounding toward zero, so per-element totals never change.

use std::fmt;

use crate::index::idx;
use crate::{Fx, Wide};

/// Cells along one side of the patch.
pub const SIDE: u32 = 128;
/// Cells in the patch.
pub const CELLS: u32 = SIDE * SIDE;
/// Fields per cell: two pools times three elements.
const FIELDS: u32 = 6;
/// Largest diffusion rate, 1/8. A cell has up to four edges, so at this rate it moves at
/// most halfway to each neighbour's level: it cannot be overdrawn and cannot overshoot.
/// Above 1/8 cell-scale patterns oscillate instead of smoothing; at 1/4 a checkerboard
/// swaps its two values every tick and never decays.
pub const MAX_DIFFUSION_RATE: Fx = Fx::from_raw(Fx::ONE.to_raw() / 8);

/// A conserved element tracked in the chemical fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Element {
    /// Carbon.
    Carbon,
    /// Nitrogen.
    Nitrogen,
    /// Phosphorus.
    Phosphorus,
}

impl Element {
    /// Every element, in field order.
    pub const ALL: [Self; 3] = [Self::Carbon, Self::Nitrogen, Self::Phosphorus];

    pub(crate) fn ordinal(self) -> u32 {
        match self {
            Self::Carbon => 0,
            Self::Nitrogen => 1,
            Self::Phosphorus => 2,
        }
    }
}

/// Which form an element is held in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pool {
    /// Dissolved inorganic nutrient, which diffuses.
    Inorganic,
    /// Dead organic matter, which decomposes into inorganic.
    Detritus,
}

impl Pool {
    fn ordinal(self) -> u32 {
        match self {
            Self::Inorganic => 0,
            Self::Detritus => 1,
        }
    }
}

/// Why `MicroPatch::decode` rejected its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// The input is not exactly a length prefix plus the six fields.
    Length,
    /// The length prefix is not the field count.
    Prefix,
    /// A pool holds a negative amount.
    Negative,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Length => "micro patch has the wrong byte length",
            Self::Prefix => "micro patch length prefix is wrong",
            Self::Negative => "micro patch holds a negative pool",
        })
    }
}

impl std::error::Error for DecodeError {}

/// The chemical fields of one tile, stored in one contiguous block.
///
/// Field order is inorganic C, N, P, then detritus C, N, P; each field is `CELLS` values in
/// row-major order (`y * 128 + x`). Pools are never negative.
#[derive(Debug, Clone)]
pub struct MicroPatch {
    data: Vec<Fx>,
    /// Start-of-step snapshot for `diffuse`, kept so a tick allocates nothing. Not state:
    /// it is left out of equality and the encoding.
    scratch: Vec<Fx>,
}

impl PartialEq for MicroPatch {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}

impl Eq for MicroPatch {}

impl Default for MicroPatch {
    fn default() -> Self {
        Self::new()
    }
}

impl MicroPatch {
    /// An empty patch.
    #[must_use]
    pub fn new() -> Self {
        Self {
            data: vec![Fx::ZERO; idx(FIELDS * CELLS)],
            scratch: vec![Fx::ZERO; idx(CELLS)],
        }
    }

    fn field_start(pool: Pool, element: Element) -> u32 {
        (pool.ordinal() * 3 + element.ordinal()) * CELLS
    }

    fn field(&self, pool: Pool, element: Element) -> &[Fx] {
        let start = Self::field_start(pool, element);
        &self.data[idx(start)..idx(start + CELLS)]
    }

    fn field_mut(&mut self, pool: Pool, element: Element) -> &mut [Fx] {
        let start = Self::field_start(pool, element);
        &mut self.data[idx(start)..idx(start + CELLS)]
    }

    /// The amount in a cell, or `None` if `(x, y)` is outside the patch.
    #[must_use]
    pub fn get(&self, pool: Pool, element: Element, x: u32, y: u32) -> Option<Fx> {
        (x < SIDE && y < SIDE).then(|| self.field(pool, element)[idx(y * SIDE + x)])
    }

    /// Sets a cell. `None` (and no change) if `(x, y)` is outside the patch.
    ///
    /// # Panics
    /// If `value` is negative.
    #[must_use]
    pub fn set(&mut self, pool: Pool, element: Element, x: u32, y: u32, value: Fx) -> Option<()> {
        assert!(value >= Fx::ZERO, "pools are never negative");
        (x < SIDE && y < SIDE).then(|| self.field_mut(pool, element)[idx(y * SIDE + x)] = value)
    }

    /// One pool of one element over the whole patch.
    #[must_use]
    pub fn pool_total(&self, pool: Pool, element: Element) -> Wide {
        self.field(pool, element)
            .iter()
            .fold(Wide::ZERO, |sum, v| sum + v.widen())
    }

    /// Inorganic plus detritus of one element over the whole patch.
    #[must_use]
    pub fn total(&self, element: Element) -> Wide {
        [Pool::Inorganic, Pool::Detritus]
            .into_iter()
            .flat_map(|pool| self.field(pool, element))
            .fold(Wide::ZERO, |sum, v| sum + v.widen())
    }

    /// Spreads each inorganic field toward its neighbours.
    ///
    /// Fluxes are computed from a snapshot taken at the start of the step. Edges are visited in
    /// row-major order, each cell's right edge then its down edge; the patch boundary is closed.
    /// An edge moves `(a - b) * rate` (rounded toward zero) from `a`'s cell to `b`'s, once.
    ///
    /// Because each flux rounds toward zero, a difference below `1 / rate` raw units moves
    /// nothing. A field therefore settles with gradients of up to that much per cell left
    /// in place, and the smaller the rate, the coarser that floor: at a rate of 0.001,
    /// differences under about 0.015 units per cell never diffuse. Totals stay exact.
    ///
    /// # Panics
    /// If `rate` is outside `0..=MAX_DIFFUSION_RATE`.
    pub fn diffuse(&mut self, rate: Fx) {
        assert!(
            (Fx::ZERO..=MAX_DIFFUSION_RATE).contains(&rate),
            "diffusion rate must be within 0 to 1/8"
        );
        let Self { data, scratch } = self;
        let snapshot = &mut scratch[..idx(CELLS)];
        for element in Element::ALL {
            let start = Self::field_start(Pool::Inorganic, element);
            let live = &mut data[idx(start)..idx(start + CELLS)];
            snapshot.copy_from_slice(live);
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let from = y * SIDE + x;
                    let right = (x + 1 < SIDE).then(|| from + 1);
                    let down = (y + 1 < SIDE).then(|| from + SIDE);
                    for to in right.into_iter().chain(down) {
                        let flux = (snapshot[idx(from)] - snapshot[idx(to)])
                            .checked_mul(rate)
                            .expect("a flux is smaller than the difference it comes from");
                        live[idx(from)] -= flux;
                        live[idx(to)] += flux;
                    }
                }
            }
        }
    }

    /// Converts `detritus * rate` (rounded toward zero) of each cell and element to inorganic;
    /// the remainder stays detritus.
    ///
    /// # Panics
    /// If `rate` is outside `0..=1`, or an inorganic pool overflows `Fx`. Like any overflow
    /// in core that is a bug, not a state to recover from: cells before the overflowing one
    /// have already been updated.
    pub fn decompose(&mut self, rate: Fx) {
        assert!(
            (Fx::ZERO..=Fx::ONE).contains(&rate),
            "decomposition rate must be within 0 to 1"
        );
        for element in Element::ALL {
            for cell in 0..idx(CELLS) {
                let detritus = self.field(Pool::Detritus, element)[cell];
                let moved = detritus
                    .checked_mul(rate)
                    .expect("a product with a rate of at most 1 fits");
                self.field_mut(Pool::Detritus, element)[cell] -= moved;
                self.field_mut(Pool::Inorganic, element)[cell] += moved;
            }
        }
    }

    /// Appends the canonical encoding: a little-endian `u32` field-value count, then every
    /// value as a little-endian `i32` raw, in field order. No padding.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(FIELDS * CELLS).to_le_bytes());
        for v in &self.data {
            out.extend_from_slice(&v.to_raw().to_le_bytes());
        }
    }

    /// Reads the canonical encoding. Never panics on bad input.
    ///
    /// # Errors
    /// If the length is wrong, the prefix is wrong, or a pool is negative.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let (prefix, body) = bytes.split_first_chunk::<4>().ok_or(DecodeError::Length)?;
        if body.len() != idx(FIELDS * CELLS * 4) {
            return Err(DecodeError::Length);
        }
        if u32::from_le_bytes(*prefix) != FIELDS * CELLS {
            return Err(DecodeError::Prefix);
        }
        let data: Vec<Fx> = body
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| Fx::from_raw(i32::from_le_bytes(*c)))
            .collect();
        if data.iter().any(|v| *v < Fx::ZERO) {
            return Err(DecodeError::Negative);
        }
        Ok(Self {
            data,
            scratch: vec![Fx::ZERO; idx(CELLS)],
        })
    }
}
