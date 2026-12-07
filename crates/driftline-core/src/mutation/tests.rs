use super::*;
use crate::rng::ChaCha8;

/// Keys each unit test runs its operator over.
const KEYS: u64 = 200;

fn draws(i: u64) -> Draws {
    Draws::new::<ChaCha8>(&Key::entity(7, 3, i, 0))
}

fn gene(id: u64, kind: GeneKind, params: u64) -> Gene {
    Gene::new(HomologyId(id), kind, Condition::Always, params).unwrap()
}

/// Four genes of mixed kinds. The connection's weight is 0, with a parameter bit set
/// above the weight, and the ids are not in creation order.
fn parent() -> Vec<Gene> {
    vec![
        gene(10, GeneKind::Uptake, 0xABCD),
        gene(20, GeneKind::Connection, 1 << 40 | 21 << 8 | 3),
        gene(30, GeneKind::NodeBias, 22),
        gene(40, GeneKind::Armor, 0),
    ]
}

/// The positions at which two equally long gene lists differ.
fn changed(before: &[Gene], after: &[Gene]) -> Vec<u32> {
    assert_eq!(before.len(), after.len());
    (0..)
        .zip(before.iter().zip(after))
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| i)
        .collect()
}

#[test]
fn point_mutation_flips_one_parameter_bit_and_keeps_the_homology_id() {
    let before = parent();
    let mut hit = [false; 4];
    for i in 0..KEYS {
        let mut after = before.clone();
        point_mutation(&mut after, &mut draws(i));
        let [at] = changed(&before, &after)[..] else {
            panic!("key {i}: not exactly one gene changed");
        };
        let (old, new) = (before[idx(at)], after[idx(at)]);
        assert_eq!(new.homology_id, old.homology_id);
        assert_eq!((new.kind, new.condition), (old.kind, old.condition));
        let flipped = old.params() ^ new.params();
        assert_eq!(flipped.count_ones(), 1, "key {i}");
        assert!(flipped < 1 << PARAM_BITS);
        hit[idx(at)] = true;
    }
    assert_eq!(hit, [true; 4], "every gene is reachable");
}

#[test]
fn weight_perturbation_moves_only_the_weight_of_a_connection() {
    let before = parent();
    let (mut up, mut down) = (false, false);
    for i in 0..KEYS {
        let mut after = before.clone();
        weight_perturbation(&mut after, &mut draws(i));
        assert_eq!(changed(&before, &after), [1], "key {i}");
        let (old, new) = (before[1], after[1]);
        assert_eq!(new.homology_id, old.homology_id);
        // Everything but the weight's 16 bits is as it was.
        let weight_bits = 0xFFFF << WEIGHT_SHIFT;
        assert_eq!(new.params() & !weight_bits, old.params() & !weight_bits);
        let (_, _, weight) = new.connection_params().unwrap();
        assert!(
            (1..=32).contains(&weight.unsigned_abs()),
            "key {i}: {weight}"
        );
        up |= weight > 0;
        down |= weight < 0;
    }
    assert!(up && down, "steps go both ways");
}

#[test]
fn weight_perturbation_clamps_at_the_end_of_the_range() {
    for (start, sign) in [(i16::MAX, 1), (i16::MIN, -1)] {
        let before = vec![Gene::connection(
            HomologyId(1),
            Condition::Always,
            2,
            20,
            start,
        )];
        let mut stayed = false;
        for i in 0..KEYS {
            let mut after = before.clone();
            weight_perturbation(&mut after, &mut draws(i));
            let (_, _, weight) = after[0].connection_params().unwrap();
            // A wrapped weight would land at the other end of the range.
            let moved = (i32::from(start) - i32::from(weight)) * sign;
            assert!(
                (0..=32).contains(&moved),
                "key {i}: {start} became {weight}"
            );
            stayed |= weight == start;
        }
        assert!(stayed, "a step past {start} is clamped to it");
    }
}

#[test]
fn weight_perturbation_needs_a_connection_gene() {
    let before = vec![gene(1, GeneKind::Uptake, 5), gene(2, GeneKind::NodeBias, 5)];
    let mut after = before.clone();
    let mut d = draws(0);
    weight_perturbation(&mut after, &mut d);
    assert_eq!(after, before);
    assert_eq!(d.used(), 0);
}

#[test]
fn gene_duplication_copies_one_gene_under_the_new_homology_id() {
    let before = parent();
    let mut copied = [false; 4];
    for i in 0..KEYS {
        let mut after = before.clone();
        gene_duplication(&mut after, &mut draws(i), HomologyId(99));
        assert_eq!(after[..4], before[..], "the originals are untouched");
        let [.., copy] = after[..] else {
            panic!("no genes");
        };
        assert_eq!(after.len(), 5);
        assert_eq!(copy.homology_id, HomologyId(99));
        let source = before
            .iter()
            .position(|g| {
                (g.kind, g.condition, g.params()) == (copy.kind, copy.condition, copy.params())
            })
            .expect("the copy matches an original");
        copied[source] = true;
    }
    assert_eq!(copied, [true; 4], "every gene is reachable");
}

#[test]
fn gene_deletion_removes_one_gene() {
    let before = parent();
    let mut removed = [false; 4];
    for i in 0..KEYS {
        let mut after = before.clone();
        gene_deletion(&mut after, &mut draws(i));
        assert_eq!(after.len(), 3);
        let gone = before
            .iter()
            .position(|g| !after.contains(g))
            .expect("one gene is gone");
        let mut rest = before.clone();
        rest.remove(gone);
        assert_eq!(after, rest, "the others keep their order");
        removed[gone] = true;
    }
    assert_eq!(removed, [true; 4], "every gene is reachable");
}

#[test]
fn new_connection_appends_a_connection_that_targets_no_input() {
    let before = parent();
    let (mut sources, mut targets) = (0_u64, 0_u64);
    for i in 0..KEYS * 4 {
        let mut after = before.clone();
        new_connection(&mut after, &mut draws(i), HomologyId(99));
        assert_eq!(after[..4], before[..], "the originals are untouched");
        assert_eq!(after.len(), 5);
        let new = after[4];
        assert_eq!(new.homology_id, HomologyId(99));
        assert_eq!(new.condition, Condition::Always);
        let (source, target, _) = new.connection_params().expect("a connection gene");
        assert!(source < MAX_NODES, "key {i}: source {source}");
        assert!((INPUTS..MAX_NODES).contains(&target), "key {i}: {target}");
        sources |= 1 << source;
        targets |= 1 << target;
    }
    // 800 draws reach every one of the 64 sources and 45 targets.
    assert_eq!(sources, u64::MAX);
    assert_eq!(targets, u64::MAX << INPUTS);
}

#[test]
fn condition_change_gives_one_gene_a_different_condition() {
    let before = parent();
    let mut seen = Vec::new();
    for i in 0..KEYS {
        let mut after = before.clone();
        condition_change(&mut after, &mut draws(i));
        let [at] = changed(&before, &after)[..] else {
            panic!("key {i}: not exactly one gene changed");
        };
        let (old, new) = (before[idx(at)], after[idx(at)]);
        assert_ne!(new.condition, old.condition);
        assert_eq!(
            (new.homology_id, new.kind, new.params()),
            (old.homology_id, old.kind, old.params())
        );
        if !seen.contains(&new.condition) {
            seen.push(new.condition);
        }
    }
    assert_eq!(seen.len(), 3, "every other condition is reachable");
}

#[test]
fn operators_leave_an_empty_gene_list_alone_and_take_no_draw() {
    let mut genes = Vec::new();
    let mut d = draws(0);
    point_mutation(&mut genes, &mut d);
    weight_perturbation(&mut genes, &mut d);
    gene_duplication(&mut genes, &mut d, HomologyId(1));
    gene_deletion(&mut genes, &mut d);
    condition_change(&mut genes, &mut d);
    assert_eq!(genes, []);
    assert_eq!(d.used(), 0);
}

#[test]
fn only_always_expressed_repair_genes_count() {
    let repair = |id, condition| Gene::new(HomologyId(id), GeneKind::RadiationRepair, condition, 0);
    let genome = Genome::new(vec![
        repair(1, Condition::Always).unwrap(),
        repair(2, Condition::Bonded).unwrap(),
        repair(3, Condition::Always).unwrap(),
        gene(4, GeneKind::Armor, 0),
    ])
    .unwrap();
    assert_eq!(expressed_repair_genes(&genome), 2);
}

#[test]
fn effective_rate_scales_with_flux_and_falls_with_repair_genes() {
    let (one, cap) = (Fx::ONE, i64::from(PPM));
    assert_eq!(effective_ppm(1_000, cap, one, 0), 1_000);
    assert_eq!(effective_ppm(1_000, cap, Fx::from_int(2), 0), 2_000);
    assert_eq!(
        effective_ppm(1_000, cap, Fx::from_raw(one.to_raw() / 2), 0),
        500
    );
    assert_eq!(effective_ppm(1_000, cap, Fx::ZERO, 0), 0);
    assert_eq!(effective_ppm(1_000, cap, one, 1), 500);
    // Rounded toward zero: 1000 / 3.
    assert_eq!(effective_ppm(1_000, cap, one, 2), 333);
}

#[test]
fn effective_rate_is_capped_by_the_rules_and_at_one_million() {
    let high = Fx::from_int(1_000);
    assert_eq!(effective_ppm(900_000, 250_000, Fx::ONE, 0), 250_000);
    assert_eq!(effective_ppm(900_000, i64::from(PPM), high, 0), PPM);
    // A cap above one million, which validated rules cannot hold, is still a probability.
    assert_eq!(effective_ppm(i64::MAX, i64::MAX, Fx::MAX, 0), PPM);
}

#[test]
#[should_panic(expected = "negative radiation flux")]
fn negative_flux_panics() {
    let _ = effective_ppm(1_000, 1_000, Fx::from_raw(-1), 0);
}

/// The six operators, in the order `mutate` rolls them.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Point,
    Weight,
    Duplication,
    Deletion,
    Connection,
    Condition,
}

const OPS: [Op; 6] = [
    Op::Point,
    Op::Weight,
    Op::Duplication,
    Op::Deletion,
    Op::Connection,
    Op::Condition,
];

/// Rates with every operator at `ppm` and no cap below one million.
fn all(ppm: i64) -> Mutation {
    Mutation {
        point_ppm: ppm,
        weight_ppm: ppm,
        duplication_ppm: ppm,
        deletion_ppm: ppm,
        connection_ppm: ppm,
        condition_ppm: ppm,
        max_ppm: i64::from(PPM),
    }
}

/// Rates with `op` at `ppm` and every other operator off.
fn only(op: Op, ppm: i64) -> Mutation {
    let mut rates = all(0);
    *match op {
        Op::Point => &mut rates.point_ppm,
        Op::Weight => &mut rates.weight_ppm,
        Op::Duplication => &mut rates.duplication_ppm,
        Op::Deletion => &mut rates.deletion_ppm,
        Op::Connection => &mut rates.connection_ppm,
        Op::Condition => &mut rates.condition_ppm,
    } = ppm;
    rates
}

/// Divisions per rate measurement.
const DIVISIONS: u32 = 20_000;

/// How many of `DIVISIONS` divisions of `parent()` changed the genome, with only `op` on.
/// Every operator changes that genome whenever it fires, so this counts its hits.
fn hits(op: Op, ppm: i64, flux: Fx, repair_genes: u32) -> u32 {
    let genome = Genome::new(parent()).unwrap();
    let rates = only(op, ppm);
    let mut hits = 0;
    for parent_id in 0..u64::from(DIVISIONS) {
        let key = Key::entity(0x5EED, 11, parent_id, 0);
        hits += u32::from(mutate(&genome, &key, &rates, flux, repair_genes) != genome);
    }
    hits
}

/// The rate test of one operator, over a fixed seed and `DIVISIONS` divisions.
///
/// At 100,000 ppm the expected count is 2,000 with a standard deviation of 42, at twice
/// that 4,000 and 57, and at half 1,000 and 31. Each tolerance is about six deviations.
fn check_rate(op: Op) {
    let one = Fx::ONE;
    assert_eq!(hits(op, 0, one, 0), 0, "{op:?}: 0 ppm never fires");
    assert_eq!(
        hits(op, i64::from(PPM), one, 0),
        DIVISIONS,
        "{op:?}: 1,000,000 ppm always fires"
    );
    let base = hits(op, 100_000, one, 0);
    assert!(base.abs_diff(2_000) <= 250, "{op:?}: {base} hits");
    let double_flux = hits(op, 100_000, Fx::from_int(2), 0);
    assert!(
        double_flux.abs_diff(4_000) <= 340,
        "{op:?}: {double_flux} hits at twice the flux"
    );
    let repaired = hits(op, 100_000, one, 1);
    assert!(
        repaired.abs_diff(1_000) <= 190,
        "{op:?}: {repaired} hits with one repair gene"
    );
}

#[test]
fn point_mutation_fires_at_its_rate() {
    check_rate(Op::Point);
}

#[test]
fn weight_perturbation_fires_at_its_rate() {
    check_rate(Op::Weight);
}

#[test]
fn gene_duplication_fires_at_its_rate() {
    check_rate(Op::Duplication);
}

#[test]
fn gene_deletion_fires_at_its_rate() {
    check_rate(Op::Deletion);
}

#[test]
fn new_connection_fires_at_its_rate() {
    check_rate(Op::Connection);
}

#[test]
fn condition_change_fires_at_its_rate() {
    check_rate(Op::Condition);
}

#[test]
fn each_rate_drives_its_own_operator() {
    // At a certain hit, what changed tells the operators apart.
    let genome = Genome::new(parent()).unwrap();
    let key = Key::entity(1, 2, 3, 0);
    for op in OPS {
        let child = mutate(&genome, &key, &only(op, i64::from(PPM)), Fx::ONE, 0);
        let (before, after) = (genome.genes(), child.genes());
        // The gene the child has and the parent lacks, for the operators that add one.
        let added = || {
            assert_eq!(after.len(), 5, "{op:?}");
            assert!(before.iter().all(|g| after.contains(g)), "{op:?}");
            *after
                .iter()
                .find(|g| !before.contains(g))
                .expect("a new gene")
        };
        match op {
            Op::Point | Op::Weight | Op::Condition => {
                let [at] = changed(before, after)[..] else {
                    panic!("{op:?}: not exactly one gene changed");
                };
                let (old, new) = (before[idx(at)], after[idx(at)]);
                let flipped = old.params() ^ new.params();
                assert_eq!(new.homology_id, old.homology_id, "{op:?}");
                assert_eq!(new.condition != old.condition, op == Op::Condition);
                assert_eq!(flipped != 0, op != Op::Condition);
                if op == Op::Weight {
                    assert_eq!(old.kind, GeneKind::Connection);
                    assert_eq!(flipped & !(0xFFFF << WEIGHT_SHIFT), 0);
                } else if op == Op::Point {
                    assert_eq!(flipped.count_ones(), 1);
                }
            }
            Op::Duplication => {
                let copy = added();
                let same = |g: &Gene| (g.kind, g.params()) == (copy.kind, copy.params());
                assert!(before.iter().any(same));
            }
            Op::Deletion => {
                assert_eq!(after.len(), 3);
                assert!(after.iter().all(|g| before.contains(g)));
            }
            Op::Connection => {
                let new = added();
                assert_eq!(new.kind, GeneKind::Connection);
                assert!(before.iter().all(|g| g.params() != new.params()));
            }
        }
    }
}

#[test]
fn zero_rates_copy_the_genome() {
    let genome = Genome::new(parent()).unwrap();
    for id in 0..KEYS {
        let key = Key::entity(9, 1, id, 0);
        assert_eq!(mutate(&genome, &key, &all(0), Fx::ONE, 0), genome);
    }
}

#[test]
fn zero_flux_copies_the_genome() {
    let genome = Genome::new(parent()).unwrap();
    let key = Key::entity(9, 1, 0, 0);
    let rates = all(i64::from(PPM));
    assert_eq!(mutate(&genome, &key, &rates, Fx::ZERO, 0), genome);
}

#[test]
fn result_is_always_a_valid_genome() {
    let rates = all(i64::from(PPM));
    for start in [Vec::new(), parent()] {
        // Chain the mutations, so genomes grow, shrink and collect new ids.
        let mut genome = Genome::new(start).unwrap();
        for generation in 0..KEYS {
            let key = Key::entity(4, generation, 1, 0);
            genome = mutate(&genome, &key, &rates, Fx::ONE, 0);
            // `decode` rejects unsorted genes and repeated ids.
            assert_eq!(Genome::decode(&genome.encode()), Ok(genome.clone()));
        }
        assert_ne!(genome.genes(), []);
    }
}

#[test]
fn result_depends_only_on_the_key() {
    let genome = Genome::new(parent()).unwrap();
    let rates = all(500_000);
    let run = |key: &Key| mutate(&genome, key, &rates, Fx::ONE, 0);
    let mut differs = [false; 4];
    for i in 0..KEYS {
        let key = Key::entity(1, i, 5, 0);
        assert_eq!(run(&key), run(&key));
        let other = [
            Key::entity(2, i, 5, 0),
            Key::entity(1, i + 1_000, 5, 0),
            Key::entity(1, i, 6, 0),
            Key::entity(1, i, 5, 1),
        ];
        for (differs, other) in differs.iter_mut().zip(other) {
            *differs |= run(&other) != run(&key);
        }
    }
    assert_eq!(
        differs, [true; 4],
        "seed, tick, parent id and salt all matter"
    );
}

#[test]
fn new_gene_ids_come_from_the_salts_after_the_keys_own() {
    let genome = Genome::new(parent()).unwrap();
    let key = Key::entity(1, 2, 3, 40);
    let id = |salt| HomologyId::from_event(&Key { salt, ..key });
    let old: Vec<HomologyId> = genome.genes().iter().map(|g| g.homology_id).collect();
    let new_ids = |rates: &Mutation| -> Vec<HomologyId> {
        mutate(&genome, &key, rates, Fx::ONE, 0)
            .genes()
            .iter()
            .map(|g| g.homology_id)
            .filter(|id| !old.contains(id))
            .collect()
    };
    assert_eq!(new_ids(&only(Op::Duplication, 1_000_000)), [id(41)]);
    assert_eq!(new_ids(&only(Op::Connection, 1_000_000)), [id(41)]);
    // Both in one division: each use takes its own salt.
    let mut both = only(Op::Duplication, 1_000_000);
    both.connection_ppm = 1_000_000;
    let mut want = vec![id(41), id(42)];
    want.sort();
    assert_eq!(new_ids(&both), want);
}

#[test]
fn a_colliding_new_id_moves_to_the_next_salt() {
    let key = Key::entity(1, 2, 3, 40);
    let id = |salt| HomologyId::from_event(&Key { salt, ..key });
    // The genome already holds the ids that salts 41 and 42 would give.
    let genes = vec![
        Gene::new(id(41), GeneKind::Armor, Condition::Always, 0).unwrap(),
        Gene::new(id(42), GeneKind::Armor, Condition::Always, 1).unwrap(),
    ];
    let mut salt = key.salt;
    assert_eq!(fresh_id(&genes, &key, &mut salt), id(43));
    assert_eq!(salt, 43);

    let genome = Genome::new(genes).unwrap();
    let child = mutate(&genome, &key, &only(Op::Duplication, 1_000_000), Fx::ONE, 0);
    assert_eq!(child.genes().len(), 3);
    assert!(child.genes().iter().any(|g| g.homology_id == id(43)));
}
