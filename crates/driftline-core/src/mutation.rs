//! Mutation at replication (design doc section 4.3): the six operators, and [`mutate`],
//! which rolls each of them once for one division.
//!
//! All randomness comes from the [`Key`] the caller passes, so the result is a pure function
//! of its arguments and cannot depend on thread scheduling.
//!
//! The operators work on a plain gene list and may leave it unsorted; [`mutate`] restores
//! the genome's order when it rebuilds the [`Genome`].

use crate::Fx;
use crate::controller::{INPUTS, MAX_NODES};
use crate::fx::FRAC_BITS;
use crate::gene::{Condition, Gene, GeneKind, HomologyId, PARAM_BITS};
use crate::genome::Genome;
use crate::index::idx;
use crate::rng::{DefaultGen, Draws, Key};
use crate::rules::{Mutation, PPM};

/// Largest change of one weight perturbation, in raw Q8.8 units: 32 is 1/8.
// shortcut: fixed here, move it to rules.toml when evolution runs show it needs tuning.
pub const MAX_WEIGHT_STEP: u32 = 32;

/// Bit offset of a connection gene's weight within its parameters.
const WEIGHT_SHIFT: u32 = 16;

/// The index of a uniformly chosen gene, or `None` if there are none. Takes no draw when
/// there are none.
fn pick(genes: &[Gene], draws: &mut Draws) -> Option<u32> {
    let count = u32::try_from(genes.len()).expect("gene count fits u32");
    (count > 0).then(|| draws.below(count))
}

/// Payload point mutation: flips one parameter bit of one gene. The gene keeps its
/// homology id, kind and condition. Does nothing to an empty list.
#[allow(
    clippy::missing_panics_doc,
    reason = "cannot panic: the flipped bit is one of the 48 parameter bits"
)]
pub fn point_mutation(genes: &mut [Gene], draws: &mut Draws) {
    let Some(index) = pick(genes, draws) else {
        return;
    };
    let gene = &mut genes[idx(index)];
    let bit = 1_u64 << draws.below(PARAM_BITS);
    *gene = Gene::new(
        gene.homology_id,
        gene.kind,
        gene.condition,
        gene.params() ^ bit,
    )
    .expect("a flipped parameter bit stays within the parameters");
}

/// Weight perturbation: moves the weight of one connection gene up or down by 1 to
/// [`MAX_WEIGHT_STEP`] raw units, clamped to the `i16` range. Nothing else in the gene
/// changes. Does nothing if there is no connection gene.
///
/// A weight already at the end of its range can stay where it is.
#[allow(
    clippy::missing_panics_doc,
    reason = "cannot panic: the gene is one of those counted, and the weight is 16 bits"
)]
pub fn weight_perturbation(genes: &mut [Gene], draws: &mut Draws) {
    let is_connection = |g: &&mut Gene| g.kind == GeneKind::Connection;
    let count = genes.iter_mut().filter(is_connection).count();
    let count = u32::try_from(count).expect("gene count fits u32");
    if count == 0 {
        return;
    }
    let nth = idx(draws.below(count));
    let gene = genes
        .iter_mut()
        .filter(is_connection)
        .nth(nth)
        .expect("below the number of connection genes");
    let (_, _, weight) = gene.connection_params().expect("a connection gene");
    let step = i16::try_from(1 + draws.below(MAX_WEIGHT_STEP)).expect("a small step");
    let step = if draws.chance(1, 2) { step } else { -step };
    // Clamped on purpose: a weight is a gene parameter, not conserved matter.
    let weight = u16::from_le_bytes(weight.saturating_add(step).to_le_bytes());
    // Only the weight's 16 bits are replaced, so the other parameter bits survive.
    let params = gene.params() & !(0xFFFF << WEIGHT_SHIFT) | u64::from(weight) << WEIGHT_SHIFT;
    *gene = Gene::new(gene.homology_id, gene.kind, gene.condition, params)
        .expect("a 16-bit weight stays within the parameters");
}

/// Gene duplication: appends a copy of one gene under the new homology id `id`, which must
/// not be in `genes` already. Does nothing to an empty list.
pub fn gene_duplication(genes: &mut Vec<Gene>, draws: &mut Draws, id: HomologyId) {
    let Some(index) = pick(genes, draws) else {
        return;
    };
    let mut copy = genes[idx(index)];
    copy.homology_id = id;
    genes.push(copy);
}

/// Gene deletion: removes one gene. Does nothing to an empty list.
pub fn gene_deletion(genes: &mut Vec<Gene>, draws: &mut Draws) {
    if let Some(index) = pick(genes, draws) {
        genes.remove(idx(index));
    }
}

/// New connection: appends an always-expressed connection gene with the homology id `id`,
/// which must not be in `genes` already. The source is any node, the target any node that
/// is not an input, and the weight any 16-bit value.
#[allow(
    clippy::missing_panics_doc,
    reason = "cannot panic: node ids are drawn below MAX_NODES"
)]
pub fn new_connection(genes: &mut Vec<Gene>, draws: &mut Draws, id: HomologyId) {
    let node = |n: u32| u8::try_from(n).expect("below MAX_NODES");
    let source = node(draws.below(u32::from(MAX_NODES)));
    let target = INPUTS + node(draws.below(u32::from(MAX_NODES - INPUTS)));
    let [low, high, ..] = draws.next_u32().to_le_bytes();
    let weight = i16::from_le_bytes([low, high]);
    genes.push(Gene::connection(
        id,
        Condition::Always,
        source,
        target,
        weight,
    ));
}

/// Expression-condition change: gives one gene a different condition, chosen uniformly
/// from the other three. Does nothing to an empty list.
#[allow(
    clippy::missing_panics_doc,
    reason = "cannot panic: three conditions differ from the gene's own"
)]
pub fn condition_change(genes: &mut [Gene], draws: &mut Draws) {
    let Some(index) = pick(genes, draws) else {
        return;
    };
    let gene = &mut genes[idx(index)];
    let others = u32::try_from(Condition::ALL.len() - 1).expect("a few conditions");
    let nth = idx(draws.below(others));
    gene.condition = Condition::ALL
        .into_iter()
        .filter(|c| *c != gene.condition)
        .nth(nth)
        .expect("below the number of other conditions");
}

/// The number of radiation-repair genes `genome` expresses. Only the `Always` condition
/// counts, as in the controller, until clusters exist.
#[allow(
    clippy::missing_panics_doc,
    reason = "cannot panic: a genome holds at most u32::MAX genes"
)]
#[must_use]
pub fn expressed_repair_genes(genome: &Genome) -> u32 {
    let count = genome
        .genes()
        .iter()
        .filter(|g| g.kind == GeneKind::RadiationRepair && g.condition == Condition::Always)
        .count();
    u32::try_from(count).expect("gene count fits u32")
}

/// The probability, in parts per million, that one operator fires in one division:
/// `rate_ppm * flux / (1 + repair_genes)`, rounded toward zero, then capped at `max_ppm`
/// and at [`PPM`].
///
/// # Panics
/// If `rate_ppm`, `max_ppm` or `flux` is negative. Validated rules have no negative rate.
#[must_use]
pub fn effective_ppm(rate_ppm: i64, max_ppm: i64, flux: Fx, repair_genes: u32) -> u32 {
    let rate = u32::try_from(rate_ppm.min(i64::from(u32::MAX))).expect("negative mutation rate");
    let cap = u32::try_from(max_ppm.min(i64::from(PPM))).expect("negative mutation rate cap");
    let flux = u32::try_from(flux.to_raw()).expect("negative radiation flux");
    // Two 32-bit factors, so the product fits u64. One division, so it rounds once.
    let scaled = u64::from(rate) * u64::from(flux) / ((u64::from(repair_genes) + 1) << FRAC_BITS);
    u32::try_from(scaled.min(u64::from(cap))).expect("capped at one million")
}

/// A homology id for a gene this replication creates: [`HomologyId::from_event`] at the
/// salt after `*salt`. An id some gene already has is skipped, by moving to the next salt.
fn fresh_id(genes: &[Gene], key: &Key, salt: &mut u32) -> HomologyId {
    loop {
        *salt += 1;
        let id = HomologyId::from_event(&Key {
            salt: *salt,
            ..*key
        });
        if genes.iter().all(|g| g.homology_id != id) {
            return id;
        }
    }
}

/// The child's genome for one division of an organism with `genome`.
///
/// Each operator is rolled once, in the order of the design doc's list, with the
/// probability [`effective_ppm`] gives its rate. With no hit the result equals `genome`;
/// a hit can also leave it equal (see [`weight_perturbation`]).
///
/// The draws come from `key`'s stream. The salts after `key.salt` name the homology ids
/// of new genes, so the caller must not use them for anything else. `repair_genes` is the
/// parent's [`expressed_repair_genes`].
///
/// # Panics
/// If a rate, the cap or `flux` is negative, or `key.salt` is too close to `u32::MAX` to
/// leave a salt for each new gene.
#[must_use]
pub fn mutate(genome: &Genome, key: &Key, rates: &Mutation, flux: Fx, repair_genes: u32) -> Genome {
    let ppm = |rate| effective_ppm(rate, rates.max_ppm, flux, repair_genes);
    let mut draws = Draws::new::<DefaultGen>(key);
    let mut genes = genome.genes().to_vec();
    let mut salt = key.salt;
    if draws.chance(ppm(rates.point_ppm), PPM) {
        point_mutation(&mut genes, &mut draws);
    }
    if draws.chance(ppm(rates.weight_ppm), PPM) {
        weight_perturbation(&mut genes, &mut draws);
    }
    if draws.chance(ppm(rates.duplication_ppm), PPM) {
        let id = fresh_id(&genes, key, &mut salt);
        gene_duplication(&mut genes, &mut draws, id);
    }
    if draws.chance(ppm(rates.deletion_ppm), PPM) {
        gene_deletion(&mut genes, &mut draws);
    }
    if draws.chance(ppm(rates.connection_ppm), PPM) {
        let id = fresh_id(&genes, key, &mut salt);
        new_connection(&mut genes, &mut draws, id);
    }
    if draws.chance(ppm(rates.condition_ppm), PPM) {
        condition_change(&mut genes, &mut draws);
    }
    Genome::new(genes).expect("every new id was checked against the genes")
}

#[cfg(test)]
mod tests;
