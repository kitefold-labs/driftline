//! Conversions from the observer records of `driftline-core` (what a durable run or a
//! replay reports) to simulation events.
//!
//! This is the only place that knows both sides: core defines plain integer records and
//! has no telemetry types, and `driftline-durability` depends on neither.

use driftline_core::{AppliedPerturbation, EpochStart};

use crate::SimEvent;

impl From<AppliedPerturbation> for SimEvent {
    /// The kind is its wire number, as the event's `kind` field says.
    fn from(applied: AppliedPerturbation) -> Self {
        Self::Perturbation {
            tick: applied.tick,
            kind: applied.kind.number(),
            tile: applied.tile,
        }
    }
}

impl From<EpochStart> for SimEvent {
    fn from(start: EpochStart) -> Self {
        Self::EpochTransition {
            tick: start.tick,
            epoch_id: start.epoch_id,
        }
    }
}
