// expect: clippy::disallowed_types
use std::hash::BuildHasher;

pub fn hash(x: u32) -> u64 {
    std::hash::RandomState::new().hash_one(x)
}
