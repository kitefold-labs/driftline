//! Stateless counter-based randomness (design doc section 4.1).
//!
//! Randomness is a pure function of `(world_seed, tick, domain, id, salt)`. A [`Key`] names
//! a stream of blocks of [`BLOCK_WORDS`] words; [`Draws`] hands the words out in order, and
//! the sampling routines in `sample` consume them. Nothing is stored between calls, so
//! results cannot depend on thread scheduling or iteration order.

mod chacha8;
mod mix64;
mod sample;

pub use chacha8::ChaCha8;
pub use mix64::Mix64;

use crate::index::idx;

/// Words in one generated block.
pub const BLOCK_WORDS: u32 = 16;

/// One block of output words. Its length is `BLOCK_WORDS`.
pub type Block = [u32; 16];

/// Which kind of thing a draw belongs to. The domain is its own key field, so an entity,
/// a tile and the world can never share an input, whatever their ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Domain {
    /// Draws for one organism or other entity.
    Entity = 0,
    /// Draws for one tile.
    Tile = 1,
    /// Draws for the whole world.
    World = 2,
}

/// Everything that selects one block. Every field has its own position in the generator
/// input, so two different keys never produce the same input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    /// The world's seed.
    pub world_seed: u64,
    /// The tick the draws belong to.
    pub tick: u64,
    /// What kind of thing `id` names.
    pub domain: Domain,
    /// The entity or tile id; 0 for world draws.
    pub id: u64,
    /// Separates independent uses of the same `(tick, domain, id)`.
    pub salt: u32,
}

impl Key {
    /// The key for an entity's draws.
    #[must_use]
    pub fn entity(world_seed: u64, tick: u64, entity_id: u64, salt: u32) -> Self {
        Self {
            world_seed,
            tick,
            domain: Domain::Entity,
            id: entity_id,
            salt,
        }
    }

    /// The key for a tile's draws.
    #[must_use]
    pub fn tile(world_seed: u64, tick: u64, tile_id: u16, salt: u32) -> Self {
        Self {
            world_seed,
            tick,
            domain: Domain::Tile,
            id: u64::from(tile_id),
            salt,
        }
    }

    /// World-level draws have no id.
    #[must_use]
    pub fn world(world_seed: u64, tick: u64, salt: u32) -> Self {
        Self {
            world_seed,
            tick,
            domain: Domain::World,
            id: 0,
            salt,
        }
    }
}

/// A block function: maps a key and a block counter to one block of words. Output must
/// never change between versions, because it feeds replay and the state hash.
pub trait BlockFn {
    /// Block `counter` of the key's stream. Distinct counters give independent blocks.
    fn block_at(key: &Key, counter: u32) -> Block;

    /// The key's first block, which serves nearly every organism-tick on its own.
    #[must_use]
    fn block(key: &Key) -> Block {
        Self::block_at(key, 0)
    }
}

/// The generator the kernel uses.
pub type DefaultGen = ChaCha8;

/// A cursor over a key's stream of random words. One `Draws` serves all of an organism's
/// draws in a tick.
///
/// Words are consumed in order. The first block is generated up front. Rejection sampling
/// in `below` and `chance` takes a random number of words, so no caller can know its exact
/// word count in advance; when a block runs out, the next block of the same key's stream
/// (block counter + 1) is generated. That is rare, and the result is still a pure function
/// of the key and the sequence of draws.
#[derive(Debug, Clone)]
pub struct Draws {
    key: Key,
    generate: fn(&Key, u32) -> Block,
    counter: u32,
    block: Block,
    next: u32,
}

impl Draws {
    /// A cursor at the start of `key`'s stream from generator `G`.
    #[must_use]
    pub fn new<G: BlockFn>(key: &Key) -> Self {
        Self {
            key: *key,
            generate: G::block_at,
            counter: 0,
            block: G::block(key),
            next: 0,
        }
    }

    /// Words left in the current block before the next one has to be generated.
    #[must_use]
    pub fn remaining(&self) -> u32 {
        BLOCK_WORDS - self.next
    }

    /// Words consumed so far, across all blocks.
    #[must_use]
    pub fn used(&self) -> u64 {
        u64::from(self.counter) * u64::from(BLOCK_WORDS) + u64::from(self.next)
    }

    /// # Panics
    /// After 2^32 blocks of one key, which no organism-tick comes near.
    pub fn next_u32(&mut self) -> u32 {
        if self.next == BLOCK_WORDS {
            self.counter = self
                .counter
                .checked_add(1)
                .expect("random stream exhausted");
            self.block = (self.generate)(&self.key, self.counter);
            self.next = 0;
        }
        let word = self.block[idx(self.next)];
        self.next += 1;
        word
    }

    /// Two words, the first as the low half. The two may straddle a block boundary.
    pub fn next_u64(&mut self) -> u64 {
        let lo = u64::from(self.next_u32());
        let hi = u64::from(self.next_u32());
        lo | (hi << 32)
    }
}

#[cfg(test)]
impl Draws {
    /// A cursor over a hand-written block, for tests of the sampling code.
    /// Words past the hand-written block come from the ChaCha8 stream of a fixed key.
    pub(crate) fn from_block(block: Block) -> Self {
        Self {
            key: Key::world(0, 0, 0),
            generate: ChaCha8::block_at,
            counter: 0,
            block,
            next: 0,
        }
    }
}
