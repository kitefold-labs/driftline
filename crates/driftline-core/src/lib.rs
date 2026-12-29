//! Deterministic simulation kernel for Driftline.
//!
//! No rendering or network dependencies; the one dependency that is not Rust is zstd, for
//! checkpoints. Floats, hash collections and `usize` are denied by lint here; see
//! `clippy.toml` in this crate.

pub mod activation;
pub mod canon;
pub mod chain;
pub mod controller;
pub mod epoch;
pub mod fx;
pub mod gene;
pub mod genome;
pub mod genotypes;
pub mod grid;
pub mod index;
pub mod ledger;
pub mod lifecycle;
pub mod micro;
pub mod mutation;
pub mod observe;
pub mod organisms;
pub mod perturbation;
pub mod replay;
pub mod rng;
pub mod rules;
pub mod sense;
pub mod shadow;
pub mod table;
pub mod tick;
pub mod wide;
pub mod world;

pub use activation::activation;
pub use canon::CanonError;
pub use chain::{HashRecord, MACRO_TICK, chain_root, rules_hash};
pub use controller::{Controller, ControllerState};
pub use epoch::Epoch;
pub use fx::Fx;
pub use gene::{Condition, Gene, GeneError, GeneKind, HomologyId};
pub use genome::{
    CROSSOVER_SALT, Genome, GenomeError, MateError, Side, crossover, genetic_distance, mate,
};
pub use genotypes::{Genotype, GenotypeId, GenotypeTable, SpeciesId};
pub use grid::SpatialGrid;
pub use ledger::{Flux, Ledger, Reservoir, Reservoirs};
pub use lifecycle::{
    BirthRecord, NewGenotype, PendingBirth, commit_births, commit_births_with, resolve,
};
pub use micro::MicroPatch;
pub use mutation::mutate;
pub use observe::{AppliedPerturbation, EpochStart, EventDigest, Observer};
pub use organisms::{Organism, Organisms};
pub use perturbation::{Perturbation, PerturbationError, PerturbationKind};
pub use sense::{Actions, sense_and_decide};
pub use shadow::{
    DeathRecord, SHADOW_SALT, ShadowControl, ShadowError, ShadowOutcome, ShadowRow, ShadowSink,
    ShadowTier,
};
pub use table::Table;
pub use tick::{TickContext, Tile, serial_commit, serial_commit_with, tick};
pub use wide::Wide;
pub use world::{World, WorldError, WorldState};
