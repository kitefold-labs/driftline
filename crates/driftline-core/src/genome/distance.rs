//! Genetic distance, mating and crossover (design doc section 4.3).
//!
//! All three read two genomes with one linear merge over their sorted homology ids. A gene
//! is *shared* if both genomes hold its id, *unshared* otherwise.
//!
//! - **Distance** is `unshared / (shared + unshared)` plus the mean, over shared genes, of
//!   `popcount(payload_a ^ payload_b) / 64`. The payload is a gene's kind, condition and
//!   parameters, so it is a Hamming distance on 64 bits. The result is in `[0, 2]`, is
//!   symmetric, is 0 for equal genomes, and is computed in integers: each term is floored to
//!   Q16.16 raw bits on its own. Two empty genomes are 0 apart.
//! - **Mating** needs a distance strictly below the threshold `tau`.
//! - **Crossover** takes either parent's copy of a shared gene by a fair coin, and an
//!   unshared gene only from the fitter parent, each kept with `unshared_take_ppm`.

use crate::Fx;
use crate::gene::Gene;
use crate::genome::Genome;
use crate::rng::{DefaultGen, Draws, Key};
use crate::rules::{PPM, Rules};
use std::error::Error;
use std::fmt;

/// Salt for the draws of one crossover. Mutation's draws use the top half of the salt space
/// (see `MUTATION_SALT`), so this one cannot collide with them.
pub const CROSSOVER_SALT: u32 = 1 << 30;

/// Which parent of a crossover is the fitter one. The caller decides; the kernel does not
/// compute fitness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The first genome.
    A,
    /// The second genome.
    B,
}

/// What one homology id holds in the two genomes.
enum Pair<'a> {
    Both(&'a Gene, &'a Gene),
    OnlyA(&'a Gene),
    OnlyB(&'a Gene),
}

/// The merge of two sorted genomes, in ascending id order.
fn merge<'a>(a: &'a Genome, b: &'a Genome) -> impl Iterator<Item = Pair<'a>> {
    let mut a = a.genes().iter().peekable();
    let mut b = b.genes().iter().peekable();
    std::iter::from_fn(move || match (a.peek(), b.peek()) {
        (None, None) => None,
        (Some(_), None) => a.next().map(Pair::OnlyA),
        (None, Some(_)) => b.next().map(Pair::OnlyB),
        (Some(x), Some(y)) => match x.homology_id.cmp(&y.homology_id) {
            std::cmp::Ordering::Less => a.next().map(Pair::OnlyA),
            std::cmp::Ordering::Greater => b.next().map(Pair::OnlyB),
            std::cmp::Ordering::Equal => a.next().zip(b.next()).map(|(x, y)| Pair::Both(x, y)),
        },
    })
}

/// The payload word of a gene: kind, condition and parameters.
fn payload(g: &Gene) -> u64 {
    let bytes = g.encode();
    u64::from_le_bytes(core::array::from_fn(|i| bytes[8 + i]))
}

/// The genetic distance between two genomes, in `[0, 2]` (see the module docs).
///
/// Allocates nothing and costs one pass over both genomes.
///
/// # Panics
/// Never in practice: the result is at most 2, which fits `Fx`.
// shortcut: Hamming distance is a crude metric for gene parameters, replace it when a
// measured species-count problem appears or section 4.3 defines a kind-aware metric.
#[must_use]
pub fn genetic_distance(a: &Genome, b: &Genome) -> Fx {
    let (mut shared, mut unshared, mut bits) = (0_u64, 0_u64, 0_u64);
    for pair in merge(a, b) {
        match pair {
            Pair::Both(x, y) => {
                shared += 1;
                bits += u64::from((payload(x) ^ payload(y)).count_ones());
            }
            Pair::OnlyA(_) | Pair::OnlyB(_) => unshared += 1,
        }
    }
    let total = shared + unshared;
    if total == 0 {
        return Fx::ZERO;
    }
    let one = u64::from(Fx::ONE.to_raw().unsigned_abs());
    let fraction = unshared * one / total;
    let param = if shared == 0 {
        0
    } else {
        bits * one / (64 * shared)
    };
    Fx::from_raw(i32::try_from(fraction + param).expect("a distance of at most 2 fits Fx"))
}

/// Why two genomes cannot mate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MateError {
    /// Their genetic distance.
    pub distance: Fx,
    /// The threshold it did not stay below.
    pub tau: Fx,
}

impl fmt::Display for MateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "genetic distance {} is not below the threshold {} (raw Fx bits)",
            self.distance.to_raw(),
            self.tau.to_raw()
        )
    }
}

impl Error for MateError {}

/// Whether `a` and `b` may mate: their distance must be strictly below `tau`.
///
/// # Errors
/// [`MateError`] at a distance of `tau` or more.
pub fn mate(a: &Genome, b: &Genome, tau: Fx) -> Result<(), MateError> {
    let distance = genetic_distance(a, b);
    if distance < tau {
        Ok(())
    } else {
        Err(MateError { distance, tau })
    }
}

/// The child genome of `a` and `b`, aligned by homology id (see the module docs). `fitter`
/// names the parent whose unshared genes are candidates. All randomness comes from `key`,
/// which the caller builds with [`CROSSOVER_SALT`], so the result is a pure function of the
/// arguments. The output is sorted and has unique ids.
///
/// # Panics
/// If `rules.speciation.unshared_take_ppm` is outside `0..=PPM`, which validation prevents.
#[must_use]
pub fn crossover(a: &Genome, b: &Genome, fitter: Side, key: &Key, rules: &Rules) -> Genome {
    let take = u32::try_from(rules.speciation.unshared_take_ppm).expect("validated ppm");
    let mut draws = Draws::new::<DefaultGen>(key);
    let mut genes = Vec::new();
    for pair in merge(a, b) {
        match pair {
            Pair::Both(x, y) => genes.push(if draws.chance(1, 2) { *x } else { *y }),
            Pair::OnlyA(g) if fitter == Side::A && draws.chance(take, PPM) => genes.push(*g),
            Pair::OnlyB(g) if fitter == Side::B && draws.chance(take, PPM) => genes.push(*g),
            Pair::OnlyA(_) | Pair::OnlyB(_) => {}
        }
    }
    Genome::new(genes).expect("a merge of sorted genomes is sorted with unique ids")
}
