//! Genotype table: dedup, exact live counts and deterministic iteration.

use driftline_core::{
    Condition, Fx, Gene, GeneKind, Genome, GenotypeId, GenotypeTable, HomologyId, rng::Key,
};

/// The species threshold; no test here depends on it.
const TAU: Fx = Fx::from_raw(1 << 14);

fn genome(seed: u64) -> Genome {
    let genes = (0..3)
        .map(|salt| {
            let id = HomologyId::from_event(&Key::entity(seed, 0, 0, salt));
            Gene::new(id, GeneKind::Armor, Condition::Always, seed).expect("valid")
        })
        .collect();
    Genome::new(genes).expect("valid")
}

#[test]
fn identical_genomes_share_one_entry() {
    let mut t = GenotypeTable::new();
    assert!(t.is_empty());
    let a = t.intern(genome(1), TAU);
    let b = t.intern(genome(1), TAU);
    let c = t.intern(genome(2), TAU);
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_eq!(t.len(), 2);
    assert_eq!(t.count(a), 2);
    assert_eq!(t.get(a).unwrap().hash, genome(1).hash());
}

#[test]
fn live_counts_are_exact_over_interleaved_calls() {
    let mut t = GenotypeTable::new();
    let ids = [
        t.intern(genome(1), TAU),
        t.intern(genome(2), TAU),
        t.intern(genome(3), TAU),
    ];
    let mut want = [1u32; 3];
    // A fixed pattern of interns and releases across the three genotypes.
    for step in 0..300u32 {
        let k = step * 7 % 3;
        if step % 4 == 3 && want[driftline_core::index::idx(k)] > 0 {
            t.release(ids[driftline_core::index::idx(k)]);
            want[driftline_core::index::idx(k)] -= 1;
        } else {
            assert_eq!(
                t.intern(genome(u64::from(k) + 1), TAU),
                ids[driftline_core::index::idx(k)]
            );
            want[driftline_core::index::idx(k)] += 1;
        }
        for (id, w) in ids.iter().zip(want) {
            assert_eq!(t.count(*id), w);
        }
    }
}

#[test]
fn extinct_entries_stay_and_ids_are_not_reused() {
    let mut t = GenotypeTable::new();
    let a = t.intern(genome(1), TAU);
    t.release(a);
    assert_eq!(t.count(a), 0);
    assert_eq!(t.intern(genome(2), TAU), GenotypeId(1));
    // The extinct genome comes back under its old id.
    assert_eq!(t.intern(genome(1), TAU), a);
}

#[test]
fn iteration_is_by_id() {
    let mut t = GenotypeTable::new();
    for seed in [5, 3, 9, 3] {
        t.intern(genome(seed), TAU);
    }
    let seen: Vec<(u32, u32)> = t.iter().map(|(id, e)| (id.0, e.live_count)).collect();
    assert_eq!(seen, [(0, 1), (1, 2), (2, 1)]);
}

#[test]
fn unknown_id_has_no_entry_and_count_zero() {
    let t = GenotypeTable::new();
    assert!(t.get(GenotypeId(0)).is_none());
    assert_eq!(t.count(GenotypeId(0)), 0);
}

#[test]
#[should_panic(expected = "live count 0")]
fn release_at_zero_panics() {
    let mut t = GenotypeTable::new();
    let a = t.intern(genome(1), TAU);
    t.release(a);
    t.release(a);
}

#[test]
#[should_panic(expected = "unknown genotype id")]
fn release_of_unknown_id_panics() {
    GenotypeTable::new().release(GenotypeId(0));
}
