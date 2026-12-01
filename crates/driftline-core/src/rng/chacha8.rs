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
mod tests {
    use super::*;

    /// draft-strombergson-chacha-test-vectors, TC1, 8 rounds: all-zero key, counter and
    /// nonce, first 32 keystream bytes.
    #[test]
    fn matches_published_chacha8_vector() {
        let mut state = [0_u32; 16];
        state[..4].copy_from_slice(&CONSTANTS);
        let out = chacha8_block(&state);
        let bytes: Vec<u8> = out[..8].iter().flat_map(|w| w.to_le_bytes()).collect();
        let expected: [u8; 32] = [
            0x3e, 0x00, 0xef, 0x2f, 0x89, 0x5f, 0x40, 0xd6, 0x7f, 0x5b, 0xb8, 0xe8, 0x1f, 0x09,
            0xa5, 0xa1, 0x2c, 0x84, 0x0e, 0xc3, 0xce, 0x9a, 0x7f, 0x3b, 0x18, 0x1b, 0xe1, 0x88,
            0xef, 0x71, 0x1a, 0x1e,
        ];
        assert_eq!(bytes, expected.to_vec());
    }
}
