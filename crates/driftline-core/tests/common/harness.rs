//! Cross-platform determinism harness, shared by the native test and the wasm32
//! build. It runs every `Fx`/`Wide` operation on pseudo-random operands and folds
//! the results into one checksum, which must be identical on every platform.
//!
//! The generator is a local integer-only splitmix64, not the production PRNG.

use driftline_core::{Fx, Table, Wide, activation};

/// Number of operand pairs folded into the checksum.
pub const ROUNDS: u32 = 20_000;

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Low 32 bits as a signed value.
    fn next_i32(&mut self) -> i32 {
        i32::from_le_bytes(self.next().to_le_bytes()[..4].try_into().expect("4 bytes"))
    }
}

/// FNV-1a over 64-bit words.
struct Fnv(u64);

impl Fnv {
    fn word(&mut self, w: u64) {
        for byte in w.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3);
        }
    }

    /// Folds an optional signed result; `None` and `Some(0)` hash differently.
    fn opt(&mut self, v: Option<i64>) {
        match v {
            Some(x) => {
                self.word(1);
                self.word(u64::from_le_bytes(x.to_le_bytes()));
            }
            None => self.word(0),
        }
    }
}

const SAMPLES: [Fx; 5] = [
    Fx::from_raw(-65_536),
    Fx::from_raw(-1),
    Fx::from_raw(30_001),
    Fx::from_raw(20_000),
    Fx::from_raw(65_536),
];

pub fn checksum() -> u64 {
    let table = Table::new(Fx::from_raw(-65_536), 15, &SAMPLES[..5]);
    let mut rng = SplitMix64(0x0D21_F71E_5EED_0001);
    let mut h = Fnv(0xCBF2_9CE4_8422_2325);
    for round in 0..ROUNDS {
        // Alternate full-range operands (mostly overflow) with small ones (mostly fit).
        let (a, b) = if round % 2 == 0 {
            (rng.next_i32(), rng.next_i32())
        } else {
            (rng.next_i32() >> 14, rng.next_i32() >> 14)
        };
        let (x, y) = (Fx::from_raw(a), Fx::from_raw(b));
        h.opt(x.checked_add(y).map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_sub(y).map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_mul(y).map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_div(y).map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_neg().map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_abs().map(|v| i64::from(v.to_raw())));
        h.opt(Some(i64::from(x.to_int())));
        h.opt(Some(i64::from(activation(x).to_raw())));
        h.opt(Some(i64::from(table.lookup(x).to_raw())));

        let w = Wide::from_raw((i64::from(a) << 20) ^ i64::from(b));
        let v = Wide::from_raw(i64::from(b) << 18);
        h.opt(w.checked_add(v).map(Wide::to_raw));
        h.opt(w.checked_sub(v).map(Wide::to_raw));
        h.opt(w.checked_neg().map(Wide::to_raw));
        h.opt(w.checked_mul_int(i64::from(b)).map(Wide::to_raw));
        // A multiplier past 2^32 reaches the high-half branches of checked_mul_int.
        h.opt(v.checked_mul_int(i64::from(a) << 16).map(Wide::to_raw));
        h.opt(w.checked_mul_int(i64::from(a) << 32).map(Wide::to_raw));
        h.opt(Some(w.to_int()));
        h.opt(w.checked_narrow().map(|v| i64::from(v.to_raw())));
        h.opt(Some(x.widen().to_raw()));
        // Whole-number conversions, so the wasm32 scan covers them too.
        h.opt(Fx::checked_from_int(b >> 14).map(|v| i64::from(v.to_raw())));
        h.opt(Wide::checked_from_int(i64::from(a) << 18).map(Wide::to_raw));
    }
    h.0
}
