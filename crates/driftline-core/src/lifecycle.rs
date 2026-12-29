//! Division and the serial birth commit (design doc sections 4.1 and 4.3).
//!
//! [`resolve`] is the division step of the resolve phase. It reads the actions the sense
//! phase recorded and the organisms as they were before the tick, and writes
//! [`PendingBirth`] rows to a separate buffer; nothing live changes. [`commit_births`] is
//! one tile's share of the serial commit: it applies the rows, and is the only place an
//! `EntityId` is assigned or the genotype table is updated.

use crate::Fx;
use crate::genome::Genome;
use crate::genotypes::{GenotypeId, GenotypeTable, SpeciesId};
use crate::index::idx;
use crate::mutation::{expressed_repair_genes, mutate};
use crate::organisms::{Organism, Organisms};
use crate::rng::Key;
use crate::rules::Rules;
use crate::sense::Actions;
use crate::tick::TickContext;

/// Salt of a parent's mutation draws in the tick it divides. [`mutate`] names new genes
/// with the salts after it, so the top half of the salt space belongs to mutation.
pub const MUTATION_SALT: u32 = 1 << 31;

/// A division that [`resolve`] accepted and [`commit_births`] has not applied yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingBirth {
    /// Index of the parent in its tile's [`Organisms`]; valid until the next commit.
    pub parent: u32,
    /// The parent's id, so the serial commit can tell a stale index from a live one.
    pub parent_id: u64,
    /// The child: the parent's position and heading, its share of each store, born this
    /// tick. Until the serial commit, `id` is 0 and `genotype` is the parent's.
    pub child: Organism,
    /// The child's genome if replication changed it, `None` if it equals the parent's.
    pub genome: Option<Genome>,
}

/// A genotype that a birth brought to life, borrowed from the table for one observer call.
#[derive(Debug, Clone, Copy)]
pub struct NewGenotype<'a> {
    /// BLAKE3 of the genome.
    pub hash: &'a [u8; 32],
    /// The genome. Copy it to keep it past the call.
    pub genome: &'a Genome,
    /// The child's species, so an observer needs no table access to know it.
    pub species: SpeciesId,
}

/// One applied birth, as [`commit_births_with`] reports it.
#[derive(Debug, Clone, Copy)]
pub struct BirthRecord<'a> {
    /// Index of the tile in `TileId` order.
    pub tile: u16,
    /// The parent's genotype.
    pub parent: GenotypeId,
    /// A second parent's genotype; always `None` while reproduction is asexual.
    pub parent_b: Option<GenotypeId>,
    /// The child's genotype.
    pub child: GenotypeId,
    /// The child's genotype; `Some` exactly when the child is its only living organism: the
    /// genome is new to the table, or had died out and came back.
    pub born: Option<NewGenotype<'a>>,
    /// The species this birth founded. When `Some`, `born` is `Some` and its `species` is
    /// the same value.
    pub founded: Option<SpeciesId>,
}

/// A whole-unit rules threshold as an `Fx`.
fn threshold(whole: i64) -> Fx {
    i32::try_from(whole)
        .ok()
        .and_then(Fx::checked_from_int)
        .expect("division thresholds fit Fx in validated rules")
}

/// The division step of the resolve phase for one tile: replaces `births` with one row per
/// organism that asked to divide and may, in index order, which is `EntityId` order.
///
/// - **Eligibility:** energy of at least `division.min_energy`, and carbon, nitrogen and
///   phosphorus each of at least `division.min_store`, as they were before the tick.
/// - **Room:** the tile holds at most `limits.max_organisms_per_tile` organisms, and no
///   more than `organisms` has capacity for. When room runs out, the parents with the
///   lowest ids have divided and the rest are refused.
/// - **Split:** the child takes half of the energy and of each store, by raw value and
///   rounded toward zero, so that the parent's remainder plus the child's share is exactly
///   what the parent held.
/// - **Genome:** [`mutate`] with the parent's id and [`MUTATION_SALT`], because the child
///   has no id yet, at the tile's `radiation_flux`.
///
/// Only `actions`, `organisms` and the shared read-only `ctx` are read. Allocates only for
/// births: one genome each.
///
/// # Panics
/// If `actions` was not recorded for `organisms`, an organism's genotype is not in the
/// table, `radiation_flux` is negative, or the rules were not validated.
pub fn resolve(
    actions: &Actions,
    organisms: &Organisms,
    radiation_flux: Fx,
    ctx: &TickContext<'_>,
    births: &mut Vec<PendingBirth>,
) {
    births.clear();
    let divide = actions.divide();
    assert!(
        divide.len() == idx(organisms.len()),
        "actions were not recorded for these organisms"
    );
    let rules = ctx.rules;
    let min_energy = threshold(rules.division.min_energy);
    let min_store = threshold(rules.division.min_store);
    let max = rules.limits.max_organisms_per_tile;
    let max = u32::try_from(max.clamp(0, i64::from(organisms.capacity())))
        .expect("clamped to a u32 capacity");
    // Saturates on purpose: a tile already above the rules maximum has no room, and room
    // is a count of divisions allowed, not conserved matter.
    let mut room = max.saturating_sub(organisms.len());

    for index in (0..organisms.len()).filter(|i| divide[idx(*i)]) {
        if room == 0 {
            break;
        }
        let parent = organisms.get(index);
        if parent.energy < min_energy
            || [parent.c, parent.n, parent.p]
                .iter()
                .any(|s| *s < min_store)
        {
            continue;
        }
        let genome = &ctx
            .genotypes
            .get(GenotypeId(parent.genotype))
            .expect("an organism's genotype is in the table")
            .genome;
        let key = Key::entity(ctx.world_seed, ctx.tick, parent.id, MUTATION_SALT);
        births.push(pending_birth(
            index,
            &parent,
            genome,
            &key,
            ctx.tick,
            rules,
            radiation_flux,
        ));
        room -= 1;
    }
}

/// One division of `parent`, which is at `index` in its tile: the child takes half of the
/// energy and of each store, by raw value and rounded toward zero, and its genome is
/// `genome` mutated with `key` at `radiation_flux`. [`resolve`] and the shadow control
/// both build their births here, so a division is the same operation in a live run and in
/// its neutral control.
///
/// # Panics
/// If `radiation_flux` is negative, or `rules` was not validated.
pub(crate) fn pending_birth(
    index: u32,
    parent: &Organism,
    genome: &Genome,
    key: &Key,
    tick: u64,
    rules: &Rules,
    radiation_flux: Fx,
) -> PendingBirth {
    let child_genome = mutate(
        genome,
        key,
        &rules.mutation,
        radiation_flux,
        expressed_repair_genes(genome),
    );
    let half = |v: Fx| Fx::from_raw(v.to_raw() / 2);
    PendingBirth {
        parent: index,
        parent_id: parent.id,
        child: Organism {
            id: 0,
            birth_tick: tick,
            energy: half(parent.energy),
            c: half(parent.c),
            n: half(parent.n),
            p: half(parent.p),
            ..*parent
        },
        genome: (child_genome != *genome).then_some(child_genome),
    }
}

/// One tile's share of the serial commit: applies `births`, in order, and empties it.
///
/// For each row the parent gives up the child's share of its stores, and the child gets
/// the next `EntityId` from `next_entity_id` and its genotype: a changed genome is interned,
/// an unchanged one adds to the parent's live count, so a genotype is recorded only when
/// replication changed the genome. A new genotype takes the parent's species unless it is
/// too far from that species' representative ([`GenotypeTable::intern_child`]). The
/// children are then merged into `organisms`. `rules` must be the rules the births were
/// resolved with.
///
/// Call it for each tile in `TileId` order, with nothing else running: ids then depend only
/// on tile order and parent order. `next_entity_id` must be above every id in use, which
/// makes the merge an append.
///
/// # Panics
/// If a row's parent is no longer at its index, the children would not fit,
/// `next_entity_id` is not above every id in use, or `rules` was not validated. These
/// checks run before anything changes, so a panic leaves `organisms` and `genotypes` as
/// they were.
pub fn commit_births(
    organisms: &mut Organisms,
    births: &mut Vec<PendingBirth>,
    genotypes: &mut GenotypeTable,
    rules: &Rules,
    next_entity_id: &mut u64,
) {
    commit_births_with(
        organisms,
        births,
        genotypes,
        rules,
        next_entity_id,
        0,
        &mut |_| {},
    );
}

/// [`commit_births`] for the tile at index `tile`, calling `observe` with one
/// [`BirthRecord`] per birth, in order, right after the child's genotype is recorded.
///
/// The record borrows the table, so an observer copies what it keeps. Nothing is allocated.
///
/// # Panics
/// As [`commit_births`] does.
pub fn commit_births_with(
    organisms: &mut Organisms,
    births: &mut Vec<PendingBirth>,
    genotypes: &mut GenotypeTable,
    rules: &Rules,
    next_entity_id: &mut u64,
    tile: u16,
    observe: &mut impl FnMut(&BirthRecord<'_>),
) {
    let tau = rules.speciation.tau();
    let len = organisms.len();
    assert!(
        births
            .iter()
            .all(|b| b.parent < len && organisms.get(b.parent).id == b.parent_id),
        "births are stale: a parent moved since resolve"
    );
    assert!(
        births.len() <= idx(organisms.capacity() - len),
        "organism capacity exceeded"
    );
    assert!(
        organisms
            .ids()
            .last()
            .is_none_or(|last| *next_entity_id > *last),
        "next entity id is in use"
    );
    // shortcut: allocates one Vec per tile and tick that has births, keep a buffer on the
    // tile if profiling shows it.
    let children: Vec<Organism> = births
        .drain(..)
        .map(|birth| {
            let parent = organisms.get(birth.parent);
            let child = birth.child;
            organisms.set_stores(
                birth.parent,
                parent.energy - child.energy,
                parent.c - child.c,
                parent.n - child.n,
                parent.p - child.p,
            );
            let parent_genotype = GenotypeId(parent.genotype);
            let (genotype, founded) = if let Some(genome) = birth.genome {
                genotypes.intern_child(genome, parent_genotype, tau)
            } else {
                genotypes.retain(parent_genotype);
                (parent_genotype, None)
            };
            observe(&BirthRecord {
                tile,
                parent: parent_genotype,
                parent_b: None,
                child: genotype,
                born: genotypes
                    .get(genotype)
                    .filter(|g| g.live_count == 1)
                    .map(|g| NewGenotype {
                        hash: &g.hash,
                        genome: &g.genome,
                        species: g.species,
                    }),
                founded,
            });
            let id = *next_entity_id;
            *next_entity_id += 1;
            Organism {
                id,
                genotype: genotype.0,
                ..child
            }
        })
        .collect();
    organisms.commit(&[], &children);
}

#[cfg(test)]
mod tests;
