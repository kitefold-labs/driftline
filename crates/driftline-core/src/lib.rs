//! Deterministic simulation kernel for Driftline.
//!
//! Pure Rust with no rendering or network dependencies. Floats, hash collections
//! and `usize` are denied by lint here; see `clippy.toml` in this crate.

pub mod index;
pub mod rules;

/// 32-bit hot-path value: per-cell and per-organism quantities.
pub type Fx = fixed::types::I16F16;

/// 64-bit value with the same 16 fractional bits: sums, reservoirs and ledgers.
pub type Wide = fixed::types::I48F16;

pub fn deliberate_violation(a: f32) -> f32 {
    a * 2.0
}
