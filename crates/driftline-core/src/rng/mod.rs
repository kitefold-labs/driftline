//! Stateless counter-based randomness (design doc section 4.1).
//!
//! Randomness is a pure function of `(world_seed, tick, domain, id, salt)`. A [`Key`] names
//! one block of [`BLOCK_WORDS`] words; [`Draws`] hands the words out in order, and the
//! sampling routines in `sample` consume them. Nothing is stored between calls, so results
//! cannot depend on thread scheduling or iteration order.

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
    Entity = 0,
    Tile = 1,
    World = 2,
}

/// Everything that selects one block. Every field has its own position in the generator
/// input, so two different keys never produce the same input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub world_seed: u64,
    pub tick: u64,
    pub domain: Domain,
    pub id: u64,
    /// Separates independent uses of the same `(tick, domain, id)`.
    pub salt: u32,
}

impl Key {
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

/// A block function: maps a key to one block of words. Output must never change between
/// versions, because it feeds replay and the state hash.
pub trait BlockFn {
    fn block(key: &Key) -> Block;
}

/// The generator the kernel uses.
pub type DefaultGen = ChaCha8;

/// One block of randomness and a cursor over it. One `Draws` serves all of an organism's
/// draws in a tick.
///
/// Words are consumed in order. Running past the end is a bug in the caller, as arithmetic
/// overflow is elsewhere in core, so it panics rather than wrapping or regenerating.
#[derive(Debug, Clone)]
pub struct Draws {
    block: Block,
    next: u32,
}

impl Draws {
    #[must_use]
    pub fn new<G: BlockFn>(key: &Key) -> Self {
        Self {
            block: G::block(key),
            next: 0,
        }
    }

    /// Words not yet consumed.
    #[must_use]
    pub fn remaining(&self) -> u32 {
        BLOCK_WORDS - self.next
    }

    /// # Panics
    /// If the block is used up.
    pub fn next_u32(&mut self) -> u32 {
        assert!(self.next < BLOCK_WORDS, "random block exhausted");
        let word = self.block[idx(self.next)];
        self.next += 1;
        word
    }

    /// Two words, the first as the low half.
    ///
    /// # Panics
    /// If fewer than two words remain.
    pub fn next_u64(&mut self) -> u64 {
        let lo = u64::from(self.next_u32());
        let hi = u64::from(self.next_u32());
        lo | (hi << 32)
    }
}

#[cfg(test)]
impl Draws {
    /// A cursor over a hand-written block, for tests of the sampling code.
    pub(crate) fn from_block(block: Block) -> Self {
        Self { block, next: 0 }
    }
}
