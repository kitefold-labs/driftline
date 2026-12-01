//! Neural activation: a piecewise-linear clamp (hard tanh), as the design requires.

use crate::fx::Fx;

/// Returns `x` clamped to -1..=1.
#[must_use]
pub fn activation(x: Fx) -> Fx {
    x.clamp(-Fx::ONE, Fx::ONE)
}
