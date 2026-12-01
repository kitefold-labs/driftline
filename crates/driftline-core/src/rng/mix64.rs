//! A cheaper candidate block function: SplitMix64 finalizer chained over the key fields.

use super::{Block, BlockFn, Key};

const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;

/// The SplitMix64 finalizer. A bijection on `u64`.
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Absorbs each key field into a 64-bit state, then expands it as a SplitMix64 stream:
/// block `counter` is outputs `8 * counter + 1` to `8 * counter + 8` of that stream.
/// Each absorb step is a bijection in the field being added, so changing one field alone
/// always changes the block. But every key passes through one 64-bit state, so two keys
/// that differ in several fields collide with probability about 2^-64 per pair, and over
/// the roughly 2^45 keys of a long run the birthday bound makes some shared streams likely.
/// ChaCha8 has no such 64-bit bottleneck.
#[derive(Debug, Clone, Copy)]
pub struct Mix64;

impl BlockFn for Mix64 {
    fn block_at(key: &Key, counter: u32) -> Block {
        let mut s = mix(key.world_seed ^ GOLDEN);
        s = mix(s ^ key.tick);
        s = mix(s ^ key.id);
        s = mix(s ^ (u64::from(key.domain as u8) << 32 | u64::from(key.salt)));
        let mut out = [0_u32; 16];
        // Start of this block in the stream; block 0 starts at s itself.
        let mut position = s.wrapping_add(GOLDEN.wrapping_mul(8 * u64::from(counter)));
        for pair in out.as_chunks_mut::<2>().0 {
            position = position.wrapping_add(GOLDEN);
            let z = mix(position);
            // Low half first, as in Draws::next_u64.
            pair[0] = u32::try_from(z & 0xFFFF_FFFF).expect("masked to 32 bits");
            pair[1] = u32::try_from(z >> 32).expect("shifted to 32 bits");
        }
        out
    }
}
