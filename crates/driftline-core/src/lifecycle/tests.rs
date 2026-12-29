use super::*;
use crate::controller::node;
use crate::gene::{Condition, Gene, HomologyId};
use crate::rules::Rules;
use crate::tick::{Tile, tick};

/// Raw units per whole unit.
const UNIT: i32 = 65_536;
const SEED: u64 = 0xD1_71DE;
const TICK: u64 = 9;

/// Genotype 0 has no genes, so it asks to divide every tick.
const DIVIDER: u32 = 0;
/// Genotype 1 has a bias that keeps its divide output below zero.
const SITTER: u32 = 1;

fn rules(max_per_tile: u32, min_energy: u32, min_store: u32, ppm: u32) -> Rules {
    format!(
        "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = {max_per_tile}\n\
         [chemistry]\ndiffusion_rate = 0\ndecomposition_rate = 0\ne_c = 4\n\
         [division]\nmin_energy = {min_energy}\nmin_store = {min_store}\n\
         [mutation]\npoint_ppm = {ppm}\nweight_ppm = {ppm}\nduplication_ppm = {ppm}\n\
         deletion_ppm = {ppm}\nconnection_ppm = {ppm}\ncondition_ppm = {ppm}\nmax_ppm = 1000000\n[speciation]\ntau_speciation = 16384\nunshared_take_ppm = 500000\n"
    )
    .parse()
    .unwrap()
}

/// An organism with raw stores `[energy, c, n, p]`, and a position and heading of its own.
fn org(id: u64, genotype: u32, stores: [i32; 4]) -> Organism {
    let [energy, c, n, p] = stores.map(Fx::from_raw);
    let spread = i32::try_from(id).unwrap() * UNIT;
    Organism {
        id,
        genotype,
        birth_tick: 1,
        x: Fx::from_raw(spread + 3),
        y: Fx::from_raw(100 * UNIT - spread),
        heading: u16::try_from(id).unwrap() + 7,
        energy,
        c,
        n,
        p,
    }
}

/// Stores well above any threshold these tests set.
const RICH: [i32; 4] = [1_000 * UNIT, 400 * UNIT, 400 * UNIT, 400 * UNIT];

struct World {
    tile: Tile,
    genotypes: GenotypeTable,
    rules: Rules,
    next_entity_id: u64,
}

impl World {
    /// A tile holding `rows`, with a live count for each.
    fn new(capacity: u32, rules: Rules, rows: &[Organism]) -> Self {
        let sitter = Gene::node_bias(HomologyId(1), Condition::Always, node::DIVIDE, -512);
        let genomes = [
            Genome::new(vec![]).unwrap(),
            Genome::new(vec![sitter]).unwrap(),
        ];
        let tau = rules.speciation.tau();
        let mut genotypes = GenotypeTable::new();
        for genome in &genomes {
            let id = genotypes.intern(genome.clone(), tau);
            genotypes.release(id);
        }
        for row in rows {
            genotypes.intern(genomes[idx(row.genotype)].clone(), tau);
        }
        let mut tile = Tile::with_capacity(capacity);
        tile.organisms.commit(&[], rows);
        let next_entity_id = rows.iter().map(|o| o.id + 1).max().unwrap_or(0);
        Self {
            tile,
            genotypes,
            rules,
            next_entity_id,
        }
    }

    fn ctx(&self) -> TickContext<'_> {
        TickContext {
            genotypes: &self.genotypes,
            rules: &self.rules,
            world_seed: SEED,
            tick: TICK,
        }
    }

    /// Sense and resolve; returns the parents' indices.
    fn resolve(&mut self) -> Vec<u32> {
        let ctx = TickContext {
            genotypes: &self.genotypes,
            rules: &self.rules,
            world_seed: SEED,
            tick: TICK,
        };
        tick(&mut self.tile, &ctx)
            .iter()
            .map(|b| b.parent)
            .collect()
    }

    fn commit(&mut self) {
        commit_births(
            &mut self.tile.organisms,
            &mut self.tile.births,
            &mut self.genotypes,
            &self.rules,
            &mut self.next_entity_id,
        );
    }

    fn rows(&self) -> Vec<Organism> {
        (0..self.tile.organisms.len())
            .map(|i| self.tile.organisms.get(i))
            .collect()
    }
}

fn raw(o: &Organism) -> [i64; 4] {
    [o.energy, o.c, o.n, o.p].map(|v| i64::from(v.to_raw()))
}

#[test]
fn parent_plus_child_equal_the_parent_before_division() {
    // Odd raw values, zero, one and the largest value: none may lose or gain a unit.
    let stores = [
        [1, 3, 5, 7],
        [0, 0, 0, 0],
        [i32::MAX; 4],
        [65_535, 65_537, 2, 1],
        [i32::MAX - 1, 9, 131_071, 0],
    ];
    let rows: Vec<Organism> = (0..)
        .zip(stores)
        .map(|(id, s)| org(id, DIVIDER, s))
        .collect();
    let mut w = World::new(16, rules(16, 0, 0, 0), &rows);
    assert_eq!(w.resolve(), [0, 1, 2, 3, 4]);
    for (birth, before) in w.tile.births.iter().zip(&rows) {
        // The child's share is half the raw value, rounded toward zero.
        assert_eq!(raw(&birth.child), raw(before).map(|v| v / 2));
    }
    w.commit();
    let after = w.rows();
    assert_eq!(after.len(), 10);
    for (i, before) in rows.iter().enumerate() {
        let (parent, child) = (after[i], after[i + 5]);
        assert_eq!(parent.id, before.id);
        let sum: [i64; 4] = std::array::from_fn(|k| raw(&parent)[k] + raw(&child)[k]);
        assert_eq!(sum, raw(before), "organism {i}");
        // The parent keeps the remainder, so it never holds less than the child.
        assert!(raw(&parent).iter().zip(raw(&child)).all(|(p, c)| *p >= c));
    }
}

#[test]
fn child_copies_the_parents_place_and_is_born_this_tick() {
    let parent = org(4, DIVIDER, RICH);
    let mut w = World::new(4, rules(4, 0, 0, 0), &[parent]);
    w.resolve();
    let [birth] = &w.tile.births[..] else {
        panic!("one birth expected");
    };
    assert_eq!(birth.parent, 0);
    assert_eq!(
        birth.child,
        Organism {
            id: 0,
            birth_tick: TICK,
            energy: Fx::from_raw(RICH[0] / 2),
            c: Fx::from_raw(RICH[1] / 2),
            n: Fx::from_raw(RICH[2] / 2),
            p: Fx::from_raw(RICH[3] / 2),
            ..parent
        }
    );
}

#[test]
fn only_organisms_that_asked_and_meet_every_threshold_divide() {
    // Thresholds: 8 units of energy, 2 units of each store.
    let (energy, store) = (8 * UNIT, 2 * UNIT);
    let rows = [
        org(0, DIVIDER, [energy, store, store, store]),
        org(1, DIVIDER, [energy - 1, store, store, store]),
        org(2, DIVIDER, [energy, store - 1, store, store]),
        org(3, DIVIDER, [energy, store, store - 1, store]),
        org(4, DIVIDER, [energy, store, store, store - 1]),
        org(5, SITTER, RICH),
        org(6, DIVIDER, RICH),
    ];
    let mut w = World::new(16, rules(16, 8, 2, 0), &rows);
    assert_eq!(w.resolve(), [0, 6]);
}

#[test]
fn a_full_tile_divides_the_lowest_ids_first() {
    // Ids 0 and 1 cannot divide, so the two free places go to ids 2 and 3.
    let mut rows = vec![org(0, SITTER, RICH), org(1, DIVIDER, [0; 4])];
    rows.extend((2..6).map(|id| org(id, DIVIDER, RICH)));
    let mut w = World::new(16, rules(8, 8, 2, 0), &rows);
    assert_eq!(w.resolve(), [2, 3]);
    w.commit();
    assert_eq!(w.tile.organisms.len(), 8);
    // The tile is now full: nobody divides, and nothing panics.
    assert_eq!(w.resolve(), [0_u32; 0]);
    w.commit();
    assert_eq!(w.tile.organisms.len(), 8);
}

#[test]
fn room_is_also_bounded_by_the_storage_capacity() {
    let rows: Vec<Organism> = (0..6).map(|id| org(id, DIVIDER, RICH)).collect();
    let mut w = World::new(7, rules(100, 8, 2, 0), &rows);
    assert_eq!(w.resolve(), [0]);
    w.commit();
    assert_eq!(w.tile.organisms.len(), 7);
}

#[test]
fn a_tile_above_the_rules_maximum_refuses_every_division() {
    let rows: Vec<Organism> = (0..6).map(|id| org(id, DIVIDER, RICH)).collect();
    let mut w = World::new(16, rules(3, 8, 2, 0), &rows);
    assert_eq!(w.resolve(), [0_u32; 0]);
}

#[test]
fn resolve_replaces_the_buffer() {
    let mut w = World::new(4, rules(4, 8, 2, 0), &[org(0, DIVIDER, RICH)]);
    w.resolve();
    w.resolve();
    assert_eq!(w.tile.births.len(), 1);
}

#[test]
fn child_genome_is_the_parents_mutated_under_the_parents_key() {
    let rows = [org(3, SITTER, RICH), org(5, DIVIDER, RICH)];
    let mut w = World::new(8, rules(8, 8, 2, 1_000_000), &rows);
    w.tile.radiation_flux = Fx::from_int(2);
    assert_eq!(w.resolve(), [1]);
    let parent_genome = &w.genotypes.get(GenotypeId(DIVIDER)).unwrap().genome;
    let key = Key::entity(SEED, TICK, 5, MUTATION_SALT);
    let want = mutate(parent_genome, &key, &w.rules.mutation, Fx::from_int(2), 0);
    assert_ne!(want, *parent_genome);
    assert_eq!(w.tile.births[0].genome, Some(want));
}

#[test]
fn an_unchanged_genome_is_not_carried() {
    // No mutation by rate, and none by flux.
    for (ppm, flux) in [(0, Fx::ONE), (1_000_000, Fx::ZERO)] {
        let mut w = World::new(8, rules(8, 8, 2, ppm), &[org(0, DIVIDER, RICH)]);
        w.tile.radiation_flux = flux;
        assert_eq!(w.resolve(), [0]);
        assert_eq!(w.tile.births[0].genome, None);
    }
}

#[test]
#[should_panic(expected = "actions were not recorded for these organisms")]
fn actions_for_other_organisms_panic() {
    let mut w = World::new(8, rules(8, 8, 2, 0), &[org(0, DIVIDER, RICH)]);
    w.resolve();
    let other = World::new(8, rules(8, 8, 2, 0), &[]);
    let ctx = w.ctx();
    resolve(
        &w.tile.actions,
        &other.tile.organisms,
        Fx::ONE,
        &ctx,
        &mut Vec::new(),
    );
}

#[test]
fn a_stale_buffer_panics_before_anything_changes() {
    let rows: Vec<Organism> = (0..3).map(|id| org(id, DIVIDER, RICH)).collect();
    let mut w = World::new(8, rules(8, 8, 2, 0), &rows);
    w.resolve();
    // Id 1 dies after resolve: the second row's index now names id 2, and the third
    // row's index names nobody.
    w.tile.organisms.commit(&[1], &[]);
    let before = w.rows();
    let genotypes = w.genotypes.len();
    let live = w.genotypes.get(GenotypeId(DIVIDER)).unwrap().live_count;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.commit()));
    let message = *result.unwrap_err().downcast::<&str>().unwrap();
    assert_eq!(message, "births are stale: a parent moved since resolve");
    assert_eq!(w.rows(), before);
    assert_eq!(w.genotypes.len(), genotypes);
    assert_eq!(
        w.genotypes.get(GenotypeId(DIVIDER)).unwrap().live_count,
        live
    );
}

#[test]
#[should_panic(expected = "next entity id is in use")]
fn a_counter_at_an_id_in_use_panics() {
    let mut w = World::new(8, rules(8, 8, 2, 0), &[org(4, DIVIDER, RICH)]);
    w.next_entity_id = 4;
    w.resolve();
    w.commit();
}

#[test]
fn commit_assigns_ascending_ids_from_the_counter_and_appends() {
    let rows = [
        org(2, DIVIDER, RICH),
        org(5, SITTER, RICH),
        org(9, DIVIDER, RICH),
    ];
    let mut w = World::new(8, rules(8, 8, 2, 0), &rows);
    w.next_entity_id = 40;
    w.resolve();
    w.commit();
    assert_eq!(w.tile.organisms.ids(), [2, 5, 9, 40, 41]);
    assert_eq!(w.next_entity_id, 42);
    assert_eq!(w.tile.births, []);
    // Children follow their parents' order: 40 is the child of id 2, 41 of id 9.
    let after = w.rows();
    assert_eq!((after[3].heading, after[4].heading), (9, 16));
}

#[test]
fn an_unchanged_genome_adds_to_the_parents_genotype_and_records_none() {
    let rows: Vec<Organism> = (0..4).map(|id| org(id, DIVIDER, RICH)).collect();
    let mut w = World::new(16, rules(16, 8, 2, 0), &rows);
    w.resolve();
    w.commit();
    assert_eq!(w.genotypes.len(), 2);
    assert_eq!(w.genotypes.count(GenotypeId(DIVIDER)), 8);
    assert!(w.rows().iter().all(|o| o.genotype == DIVIDER));
}

#[test]
fn a_changed_genome_is_interned_and_live_counts_stay_exact() {
    let rows: Vec<Organism> = (0..6).map(|id| org(id, DIVIDER, RICH)).collect();
    let mut w = World::new(64, rules(64, 1, 1, 400_000), &rows);
    for _ in 0..3 {
        w.resolve();
        // What each child must get: a new entry for a changed genome, else the parent's.
        let want: Vec<[u8; 32]> = w
            .tile
            .births
            .iter()
            .map(|b| {
                let parent = w.tile.organisms.get(b.parent).genotype;
                let parent = w.genotypes.get(GenotypeId(parent)).unwrap();
                b.genome.as_ref().map_or(parent.hash, Genome::hash)
            })
            .collect();
        let before = w.tile.organisms.len();
        w.commit();
        let got: Vec<[u8; 32]> = (before..w.tile.organisms.len())
            .map(|i| {
                let genotype = GenotypeId(w.tile.organisms.get(i).genotype);
                w.genotypes.get(genotype).unwrap().hash
            })
            .collect();
        assert_eq!(got, want);
    }
    assert!(w.genotypes.len() > 2, "some genome changed");
    // Every genotype's live count is the number of organisms that carry it.
    let rows = w.rows();
    for (id, genotype) in w.genotypes.iter() {
        let carriers = rows.iter().filter(|o| o.genotype == id.0).count();
        assert_eq!(idx(genotype.live_count), carriers, "{id:?}");
    }
    let live: u32 = w.genotypes.iter().map(|(_, g)| g.live_count).sum();
    assert_eq!(live, w.tile.organisms.len());
}

#[test]
fn retain_adds_a_live_organism_without_a_new_entry() {
    let mut table = GenotypeTable::new();
    let id = table.intern(Genome::new(vec![]).unwrap(), Fx::from_raw(1 << 14));
    table.retain(id);
    assert_eq!((table.len(), table.count(id)), (1, 2));
}

#[test]
#[should_panic(expected = "unknown genotype id")]
fn retain_of_an_unknown_genotype_panics() {
    GenotypeTable::new().retain(GenotypeId(0));
}

#[test]
fn a_genotype_that_died_out_is_reported_again_when_it_comes_back() {
    let rows: Vec<Organism> = (0..2).map(|id| org(id, DIVIDER, RICH)).collect();
    let mut w = World::new(8, rules(8, 8, 2, 0), &rows);
    assert_eq!(
        w.genotypes.count(GenotypeId(SITTER)),
        0,
        "in the table, extinct"
    );
    assert_eq!(w.resolve(), [0, 1]);
    let sitter = w.genotypes.get(GenotypeId(SITTER)).unwrap().genome.clone();
    for birth in &mut w.tile.births {
        birth.genome = Some(sitter.clone());
    }
    let mut reported = Vec::new();
    commit_births_with(
        &mut w.tile.organisms,
        &mut w.tile.births,
        &mut w.genotypes,
        &w.rules,
        &mut w.next_entity_id,
        0,
        &mut |r| reported.push((r.child.0, r.born.map(|b| *b.hash))),
    );
    // Only the first child brings it back; the second joins a living genotype.
    assert_eq!(reported, [(SITTER, Some(sitter.hash())), (SITTER, None)]);
}
