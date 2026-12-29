//! Genetic distance, mating, crossover and species (design doc section 4.3).

#![allow(
    clippy::many_single_char_names,
    reason = "two-genome cases are named a, b, c like the design doc"
)]

use driftline_core::canon::{Reader, Writer};
use driftline_core::index::idx;
use driftline_core::rng::{DefaultGen, Draws, Key};
use driftline_core::rules::Rules;
use driftline_core::{
    CROSSOVER_SALT, CanonError, Condition, Fx, Gene, GeneKind, Genome, GenotypeId, GenotypeTable,
    HomologyId, Organism, Side, SpeciesId, Tile, World, WorldState, crossover, genetic_distance,
    mate,
};
use std::collections::BTreeMap;

fn rules(tau: i64, take: i64) -> Rules {
    format!(
        "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 400\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
     [division]\nmin_energy = 8\nmin_store = 2\n\
     [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
     deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n\
     [speciation]\ntau_speciation = {tau}\nunshared_take_ppm = {take}\n",
    )
    .parse()
    .expect("valid rules")
}

/// A gene of kind `Armor` with the given id and parameters.
fn gene(id: u64, params: u64) -> Gene {
    Gene::new(HomologyId(id), GeneKind::Armor, Condition::Always, params).expect("valid gene")
}

fn genome(ids: &[u64]) -> Genome {
    Genome::new(ids.iter().map(|id| gene(*id, 0)).collect()).expect("unique ids")
}

/// A random genome over ids below 24, so two of them share some genes.
fn random_genome(seed: u64, salt: u32) -> Genome {
    let mut draws = Draws::new::<DefaultGen>(&Key::world(seed, 0, salt));
    let mut genes = BTreeMap::new();
    for _ in 0..draws.below(20) {
        let id = u64::from(draws.below(24));
        let kind = GeneKind::ALL[idx(draws.below(15))];
        let condition = Condition::ALL[idx(draws.below(4))];
        let params = draws.next_u64() & ((1 << 48) - 1);
        genes.insert(
            id,
            Gene::new(HomologyId(id), kind, condition, params).expect("valid gene"),
        );
    }
    Genome::new(genes.into_values().collect()).expect("unique ids")
}

fn find_gene(p: &Genome, id: HomologyId) -> Option<&Gene> {
    p.genes().iter().find(|x| x.homology_id == id)
}

fn raw(d: Fx) -> i32 {
    d.to_raw()
}

// --- distance -------------------------------------------------------------------------

#[test]
fn distance_is_zero_for_equal_genomes_and_for_two_empty_ones() {
    let g = genome(&[1, 2, 3]);
    assert_eq!(genetic_distance(&g, &g.clone()), Fx::ZERO);
    assert_eq!(genetic_distance(&genome(&[]), &genome(&[])), Fx::ZERO);
}

#[test]
fn distance_has_exact_raw_values() {
    // Disjoint, and empty against non-empty: every gene is unshared.
    assert_eq!(genetic_distance(&genome(&[1, 2]), &genome(&[3])), Fx::ONE);
    assert_eq!(genetic_distance(&genome(&[]), &genome(&[3])), Fx::ONE);
    // One shared gene differing in one payload bit: 1/64 of a unit.
    let a = Genome::new(vec![gene(1, 0)]).unwrap();
    let b = Genome::new(vec![gene(1, 1)]).unwrap();
    assert_eq!(raw(genetic_distance(&a, &b)), 65_536 / 64);
    // Same gene, kind differs in 3 bits (Armor = 4, Adhesion = 10).
    let c = Genome::new(vec![
        Gene::new(HomologyId(1), GeneKind::Adhesion, Condition::Always, 0).unwrap(),
    ])
    .unwrap();
    assert_eq!(raw(genetic_distance(&a, &c)), 3 * 65_536 / 64);
    // One shared gene with one bit apart and one unshared gene: 1/2 plus 1/64.
    let d = Genome::new(vec![gene(1, 1), gene(2, 0)]).unwrap();
    assert_eq!(raw(genetic_distance(&a, &d)), 32_768 + 1_024);
    // Every parameter bit differing is 48 of the 64 payload bits.
    let x = Genome::new(vec![gene(1, 0)]).unwrap();
    let y = Genome::new(vec![
        Gene::new(
            HomologyId(1),
            GeneKind::Armor,
            Condition::Always,
            (1 << 48) - 1,
        )
        .unwrap(),
    ])
    .unwrap();
    assert_eq!(raw(genetic_distance(&x, &y)), 48 * 65_536 / 64);
}

#[test]
fn appending_k_unshared_genes_to_n_shared_ones_gives_k_over_n_plus_k() {
    for n in [1_u64, 4, 17] {
        for k in [1_u64, 3, 20] {
            let base: Vec<u64> = (0..n).collect();
            let longer: Vec<u64> = (0..n + k).collect();
            let d = genetic_distance(&genome(&base), &genome(&longer));
            assert_eq!(u64::from(d.to_raw().unsigned_abs()), k * 65_536 / (n + k));
        }
    }
}

#[test]
fn distance_is_symmetric_zero_on_self_and_at_most_two() {
    for seed in 0..200 {
        let (a, b) = (random_genome(seed, 1), random_genome(seed, 2));
        assert_eq!(genetic_distance(&a, &b), genetic_distance(&b, &a), "{seed}");
        assert_eq!(genetic_distance(&a, &a), Fx::ZERO, "{seed}");
        assert!(genetic_distance(&a, &b) <= Fx::from_int(2), "{seed}");
    }
}

// --- mate -----------------------------------------------------------------------------

#[test]
fn mating_needs_a_distance_strictly_below_tau() {
    let a = genome(&[1, 2, 3]);
    let b = genome(&[1, 2, 3, 4]);
    let d = genetic_distance(&a, &b);
    assert_eq!(raw(d), 16_384);
    assert!(mate(&a, &b, Fx::from_raw(raw(d) + 1)).is_ok());
    let err = mate(&a, &b, d).unwrap_err();
    assert_eq!((err.distance, err.tau), (d, d));
    assert!(mate(&a, &b, Fx::from_raw(raw(d) - 1)).is_err());
    assert!(err.to_string().contains("16384"));
    // Equal genomes are 0 apart, which is not below a threshold of 0.
    assert!(mate(&a, &a, Fx::ZERO).is_err());
    assert!(mate(&a, &a, Fx::from_raw(1)).is_ok());
}

// --- crossover ------------------------------------------------------------------------

fn key(seed: u64) -> Key {
    Key::world(seed, 0, CROSSOVER_SALT)
}

#[test]
fn crossover_output_is_sorted_valid_and_takes_genes_from_the_right_parents() {
    for take in [0, 500_000, 1_000_000] {
        let rules = rules(16_384, take);
        for seed in 0..100 {
            let (a, b) = (random_genome(seed, 1), random_genome(seed, 2));
            for fitter in [Side::A, Side::B] {
                let child = crossover(&a, &b, fitter, &key(seed), &rules);
                // Valid and sorted: the constructor accepts it unchanged.
                assert_eq!(Genome::new(child.genes().to_vec()).unwrap(), child);
                assert!(
                    child
                        .genes()
                        .windows(2)
                        .all(|w| w[0].homology_id < w[1].homology_id)
                );
                let (own, other) = if fitter == Side::A {
                    (&a, &b)
                } else {
                    (&b, &a)
                };
                for g in child.genes() {
                    let find = |p| find_gene(p, g.homology_id);
                    match (find(&a), find(&b)) {
                        (Some(x), Some(y)) => assert!(g == x || g == y),
                        _ => assert_eq!(
                            find(own),
                            Some(g),
                            "unshared genes come from the fitter parent"
                        ),
                    }
                }
                // Every shared gene is kept, and the other parent's unshared genes are not.
                for g in own.genes() {
                    let shared = other.genes().iter().any(|x| x.homology_id == g.homology_id);
                    let kept = child.genes().iter().any(|x| x.homology_id == g.homology_id);
                    assert!(!shared || kept);
                    match take {
                        0 => assert!(shared || !kept),
                        1_000_000 => assert!(kept),
                        _ => {}
                    }
                }
                // Deterministic for a fixed key.
                assert_eq!(child, crossover(&a, &b, fitter, &key(seed), &rules));
            }
        }
    }
}

#[test]
fn crossover_of_empty_and_disjoint_genomes() {
    let rules = rules(16_384, 1_000_000);
    let empty = genome(&[]);
    assert_eq!(crossover(&empty, &empty, Side::A, &key(1), &rules), empty);
    let (a, b) = (genome(&[1, 2]), genome(&[3, 4]));
    assert_eq!(crossover(&a, &b, Side::A, &key(1), &rules), a);
    assert_eq!(crossover(&a, &b, Side::B, &key(1), &rules), b);
    assert_eq!(crossover(&a, &empty, Side::B, &key(1), &rules), empty);
}

#[test]
fn crossover_picks_either_copy_of_a_shared_gene() {
    let rules = rules(16_384, 0);
    let (a, b) = (
        Genome::new(vec![gene(1, 1)]).unwrap(),
        Genome::new(vec![gene(1, 2)]).unwrap(),
    );
    let picks: Vec<u64> = (0..64)
        .map(|s| crossover(&a, &b, Side::A, &key(s), &rules).genes()[0].params())
        .collect();
    assert!(picks.contains(&1) && picks.contains(&2));
}

#[test]
fn crossover_salt_is_outside_the_mutation_half() {
    const { assert!(CROSSOVER_SALT < driftline_core::lifecycle::MUTATION_SALT) };
}

// --- species in the table -------------------------------------------------------------

#[test]
fn a_child_founds_a_species_only_strictly_beyond_tau() {
    // base has 3 genes, the child adds one: distance 1/4 = 16384 exactly.
    for (tau, founded) in [(16_384, false), (16_383, true), (16_385, false)] {
        let tau = Fx::from_raw(tau);
        let mut t = GenotypeTable::new();
        let parent = t.intern(genome(&[1, 2, 3]), tau);
        let (child, new) = t.intern_child(genome(&[1, 2, 3, 4]), parent, tau);
        assert_eq!(new.is_some(), founded, "tau {tau:?}");
        assert_eq!(t.get(child).unwrap().species, SpeciesId(u32::from(founded)));
        assert_eq!(t.species_count(), 1 + u32::from(founded));
    }
}

#[test]
fn a_chain_of_children_crosses_tau_against_the_representative() {
    let tau = Fx::from_raw(16_384);
    let mut t = GenotypeTable::new();
    let a = t.intern(genome(&[1, 2, 3]), tau);
    let (b, founded) = t.intern_child(genome(&[1, 2, 3, 4]), a, tau);
    assert_eq!(founded, None);
    // c is 1/5 from its parent b but 2/5 from the representative a.
    let (c, founded) = t.intern_child(genome(&[1, 2, 3, 4, 5]), b, tau);
    assert_eq!(founded, Some(SpeciesId(1)));
    assert_eq!(t.get(c).unwrap().species, SpeciesId(1));
    assert_eq!(t.representative(SpeciesId(1)), Some(c));
    // A child of c is measured against c, now the representative of species 1.
    let (d, founded) = t.intern_child(genome(&[1, 2, 3, 4, 5, 6]), c, tau);
    assert_eq!(founded, None);
    assert_eq!(t.get(d).unwrap().species, SpeciesId(1));
    assert_eq!(t.get(b).unwrap().species, SpeciesId(0));
}

#[test]
fn a_parentless_genome_joins_the_lowest_species_within_tau() {
    let tau = Fx::from_raw(40_000);
    let mut t = GenotypeTable::new();
    let a = t.intern(genome(&[1, 2, 3]), tau);
    let b = t.intern(genome(&[4, 5, 6]), tau);
    assert_eq!(t.get(a).unwrap().species, SpeciesId(0));
    assert_eq!(t.get(b).unwrap().species, SpeciesId(1));
    // Half of its genes are shared with each representative: within tau of both.
    let z = t.intern(genome(&[1, 2, 3, 4, 5, 6]), tau);
    assert_eq!(t.get(z).unwrap().species, SpeciesId(0));
    assert_eq!(t.species_count(), 2);
    assert_eq!(t.representative(SpeciesId(2)), None);
}

#[test]
fn a_hash_hit_changes_no_species_or_representative() {
    let tau = Fx::from_raw(0);
    let mut t = GenotypeTable::new();
    let a = t.intern(genome(&[1, 2, 3]), tau);
    let (b, founded) = t.intern_child(genome(&[1, 2, 3, 4]), a, tau);
    assert_eq!(founded, Some(SpeciesId(1)));
    // The same genome again, by either path, from any parent.
    assert_eq!(t.intern_child(genome(&[1, 2, 3, 4]), a, tau), (b, None));
    assert_eq!(t.intern_child(genome(&[1, 2, 3, 4]), b, tau), (b, None));
    assert_eq!(t.intern(genome(&[1, 2, 3, 4]), tau), b);
    assert_eq!(t.species_count(), 2);
    assert_eq!(t.get(b).unwrap().species, SpeciesId(1));
    assert_eq!(t.count(b), 4);
}

#[test]
#[should_panic(expected = "unknown parent genotype")]
fn an_unknown_parent_panics() {
    GenotypeTable::new().intern_child(genome(&[1]), GenotypeId(0), Fx::ZERO);
}

/// A representative released to 0 keeps its entry, genome and role.
#[test]
fn a_released_representative_still_anchors_its_species_and_revives_under_its_id() {
    let tau = Fx::from_raw(17_000);
    let mut t = GenotypeTable::new();
    let rep_genome = genome(&[1, 2, 3]);
    let r = t.intern(rep_genome.clone(), tau);
    let (s, _) = t.intern_child(genome(&[1, 2, 3, 4]), r, tau);
    assert_eq!(t.get(s).unwrap().species, SpeciesId(0));
    t.release(r);
    assert_eq!(t.count(r), 0);
    assert_eq!(t.representative(SpeciesId(0)), Some(r));

    // Within tau of the representative (and not of anything else that matters): same species.
    let near = Genome::new(vec![gene(1, 1), gene(2, 0), gene(3, 0), gene(4, 0)]).unwrap();
    assert_eq!(raw(genetic_distance(&near, &rep_genome)), 16_384 + 341);
    let (n, founded) = t.intern_child(near, s, tau);
    assert_eq!((t.get(n).unwrap().species, founded), (SpeciesId(0), None));
    // Beyond tau of the representative: a new species.
    let (f, founded) = t.intern_child(genome(&[1, 2, 3, 4, 5, 6]), s, tau);
    assert_eq!(founded, Some(SpeciesId(1)));
    assert_eq!(t.get(f).unwrap().species, SpeciesId(1));

    // The representative's own genome again: same id and species, count 1, nothing founded.
    let before = t.species_count();
    assert_eq!(t.intern_child(rep_genome.clone(), s, tau), (r, None));
    assert_eq!(t.count(r), 1);
    assert_eq!(t.get(r).unwrap().species, SpeciesId(0));
    assert_eq!(t.species_count(), before);
}

// --- state format ---------------------------------------------------------------------

/// Bytes of a table with `entries` as `(live count, species, genome)` and the given
/// representatives.
fn table_bytes(entries: &[(u32, u32, &Genome)], reps: &[u32]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut w = Writer::new(&mut out);
    w.u32(u32::try_from(entries.len()).expect("few entries"));
    for (live, species, g) in entries {
        w.u32(*live);
        w.u32(*species);
        w.bytes(&g.encode());
    }
    w.u32(u32::try_from(reps.len()).expect("few species"));
    for r in reps {
        w.u32(*r);
    }
    out
}

fn decode_table(bytes: &[u8]) -> Result<GenotypeTable, CanonError> {
    let mut r = Reader::new(bytes);
    GenotypeTable::decode(&mut r)
}

#[test]
fn species_that_do_not_add_up_are_rejected_and_extinct_ones_are_not() {
    let (a, b) = (genome(&[1]), genome(&[2]));
    // Two species, a representative each, one of them extinct.
    let ok = table_bytes(&[(0, 0, &a), (3, 1, &b)], &[0, 1]);
    let t = decode_table(&ok).unwrap();
    assert_eq!((t.species_count(), t.count(GenotypeId(0))), (2, 0));
    // A representative that is not an entry.
    let bad = table_bytes(&[(0, 0, &a)], &[1]);
    assert_eq!(decode_table(&bad).unwrap_err(), CanonError::Species);
    // A representative of another species.
    let bad = table_bytes(&[(0, 0, &a), (0, 1, &b)], &[1, 0]);
    assert_eq!(decode_table(&bad).unwrap_err(), CanonError::Species);
    // An entry whose species is not below the species count (not dense).
    let bad = table_bytes(&[(0, 0, &a), (0, 2, &b)], &[0]);
    assert_eq!(decode_table(&bad).unwrap_err(), CanonError::Species);
    // A species with no representative: entries but no species at all.
    let bad = table_bytes(&[(0, 0, &a)], &[]);
    assert_eq!(decode_table(&bad).unwrap_err(), CanonError::Species);
    // Two species list the same representative.
    let bad = table_bytes(&[(0, 0, &a)], &[0, 0]);
    assert_eq!(decode_table(&bad).unwrap_err(), CanonError::Species);
    // A forged species count and a cut-short list.
    let mut bad = ok.clone();
    let at = bad.len() - 12;
    bad[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode_table(&bad).unwrap_err(), CanonError::Truncated);
    assert_eq!(
        decode_table(&ok[..ok.len() - 1]).unwrap_err(),
        CanonError::Truncated
    );
}

/// A world state whose only organism carries genotype 1, with genotype 0 the released
/// representative of species 0.
fn state_with_released_representative() -> WorldState {
    let tau = Fx::from_raw(17_000);
    let mut genotypes = GenotypeTable::new();
    let r = genotypes.intern(genome(&[1, 2, 3]), tau);
    let (s, _) = genotypes.intern_child(genome(&[1, 2, 3, 4]), r, tau);
    genotypes.release(r);
    let mut tile = Tile::with_capacity(8);
    let row = Organism {
        id: 0,
        genotype: s.0,
        ..Organism::default()
    };
    tile.organisms.commit(&[], &[row]);
    WorldState {
        tick: 5,
        seed: 1,
        next_entity_id: 1,
        genotypes,
        tiles: vec![tile],
    }
}

#[test]
fn a_state_with_a_released_representative_round_trips_and_keeps_interning_alike() {
    let original = state_with_released_representative();
    let mut bytes = Vec::new();
    original.encode(&mut bytes);
    let mut decoded = WorldState::decode(&bytes, 4, 8).unwrap();
    let mut again = Vec::new();
    decoded.encode(&mut again);
    assert_eq!(again, bytes);
    assert_eq!(decoded.state_hash(), original.state_hash());
    assert_eq!(decoded.genotypes.count(GenotypeId(0)), 0);

    // The same mutated child gets the same id and species in both tables.
    let mut original = original;
    let tau = Fx::from_raw(17_000);
    for g in [genome(&[1, 2, 3, 4, 5, 6]), genome(&[1, 2, 3, 9])] {
        let from = |t: &mut GenotypeTable| {
            let (id, founded) = t.intern_child(g.clone(), GenotypeId(1), tau);
            (id, t.get(id).unwrap().species, founded)
        };
        assert_eq!(from(&mut original.genotypes), from(&mut decoded.genotypes));
    }
}

// --- birth records --------------------------------------------------------------------

#[test]
fn birth_records_carry_the_species_and_say_when_one_was_founded() {
    for tau in [0, 16_384] {
        let mut world = World::new(11, &rules(tau, 500_000), 2, 40).unwrap();
        let founders = world.state().genotypes.species_count();
        let mut known = founders;
        let (mut news, mut founded_count) = (Vec::new(), 0);
        world.step_observed(8, &mut |_, r| {
            assert_eq!(r.parent_b, None);
            let Some(born) = r.born else {
                assert_eq!(r.founded, None);
                return;
            };
            news.push((r.child, born.species));
            if born.species.0 == known {
                assert_eq!(r.founded, Some(born.species));
                known += 1;
                founded_count += 1;
            } else {
                assert!(born.species.0 < known);
                assert_eq!(r.founded, None);
            }
        });
        let table = &world.state().genotypes;
        assert_eq!(known, table.species_count());
        assert_ne!(news.len(), 0);
        let news_len = u32::try_from(news.len()).unwrap();
        for (child, species) in news {
            assert_eq!(table.get(child).unwrap().species, species);
        }
        assert_eq!(founded_count, table.species_count() - founders);
        if tau == 0 {
            // Every new genotype is beyond a threshold of 0 from its representative.
            assert_eq!(founded_count, news_len);
        }
    }
}
