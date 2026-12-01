use super::*;
use crate::rng::{BlockFn, ChaCha8, Key};

/// A cursor over a hand-written block (zero-padded). Words past it come from the
/// ChaCha8 stream of a fixed key.
fn draws(words: &[u32]) -> Draws {
    let mut block = [0_u32; 16];
    block[..words.len()].copy_from_slice(words);
    Draws {
        key: Key::world(0, 0, 0),
        generate: ChaCha8::block_at,
        counter: 0,
        block,
        next: 0,
    }
}

/// For n = 3 * 2^30, a word of 0 gives a low product of 0, below the rejection
/// threshold 2^30, so it must be skipped and the next word used.
#[test]
fn below_rejects_a_biased_word_and_takes_the_next() {
    let n = 3 << 30;
    let mut d = draws(&[0, 7]);
    // 7 * n = 21 * 2^30: high half 5, low half 2^30, which is not below the threshold.
    assert_eq!(d.below(n), 5);
    assert_eq!(d.remaining(), 14);
}

/// A retry with no words left in the block carries into the key's next block.
#[test]
fn below_retry_rolls_into_the_next_block() {
    let n = 3 << 30;
    let mut d = draws(&[1 << 31; 16]);
    for _ in 0..15 {
        d.next_u32();
    }
    // Word 15 is 2^31: low product 2^61 mod 2^32 = 0, rejected; the next word comes
    // from block 1 of the fallback key.
    let next = ChaCha8::block_at(&Key::world(0, 0, 0), 1)[0];
    let expected = u32::try_from((u64::from(next) * u64::from(n)) >> 32).expect("below n");
    assert!(
        u64::from(next) * u64::from(n) % (1 << 32) >= 1 << 30,
        "pick another word"
    );
    assert_eq!(d.below(n), expected);
    assert_eq!(d.used(), 17);
}

#[test]
fn below_one_consumes_nothing() {
    let mut d = draws(&[]);
    assert_eq!(d.below(1), 0);
    assert_eq!(d.remaining(), 16);
}

/// For n = 2^k nothing is rejected and the result is the top k bits of the word.
#[test]
fn below_power_of_two_is_the_top_bits() {
    let word = 0xDEAD_BEEF_u32;
    for k in 1..32 {
        let mut d = draws(&[word]);
        assert_eq!(d.below(1 << k), word >> (32 - k), "k = {k}");
        assert_eq!(d.remaining(), 15);
    }
}

#[test]
#[should_panic(expected = "empty range")]
fn below_zero_panics() {
    draws(&[]).below(0);
}

/// `chance` takes the same words as `below`, whatever the outcome.
#[test]
fn chance_cost_does_not_depend_on_outcome() {
    for (num, den) in [(0, 5), (5, 5), (2, 5)] {
        let mut d = draws(&[1 << 30]);
        d.chance(num, den);
        assert_eq!(d.remaining(), 15, "{num}/{den}");
    }
}

#[test]
#[should_panic(expected = "probability above 1")]
fn chance_above_one_panics() {
    draws(&[]).chance(6, 5);
}
