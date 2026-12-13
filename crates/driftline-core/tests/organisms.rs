//! Tests for `Organisms`: the sorted-by-id invariant across births, deaths and migrants.

use std::collections::BTreeSet;

use driftline_core::index::idx;
use driftline_core::{Fx, Organism, Organisms};

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// An organism whose every column is a different function of its id, so a row whose columns
/// came apart, or that was copied from the wrong place, compares unequal.
fn org(id: u64) -> Organism {
    let small = i32::try_from(id).expect("test ids fit in i32");
    Organism {
        id,
        genotype: u32::try_from(id).expect("test ids fit in u32") + 1,
        birth_tick: id * 3,
        x: Fx::from_raw(small + 5),
        y: Fx::from_raw(small + 7),
        heading: u16::try_from(id % 65_536).expect("reduced mod 65536"),
        energy: Fx::from_raw(small + 11),
        c: Fx::from_raw(small + 13),
        n: Fx::from_raw(small + 17),
        p: Fx::from_raw(small + 19),
    }
}

fn orgs(ids: &[u64]) -> Vec<Organism> {
    ids.iter().copied().map(org).collect()
}

fn storage(capacity: u32, ids: &[u64]) -> Organisms {
    let mut o = Organisms::with_capacity(capacity);
    o.commit(&[], &orgs(ids));
    o
}

fn assert_rows(o: &Organisms, ids: &[u64]) {
    assert_eq!(o.ids(), ids);
    for (i, id) in (0..o.len()).zip(ids) {
        assert_eq!(o.get(i), org(*id), "row {i}");
    }
}

#[test]
fn new_storage_is_empty() {
    let o = Organisms::with_capacity(4);
    assert_eq!(o.len(), 0);
    assert!(o.is_empty());
    assert_eq!(o.ids(), []);
}

#[test]
fn births_merge_before_between_and_after_existing_ids() {
    let mut o = storage(16, &[10, 20, 30]);
    o.commit(&[], &orgs(&[5, 15, 16, 25, 40, 41]));
    assert_rows(&o, &[5, 10, 15, 16, 20, 25, 30, 40, 41]);
    assert_eq!(o.xs()[2], org(15).x);
    assert_eq!(o.ys()[2], org(15).y);
}

#[test]
fn deaths_compact_and_keep_order() {
    let mut o = storage(16, &[1, 2, 3, 4, 5, 6]);
    o.commit(&[0, 2, 3, 5], &[]);
    assert_rows(&o, &[2, 5]);
}

#[test]
fn deaths_and_births_in_one_commit() {
    let mut o = storage(8, &[10, 20, 30, 40]);
    // The dead rows free the room the births need: 4 - 2 + 6 = 8 fills the capacity.
    o.commit(&[1, 3], &orgs(&[5, 15, 25, 35, 45, 50]));
    assert_rows(&o, &[5, 10, 15, 25, 30, 35, 45, 50]);
}

#[test]
fn empty_commit_changes_nothing() {
    let mut o = storage(8, &[3, 9]);
    o.commit(&[], &[]);
    assert_rows(&o, &[3, 9]);
}

#[test]
fn all_dead_then_refill() {
    let mut o = storage(4, &[1, 2, 3, 4]);
    o.commit(&[0, 1, 2, 3], &[]);
    assert!(o.is_empty());
    o.commit(&[], &orgs(&[7, 8]));
    assert_rows(&o, &[7, 8]);
}

#[test]
fn a_migrant_may_return_with_the_id_of_a_row_removed_in_the_same_commit() {
    let mut o = storage(4, &[1, 2, 3]);
    o.commit(&[1], &orgs(&[2]));
    assert_rows(&o, &[1, 2, 3]);
}

/// Random commits against a naive model: remove, append, sort.
#[test]
fn random_commits_match_a_sorted_model() {
    const CAPACITY: u32 = 600;
    let mut rng = SplitMix64(0x0D21_F71E_5EED_0101);
    let mut o = Organisms::with_capacity(CAPACITY);
    let mut model: Vec<u64> = Vec::new();
    let (mut total_births, mut total_deaths) = (0, 0);
    for round in 0..400_u32 {
        let dead: Vec<u32> = (0..o.len())
            .filter(|_| match round % 11 {
                0 => false,
                1 => true,
                _ => rng.below(3) == 0,
            })
            .collect();
        let dead_ids: BTreeSet<u64> = dead.iter().map(|i| model[idx(*i)]).collect();
        model.retain(|id| !dead_ids.contains(id));

        let room = u64::from(CAPACITY) - u64::try_from(model.len()).unwrap();
        let want = if round % 7 == 0 {
            0
        } else {
            rng.below(60).min(room)
        };
        // Ids from a small range, so births land between survivors (as migrants do) and
        // sometimes reuse the id of a row removed in this same commit.
        let mut batch = BTreeSet::new();
        for _ in 0..want {
            let id = rng.below(5_000);
            if model.binary_search(&id).is_err() {
                batch.insert(id);
            }
        }
        let births: Vec<u64> = batch.into_iter().collect();
        model.extend(&births);
        model.sort_unstable();
        total_births += births.len();
        total_deaths += dead.len();

        o.commit(&dead, &orgs(&births));
        assert_rows(&o, &model);
        assert!(o.ids().windows(2).all(|w| w[0] < w[1]), "round {round}");
    }
    // The run really did exercise both paths.
    assert!(total_births > 5_000 && total_deaths > 5_000);
}

#[test]
#[should_panic(expected = "births must be strictly ascending by id")]
fn unsorted_births_are_rejected() {
    storage(8, &[]).commit(&[], &orgs(&[2, 1]));
}

#[test]
#[should_panic(expected = "births must be strictly ascending by id")]
fn duplicate_ids_within_births_are_rejected() {
    storage(8, &[]).commit(&[], &orgs(&[1, 1]));
}

#[test]
#[should_panic(expected = "duplicate organism id")]
fn a_birth_with_a_living_organisms_id_is_rejected() {
    storage(8, &[1, 2, 3]).commit(&[], &orgs(&[2]));
}

/// The duplicate is found by a read-only scan, so a rejected commit changes nothing, even
/// when deaths and earlier births would have moved rows first. A dead organism's id may
/// be reused: only survivors count as duplicates.
#[test]
fn a_rejected_commit_leaves_the_storage_unchanged() {
    let mut o = storage(8, &[1, 4, 6, 9]);
    let before: Vec<Organism> = (0..o.len()).map(|i| o.get(i)).collect();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        o.commit(&[0, 2], &orgs(&[2, 3, 9]));
    }));
    assert!(result.is_err());
    let after: Vec<Organism> = (0..o.len()).map(|i| o.get(i)).collect();
    assert_eq!(after, before);
    assert_eq!(o.generation(), 1);

    o.commit(&[2], &orgs(&[6]));
    assert_eq!(o.ids(), [1, 4, 6, 9]);
    assert_eq!(o.generation(), 2);
}

#[test]
#[should_panic(expected = "dead indices must be strictly ascending")]
fn unsorted_dead_indices_are_rejected() {
    storage(8, &[1, 2, 3]).commit(&[2, 0], &[]);
}

#[test]
#[should_panic(expected = "dead indices must be strictly ascending")]
fn repeated_dead_indices_are_rejected() {
    storage(8, &[1, 2, 3]).commit(&[1, 1], &[]);
}

#[test]
#[should_panic(expected = "dead index is out of range")]
fn a_dead_index_past_the_end_is_rejected() {
    storage(8, &[1, 2, 3]).commit(&[3], &[]);
}

#[test]
#[should_panic(expected = "organism capacity exceeded")]
fn growing_past_the_capacity_is_rejected() {
    storage(3, &[1, 2, 3]).commit(&[0], &orgs(&[4, 5]));
}

/// The canonical encoding is a `u32` count, then 46 bytes an organism: every field
/// little-endian, in declared order, with no padding.
#[test]
fn encode_writes_count_then_each_row_in_field_order() {
    let rows = [
        Organism {
            id: 0x0102_0304_0506_0708,
            genotype: 0x1112_1314,
            birth_tick: 0x2122_2324_2526_2728,
            x: Fx::from_raw(0x3132_3334),
            y: Fx::from_raw(0x4142_4344),
            heading: 0x5152,
            energy: Fx::from_raw(0x6162_6364),
            c: Fx::from_raw(0x7172_7374),
            n: Fx::from_raw(-2),
            p: Fx::from_raw(0x0A0B_0C0D),
        },
        Organism {
            id: 0x0102_0304_0506_0709,
            ..org(9)
        },
    ];
    let mut organisms = Organisms::with_capacity(4);
    organisms.commit(&[], &rows);
    // Appended after what is already there.
    let mut bytes = vec![0xEE];
    organisms.encode(&mut bytes);

    assert_eq!(bytes.len(), 1 + 4 + 2 * 46);
    assert_eq!(bytes[..5], [0xEE, 2, 0, 0, 0]);
    #[rustfmt::skip]
    let first = [
        0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // id
        0x14, 0x13, 0x12, 0x11,                         // genotype
        0x28, 0x27, 0x26, 0x25, 0x24, 0x23, 0x22, 0x21, // birth tick
        0x34, 0x33, 0x32, 0x31,                         // x
        0x44, 0x43, 0x42, 0x41,                         // y
        0x52, 0x51,                                     // heading
        0x64, 0x63, 0x62, 0x61,                         // energy
        0x74, 0x73, 0x72, 0x71,                         // c
        0xFE, 0xFF, 0xFF, 0xFF,                         // n
        0x0D, 0x0C, 0x0B, 0x0A,                         // p
    ];
    assert_eq!(bytes[5..51], first);
    // The second row starts right after the first, with its id.
    assert_eq!(bytes[51..59], 0x0102_0304_0506_0709_u64.to_le_bytes());

    let mut empty = Vec::new();
    Organisms::with_capacity(4).encode(&mut empty);
    assert_eq!(empty, [0, 0, 0, 0]);
}
