//! ChaCha8 (Bernstein) as a keyed block function. Written by hand so its output cannot
//! change with a dependency version.

use super::{Block, BlockFn, Key};

/// "expand 32-byte k" as little-endian words.
const CONSTANTS: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

/// Splits a `u64` into (low, high) words.
fn halves(v: u64) -> (u32, u32) {
    (
        u32::try_from(v & 0xFFFF_FFFF).expect("masked to 32 bits"),
        u32::try_from(v >> 32).expect("shifted to 32 bits"),
    )
}

macro_rules! quarter_round {
    ($s:ident, $a:literal, $b:literal, $c:literal, $d:literal) => {
        $s[$a] = $s[$a].wrapping_add($s[$b]);
        $s[$d] = ($s[$d] ^ $s[$a]).rotate_left(16);
        $s[$c] = $s[$c].wrapping_add($s[$d]);
        $s[$b] = ($s[$b] ^ $s[$c]).rotate_left(12);
        $s[$a] = $s[$a].wrapping_add($s[$b]);
        $s[$d] = ($s[$d] ^ $s[$a]).rotate_left(8);
        $s[$c] = $s[$c].wrapping_add($s[$d]);
        $s[$b] = ($s[$b] ^ $s[$c]).rotate_left(7);
    };
}

/// The ChaCha8 block function on a raw 16-word state.
fn chacha8_block(input: &[u32; 16]) -> [u32; 16] {
    let mut s = *input;
    for _ in 0..4 {
        quarter_round!(s, 0, 4, 8, 12);
        quarter_round!(s, 1, 5, 9, 13);
        quarter_round!(s, 2, 6, 10, 14);
        quarter_round!(s, 3, 7, 11, 15);
        quarter_round!(s, 0, 5, 10, 15);
        quarter_round!(s, 1, 6, 11, 12);
        quarter_round!(s, 2, 7, 8, 13);
        quarter_round!(s, 3, 4, 9, 14);
    }
    for (out, inp) in s.iter_mut().zip(input) {
        *out = out.wrapping_add(*inp);
    }
    s
}

/// Every key field goes in its own key word(s), and the block counter goes in ChaCha's
/// counter word; the nonce is 0. Distinct (key, counter) pairs therefore give distinct
/// inputs. That alone does not make distinct outputs: the rounds are a permutation, but
/// the final feed-forward addition of the input is not. Two inputs giving the same 512-bit
/// block is cryptographically negligible, not impossible.
#[derive(Debug, Clone, Copy)]
pub struct ChaCha8;

impl BlockFn for ChaCha8 {
    fn block_at(key: &Key, counter: u32) -> Block {
        let (seed_lo, seed_hi) = halves(key.world_seed);
        let (tick_lo, tick_hi) = halves(key.tick);
        let (id_lo, id_hi) = halves(key.id);
        let [c0, c1, c2, c3] = CONSTANTS;
        chacha8_block(&[
            c0,
            c1,
            c2,
            c3,
            seed_lo,
            seed_hi,
            tick_lo,
            tick_hi,
            id_lo,
            id_hi,
            u32::from(key.domain as u8),
            key.salt,
            counter,
            0,
            0,
            0,
        ])
    }
}

#[cfg(test)]
mod tests;
