//! `Perturbation`: an external change to the world that takes effect at a chosen tick
//! (design doc section 4.5).
//!
//! # Mapping to `QueuePerturbationRequest`
//!
//! Core does not depend on `driftline-proto`, so the type corresponds to the request in
//! `proto/driftline/v1/world_control.proto` field by field:
//!
//! | core field | proto field | meaning |
//! |---|---|---|
//! | `kind` | `kind` | [`PerturbationKind::AddInorganic`] is `PERTURBATION_KIND_ADD_INORGANIC` (1) |
//! | `tile` | `tile_id` | the tile's index in world order, 16 bits |
//! | `x`, `y` | `x`, `y` | patch cell column and row, each below [`SIDE`] |
//! | `element` | `element` | by name; the wire number is the proto's (1 C, 2 N, 3 P) |
//! | `amount` | `amount` | raw `Fx` bits, never negative |
//! | `seq`, `apply_tick` | response `seq`, `apply_tick` | chosen by the server, not by the client |
//!
//! Only the one kind the proto defines exists. Any other kind number is rejected with
//! [`PerturbationError::UnsupportedKind`], at decode and at apply, and never panics.

use std::fmt;

use crate::Fx;
use crate::canon::{CanonError, Reader, Writer};
use crate::micro::{Element, Pool, SIDE};
use crate::tick::Tile;

/// What a perturbation does. Named as `PerturbationKind` in the proto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerturbationKind {
    /// Adds `amount` of `element` to the inorganic pool of one patch cell.
    AddInorganic,
}

impl PerturbationKind {
    /// The kind's number on the wire, as the proto's enum gives it.
    #[must_use]
    pub fn number(self) -> u32 {
        match self {
            Self::AddInorganic => 1,
        }
    }

    /// The kind with wire number `n`.
    ///
    /// # Errors
    /// [`PerturbationError::UnsupportedKind`] for any other number.
    pub fn from_number(n: u32) -> Result<Self, PerturbationError> {
        match n {
            1 => Ok(Self::AddInorganic),
            _ => Err(PerturbationError::UnsupportedKind(n)),
        }
    }
}

/// An external change, scheduled for a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Perturbation {
    /// Order in the log, assigned by the server; contiguous from 0.
    pub seq: u64,
    /// The tick it takes effect in, before that tick's sensing.
    pub apply_tick: u64,
    /// What it does.
    pub kind: PerturbationKind,
    /// The tile it hits, as an index in world order.
    pub tile: u16,
    /// Patch cell column.
    pub x: u32,
    /// Patch cell row.
    pub y: u32,
    /// The element added.
    pub element: Element,
    /// The amount added, as an `Fx`. Never negative.
    pub amount: Fx,
}

/// Why a perturbation was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerturbationError {
    /// A kind number this build does not know.
    UnsupportedKind(u32),
    /// An element number that is not 1, 2 or 3.
    UnknownElement(u8),
    /// The tile does not exist.
    TileOutOfRange {
        /// The tile asked for.
        tile: u16,
    },
    /// The cell is off the patch.
    CellOutOfRange {
        /// Column.
        x: u32,
        /// Row.
        y: u32,
    },
    /// The amount is negative.
    NegativeAmount,
    /// The pool would overflow `Fx`.
    PoolOverflow,
    /// The apply tick is not in the future.
    NotInFuture {
        /// The tick asked for.
        apply_tick: u64,
        /// The world's tick.
        tick: u64,
    },
    /// A stepping call got perturbations out of `(apply_tick, tile, seq)` order, or one
    /// whose tick has already passed.
    Unordered {
        /// The out-of-order entry.
        seq: u64,
    },
    /// The bytes are not a perturbation.
    Encoding(CanonError),
}

impl fmt::Display for PerturbationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedKind(k) => write!(f, "unsupported perturbation kind {k}"),
            Self::UnknownElement(e) => write!(f, "unknown element number {e}"),
            Self::TileOutOfRange { tile } => write!(f, "tile {tile} does not exist"),
            Self::CellOutOfRange { x, y } => write!(f, "cell ({x}, {y}) is off the patch"),
            Self::NegativeAmount => write!(f, "the amount is negative"),
            Self::PoolOverflow => write!(f, "the pool would overflow"),
            Self::NotInFuture { apply_tick, tick } => {
                write!(
                    f,
                    "apply tick {apply_tick} is not after the current tick {tick}"
                )
            }
            Self::Unordered { seq } => write!(
                f,
                "perturbation {seq} is out of (apply_tick, tile, seq) order or already past"
            ),
            Self::Encoding(e) => write!(f, "invalid perturbation bytes: {e}"),
        }
    }
}

impl std::error::Error for PerturbationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encoding(e) => Some(e),
            _ => None,
        }
    }
}

/// The element's wire number: the proto's, not the core ordinal.
fn element_number(element: Element) -> u8 {
    match element {
        Element::Carbon => 1,
        Element::Nitrogen => 2,
        Element::Phosphorus => 3,
    }
}

impl Perturbation {
    /// The ordering key a stepping call needs: `(apply_tick, tile, seq)`.
    #[must_use]
    pub fn key(&self) -> (u64, u16, u64) {
        (self.apply_tick, self.tile, self.seq)
    }

    /// Appends the canonical encoding: `seq`, `apply_tick`, kind number, tile, `x`, `y`,
    /// element number and the raw amount.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut w = Writer::new(out);
        w.u64(self.seq);
        w.u64(self.apply_tick);
        w.u32(self.kind.number());
        w.u16(self.tile);
        w.u32(self.x);
        w.u32(self.y);
        w.u8(element_number(self.element));
        w.i32(self.amount.to_raw());
    }

    /// Reads the canonical encoding. Never panics on bad input.
    ///
    /// # Errors
    /// If the input is cut short, the kind or element is unknown, or the amount is negative.
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, PerturbationError> {
        let enc = PerturbationError::Encoding;
        let seq = r.u64().map_err(enc)?;
        let apply_tick = r.u64().map_err(enc)?;
        let kind = PerturbationKind::from_number(r.u32().map_err(enc)?)?;
        let tile = r.u16().map_err(enc)?;
        let (x, y) = (r.u32().map_err(enc)?, r.u32().map_err(enc)?);
        let element = match r.u8().map_err(enc)? {
            1 => Element::Carbon,
            2 => Element::Nitrogen,
            3 => Element::Phosphorus,
            n => return Err(PerturbationError::UnknownElement(n)),
        };
        let amount = Fx::from_raw(r.i32().map_err(enc)?);
        if amount < Fx::ZERO {
            return Err(PerturbationError::NegativeAmount);
        }
        Ok(Self {
            seq,
            apply_tick,
            kind,
            tile,
            x,
            y,
            element,
            amount,
        })
    }

    /// Checks the target against `tiles` tiles: the tile exists, the cell is on the patch
    /// and the amount is not negative.
    ///
    /// # Errors
    /// The first of those that does not hold.
    pub fn check_target(&self, tiles: u32) -> Result<(), PerturbationError> {
        if u32::from(self.tile) >= tiles {
            return Err(PerturbationError::TileOutOfRange { tile: self.tile });
        }
        if self.x >= SIDE || self.y >= SIDE {
            return Err(PerturbationError::CellOutOfRange {
                x: self.x,
                y: self.y,
            });
        }
        if self.amount < Fx::ZERO {
            return Err(PerturbationError::NegativeAmount);
        }
        Ok(())
    }

    /// The pool value after the perturbation, if it fits `Fx`.
    fn raised(&self, tile: &Tile) -> Result<Fx, PerturbationError> {
        let pool = tile
            .patch
            .get(Pool::Inorganic, self.element, self.x, self.y)
            .ok_or(PerturbationError::CellOutOfRange {
                x: self.x,
                y: self.y,
            })?;
        pool.checked_add(self.amount)
            .ok_or(PerturbationError::PoolOverflow)
    }

    /// Whether the perturbation could be applied to `tile` now: the cell is on the patch
    /// and the pool would not overflow. Changes nothing.
    ///
    /// # Errors
    /// As [`Perturbation::check_target`] (for the cell and amount) and
    /// [`PerturbationError::PoolOverflow`].
    pub fn check_fits(&self, tile: &Tile) -> Result<(), PerturbationError> {
        if self.amount < Fx::ZERO {
            return Err(PerturbationError::NegativeAmount);
        }
        self.raised(tile).map(|_| ())
    }

    /// Adds the amount to the tile's pool. Nothing changes on error.
    ///
    /// # Errors
    /// As [`Perturbation::check_fits`].
    // shortcut: the amount is not booked against the exogenous reservoir because the ledger
    // is not part of the world state yet; route it through `Ledger::inject` once the
    // reservoirs join `WorldState`.
    pub fn apply(&self, tile: &mut Tile) -> Result<(), PerturbationError> {
        self.check_fits(tile)?;
        let raised = self.raised(tile)?;
        tile.patch
            .set(Pool::Inorganic, self.element, self.x, self.y, raised)
            .ok_or(PerturbationError::CellOutOfRange {
                x: self.x,
                y: self.y,
            })
    }
}
