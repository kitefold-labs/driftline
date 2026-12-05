//! A local integer-only splitmix64, for test operands and random worlds. Shared by the
//! determinism harness, the integration tests and the sense-phase unit tests, each of which
//! includes this file with `#[path]` and uses only some of it.

#![allow(
    dead_code,
    reason = "each test crate that includes this uses only some methods"
)]

pub(crate) struct SplitMix64(pub(crate) u64);

impl SplitMix64 {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Low 32 bits as a signed value.
    pub(crate) fn next_i32(&mut self) -> i32 {
        i32::from_le_bytes(self.next().to_le_bytes()[..4].try_into().expect("4 bytes"))
    }

    /// A value in `0..bound`.
    pub(crate) fn below(&mut self, bound: i32) -> i32 {
        let bound = u64::try_from(bound).expect("bound is positive");
        i32::try_from(self.next() % bound).expect("below an i32 bound")
    }
}
