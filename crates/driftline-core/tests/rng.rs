//! Tests for the counter-based PRNG and sampling. The ChaCha8 core is checked against a
//! published vector in its own unit test; the goldens here pin the key layout and the
//! Mix64 candidate, so any change to output is a deliberate one. Statistical tests use fixed
//! seeds and integer chi-square thresholds taken from tables (p = 0.001), so they are
//! deterministic and cannot flake.

use std::collections::BTreeSet;

use driftline_core::index::idx;
use driftline_core::rng::{BlockFn, ChaCha8, Domain, Draws, Key, Mix64};

const SEED: u64 = 0x0123_4567_89AB_CDEF;

fn for_both(check: impl Fn(fn(&Key) -> [u32; 16], &str)) {
    check(ChaCha8::block, "ChaCha8");
    check(Mix64::block, "Mix64");
}

#[test]
fn golden_blocks() {
    // First four words of three keys, per generator.
    let cases: [(Key, [u32; 4], [u32; 4]); 3] = [
        (
            Key::entity(SEED, 42, 7, 1),
            [0x4c37_5835, 0xee16_a81e, 0xdf98_15d5, 0xfe55_80c4],
            [0x45f4_1f89, 0xea95_82c5, 0x88e1_e924, 0x3fc3_eccf],
        ),
        (
            Key::tile(SEED, 42, 7, 1),
            [0xe623_de58, 0x50b1_56b4, 0xa039_2f05, 0x68d1_39a3],
            [0xcdf8_253e, 0x3e56_a16b, 0x151b_fe4c, 0x94a1_daea],
        ),
        (
            Key::world(SEED, 42, 1),
            [0x9c96_5936, 0x99db_10ed, 0x4370_4666, 0x1891_b529],
            [0xf712_9481, 0x13a0_5f56, 0x2daf_912b, 0x8887_ed8f],
        ),
    ];
    for (key, chacha, mix) in cases {
        assert_eq!(
            ChaCha8::block(&key)[..4],
            chacha,
            "ChaCha8 {:?}",
            key.domain
        );
        assert_eq!(Mix64::block(&key)[..4], mix, "Mix64 {:?}", key.domain);
    }
}

#[test]
fn same_key_same_block() {
    for_both(|block, name| {
        let key = Key::entity(SEED, 9, 3, 0);
        assert_eq!(block(&key), block(&key), "{name}");
    });
}

/// Entity 5, tile 5 and the world must not share a block, and neither may keys that
/// differ in a single field.
#[test]
fn domains_and_fields_do_not_collide() {
    for_both(|block, name| {
        let mut seen = BTreeSet::new();
        let mut count = 0;
        for seed in [SEED, SEED + 1] {
            for tick in 0..4 {
                for id in 0..16_u16 {
                    for salt in 0..4 {
                        let keys = [
                            Key::entity(seed, tick, u64::from(id), salt),
                            Key::tile(seed, tick, id, salt),
                        ];
                        for key in keys {
                            seen.insert(block(&key));
                            count += 1;
                        }
                    }
                }
                for salt in 0..4 {
                    seen.insert(block(&Key::world(seed, tick, salt)));
                    count += 1;
                }
            }
        }
        assert_eq!(seen.len(), count, "{name}: two keys gave the same block");
    });
}

/// Ids above 32 bits and ticks above 32 bits reach the high key words.
#[test]
fn wide_ids_and_ticks_differ() {
    for_both(|block, name| {
        let base = block(&Key::entity(SEED, 1, 1, 0));
        assert_ne!(
            base,
            block(&Key::entity(SEED, 1, 1 + (1 << 32), 0)),
            "{name} id"
        );
        assert_ne!(
            base,
            block(&Key::entity(SEED, 1 + (1 << 32), 1, 0)),
            "{name} tick"
        );
        assert_ne!(
            base,
            block(&Key::entity(SEED ^ (1 << 63), 1, 1, 0)),
            "{name} seed"
        );
    });
}

#[test]
fn domain_discriminants_are_fixed() {
    // Part of the key layout, so part of the output contract.
    assert_eq!(Domain::Entity as u8, 0);
    assert_eq!(Domain::Tile as u8, 1);
    assert_eq!(Domain::World as u8, 2);
}

#[test]
fn next_u64_is_low_word_first() {
    let key = Key::entity(SEED, 42, 7, 1);
    let block = ChaCha8::block(&key);
    let mut d = Draws::new::<ChaCha8>(&key);
    assert_eq!(
        d.next_u64(),
        u64::from(block[0]) | (u64::from(block[1]) << 32)
    );
    assert_eq!(d.next_u32(), block[2]);
    assert_eq!(d.remaining(), 13);
}

/// Rejection sampling takes a random number of words, so a full block must roll over to
/// the next block of the same key's stream rather than panic.
#[test]
fn reading_past_the_block_continues_the_stream() {
    for_both_gens(|block_at, name| {
        let key = Key::world(SEED, 0, 0);
        let mut expected: Vec<u32> = block_at(&key, 0).to_vec();
        expected.extend(block_at(&key, 1));
        expected.extend(block_at(&key, 2));
        assert_ne!(expected[..16], expected[16..32], "{name}");
        assert_ne!(expected[16..32], expected[32..], "{name}");
        let mut d = match name {
            "ChaCha8" => Draws::new::<ChaCha8>(&key),
            _ => Draws::new::<Mix64>(&key),
        };
        let got: Vec<u32> = (0..48).map(|_| d.next_u32()).collect();
        assert_eq!(got, expected, "{name}");
        assert_eq!(d.used(), 48, "{name}");
    });
}

#[test]
fn next_u64_straddles_a_block_boundary() {
    let key = Key::world(SEED, 0, 0);
    let mut d = Draws::new::<ChaCha8>(&key);
    for _ in 0..15 {
        d.next_u32();
    }
    let expected = u64::from(ChaCha8::block_at(&key, 0)[15])
        | (u64::from(ChaCha8::block_at(&key, 1)[0]) << 32);
    assert_eq!(d.next_u64(), expected);
    assert_eq!(d.remaining(), 15);
}

/// Block 0 of `block_at` is `block`, so the goldens above pin both.
#[test]
fn block_is_block_at_zero() {
    let key = Key::entity(SEED, 42, 7, 1);
    assert_eq!(ChaCha8::block(&key), ChaCha8::block_at(&key, 0));
    assert_eq!(Mix64::block(&key), Mix64::block_at(&key, 0));
}

/// Many full-budget organism-ticks with retry-prone ranges: none may panic, and each must
/// match a replay of itself.
#[test]
fn full_budget_draws_never_exhaust() {
    let mut rolled_over = 0;
    for id in 0..20_000 {
        let key = Key::entity(SEED, 1, id, 0);
        let run = || {
            let mut d = Draws::new::<ChaCha8>(&key);
            let values: Vec<u32> = (0..16).map(|_| d.below(3 << 30)).collect();
            (values, d.used())
        };
        let (values, used) = run();
        assert_eq!((values, used), run(), "id {id}");
        if used > 16 {
            rolled_over += 1;
        }
    }
    // Each below(3 * 2^30) retries with probability 1/4, so most of these roll over.
    assert!(rolled_over > 19_000, "{rolled_over}");
}

fn for_both_gens(check: impl Fn(fn(&Key, u32) -> [u32; 16], &str)) {
    check(ChaCha8::block_at, "ChaCha8");
    check(Mix64::block_at, "Mix64");
}

/// Distinct block counters of one key give distinct blocks.
#[test]
fn block_counters_do_not_collide() {
    for_both_gens(|block_at, name| {
        let key = Key::entity(SEED, 3, 9, 0);
        let blocks: BTreeSet<[u32; 16]> = (0..1_000).map(|c| block_at(&key, c)).collect();
        assert_eq!(blocks.len(), 1_000, "{name}");
    });
}

/// Chi-square statistic times 1000 for `samples` draws of `below(n)`, one block per sample
/// so the test also covers variation across keys.
fn chi_square_milli<G: BlockFn>(n: u32, samples: u32) -> u64 {
    let mut counts = vec![0_u64; idx(n)];
    for i in 0..samples {
        let mut d = Draws::new::<G>(&Key::entity(SEED, 0, u64::from(i), n));
        counts[idx(d.below(n))] += 1;
    }
    let expected = u64::from(samples / n);
    assert_eq!(
        expected * u64::from(n),
        u64::from(samples),
        "samples divisible by n"
    );
    let sum: u64 = counts.iter().map(|&c| c.abs_diff(expected).pow(2)).sum();
    sum * 1000 / expected
}

/// Critical values at p = 0.001 for df = n - 1, times 1000.
const CRITICAL_MILLI: [(u32, u64); 7] = [
    (2, 10_828),
    (3, 13_816),
    (5, 18_467),
    (6, 20_515),
    (7, 22_458),
    (10, 27_877),
    (100, 149_449),
];

#[test]
fn below_is_uniform_on_small_ranges() {
    for (n, limit) in CRITICAL_MILLI {
        // 420_000 is divisible by every n above.
        let chacha = chi_square_milli::<ChaCha8>(n, 420_000);
        let mix = chi_square_milli::<Mix64>(n, 420_000);
        assert!(
            chacha < limit,
            "ChaCha8 n={n}: chi2*1000 = {chacha} >= {limit}"
        );
        assert!(mix < limit, "Mix64 n={n}: chi2*1000 = {mix} >= {limit}");
    }
}

/// With n = 3 * 2^30 a modulo reduction puts half the results below 2^30 instead of a
/// third; unbiased sampling stays near 20,000 of 60,000 (sigma about 115).
#[test]
fn below_has_no_modulo_bias_on_a_large_range() {
    large_range_check::<ChaCha8>("ChaCha8");
    large_range_check::<Mix64>("Mix64");
}

fn large_range_check<G: BlockFn>(name: &str) {
    let n = 3_u32 << 30;
    let mut low = 0_i64;
    for i in 0..60_000_u64 {
        if Draws::new::<G>(&Key::entity(SEED, 0, i, 0)).below(n) < (1 << 30) {
            low += 1;
        }
    }
    assert!(
        (low - 20_000).abs() < 700,
        "{name}: {low} of 60000 below 2^30"
    );
}

#[test]
fn chance_edges_and_frequency() {
    let mut hits = 0_i64;
    for i in 0..60_000_u64 {
        let mut d = Draws::new::<ChaCha8>(&Key::entity(SEED, 1, i, 0));
        assert!(!d.chance(0, 7));
        assert!(d.chance(7, 7));
        if d.chance(1, 3) {
            hits += 1;
        }
    }
    assert!((hits - 20_000).abs() < 700, "{hits} of 60000 at 1/3");
}

/// All 16 words of one block, taken as `below(6)`, are not correlated in a way that
/// skews single positions: each word position is uniform on its own.
#[test]
fn every_word_position_is_uniform() {
    for pos in 0..16 {
        let mut counts = [0_u64; 4];
        for i in 0..40_000_u64 {
            let mut d = Draws::new::<ChaCha8>(&Key::entity(SEED, 2, i, 0));
            for _ in 0..pos {
                d.next_u32();
            }
            counts[idx(d.below(4))] += 1;
        }
        let chi: u64 = counts
            .iter()
            .map(|&c| c.abs_diff(10_000).pow(2))
            .sum::<u64>()
            * 1000
            / 10_000;
        assert!(chi < 16_266, "position {pos}: chi2*1000 = {chi}");
    }
}
