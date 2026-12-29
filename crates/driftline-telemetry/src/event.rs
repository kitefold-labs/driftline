//! Simulation events (design doc section 4.6). Integer fields only, so an event log is
//! identical on every platform.

use driftline_core::GenotypeId;

/// Something that happened in a run, with the tick it happened in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimEvent {
    /// A genotype entered the tree. One the tree was seeded with has no parents.
    GenotypeCreated {
        /// Tick of the birth, or the world's tick when the tree was seeded with it.
        tick: u64,
        /// Tile of the birth.
        tile: u16,
        /// The new genotype.
        genotype: GenotypeId,
        /// BLAKE3 of its genome.
        hash: [u8; 32],
        /// First parent.
        parent_a: Option<GenotypeId>,
        /// Second parent; always `None` while reproduction is asexual.
        parent_b: Option<GenotypeId>,
        /// The genotype's species.
        species: u32,
    },
    /// A genotype's last organism died.
    GenotypeExtinct {
        /// Tick of the last death.
        tick: u64,
        /// The genotype.
        genotype: GenotypeId,
    },
    /// A genotype started a new species: for each species in the table when telemetry starts,
    /// at that tick, then for each birth whose record says it founded one.
    SpeciesFounded {
        /// Tick of founding.
        tick: u64,
        /// The new species.
        species: u32,
        /// The species of the founder's first parent; `None` for a species of the seeded table.
        parent_species: Option<u32>,
        /// Its first genotype.
        founder: GenotypeId,
    },
    /// An organism arose from non-living matter.
    Abiogenesis {
        /// Tick it happened.
        tick: u64,
        /// Tile it happened on.
        tile: u16,
        /// The organism's genotype.
        genotype: GenotypeId,
    },
    /// An external perturbation was applied.
    Perturbation {
        /// Tick it was applied.
        tick: u64,
        /// Kind number, as the perturbation's wire form gives it.
        kind: u32,
        /// Tile it hit.
        tile: u16,
    },
    /// A new epoch of rules began.
    EpochTransition {
        /// Tick of the transition.
        tick: u64,
        /// The new epoch.
        epoch_id: u64,
    },
}
