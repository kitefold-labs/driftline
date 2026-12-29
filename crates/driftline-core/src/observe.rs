//! What a stepping call reports as it runs: births, applied perturbations and epoch
//! starts, as plain integer records with no telemetry types (design doc section 4.5).
//! These are for observers only. They are not hashed or stored, except through the
//! [`EventDigest`] of each Macro Tick.

use crate::canon::Writer;
use crate::lifecycle::BirthRecord;
use crate::perturbation::{Perturbation, PerturbationKind};

/// A perturbation that was applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppliedPerturbation {
    /// The tick it was applied in.
    pub tick: u64,
    /// What it did.
    pub kind: PerturbationKind,
    /// The tile it hit.
    pub tile: u16,
}

/// An epoch began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpochStart {
    /// The tick it starts at; 0 for the first epoch.
    pub tick: u64,
    /// The epoch's id.
    pub epoch_id: u64,
}

/// Receives what happens during a run. Every method does nothing by default, so an
/// observer implements only what it needs. All calls come in the order the events happen.
pub trait Observer {
    /// A birth was committed in `tick`.
    fn birth(&mut self, _tick: u64, _record: &BirthRecord<'_>) {}
    /// A perturbation was applied; `full` is the whole perturbation.
    fn perturbation(&mut self, _applied: AppliedPerturbation, _full: &Perturbation) {}
    /// An epoch started.
    fn epoch(&mut self, _start: EpochStart) {}
}

/// The observer that ignores everything.
impl Observer for () {}

/// A running BLAKE3 over the canonical bytes of the births and applied perturbations of
/// one Macro Tick, in the order they happened.
#[derive(Debug, Default)]
pub struct EventDigest(blake3::Hasher);

impl EventDigest {
    /// An empty digest.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a birth: tag 0, the tick, the tile, the genotypes involved, the species founded,
    /// whether the child is its genotype's only living organism, and if so the genome hash.
    pub fn birth(&mut self, tick: u64, record: &BirthRecord<'_>) {
        let mut bytes = Vec::with_capacity(64);
        let mut w = Writer::new(&mut bytes);
        w.u8(0);
        w.u64(tick);
        w.u16(record.tile);
        w.u32(record.parent.0);
        for id in [record.parent_b.map(|g| g.0), record.founded.map(|s| s.0)] {
            w.u8(u8::from(id.is_some()));
            w.u32(id.unwrap_or(0));
        }
        w.u32(record.child.0);
        w.u8(u8::from(record.born.is_some()));
        if let Some(born) = &record.born {
            bytes.extend_from_slice(born.hash);
        }
        self.0.update(&bytes);
    }

    /// Adds an applied perturbation: tag 1 and its canonical encoding.
    pub fn perturbation(&mut self, p: &Perturbation) {
        let mut bytes = vec![1];
        p.encode(&mut bytes);
        self.0.update(&bytes);
    }

    /// The digest so far; the digest then starts again empty.
    pub fn take(&mut self) -> [u8; 32] {
        let digest = self.0.finalize().into();
        self.0.reset();
        digest
    }
}

/// Feeds every event to `digest` and then to `inner`, so a Macro Tick's events digest is
/// built from the same calls the caller's own observer sees.
#[derive(Debug)]
pub struct Recording<'a, O> {
    /// The digest of the current Macro Tick.
    pub digest: &'a mut EventDigest,
    /// The observer that also gets every event.
    pub inner: &'a mut O,
}

impl<O: Observer> Observer for Recording<'_, O> {
    fn birth(&mut self, tick: u64, record: &BirthRecord<'_>) {
        self.digest.birth(tick, record);
        self.inner.birth(tick, record);
    }

    fn perturbation(&mut self, applied: AppliedPerturbation, full: &Perturbation) {
        self.digest.perturbation(full);
        self.inner.perturbation(applied, full);
    }

    fn epoch(&mut self, start: EpochStart) {
        self.inner.epoch(start);
    }
}
