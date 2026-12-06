//! Deterministic simulation kernel for Driftline.
//!
//! Pure Rust with no rendering or network dependencies. Floats, hash collections
//! and `usize` are denied by lint here; see `clippy.toml` in this crate.

pub mod activation;
pub mod controller;
pub mod fx;
pub mod gene;
pub mod genome;
pub mod genotypes;
pub mod grid;
pub mod index;
pub mod ledger;
pub mod micro;
pub mod organisms;
pub mod rng;
pub mod rules;
pub mod sense;
pub mod table;
pub mod wide;

pub use activation::activation;
pub use controller::{Controller, ControllerState};
pub use fx::Fx;
pub use gene::{Condition, Gene, GeneError, GeneKind, HomologyId};
pub use genome::{Genome, GenomeError};
pub use genotypes::{Genotype, GenotypeId, GenotypeTable};
pub use grid::SpatialGrid;
pub use ledger::{Flux, Ledger, Reservoir, Reservoirs};
pub use micro::MicroPatch;
pub use organisms::{Organism, Organisms};
pub use sense::{Actions, sense_and_decide};
pub use table::Table;
pub use wide::Wide;
