//! Tests for `MicroPatch`: storage, conservative diffusion, decomposition and encoding.

use driftline_core::index::idx;
use driftline_core::micro::{CELLS, DecodeError, Element, MAX_DIFFUSION_RATE, Pool, SIDE};
use driftline_core::{Fx, MicroPatch, Wide};

const C: Element = Element::Carbon;
const N: Element = Element::Nitrogen;
const P: Element = Element::Phosphorus;

fn fx(raw: i32) -> Fx {
    Fx::from_raw(raw)
}

fn at(p: &MicroPatch, pool: Pool, e: Element, x: u32, y: u32) -> Fx {
    p.get(pool, e, x, y).expect("cell in bounds")
}

#[allow(clippy::many_single_char_names)] // mirrors MicroPatch::set's parameters
fn put(p: &mut MicroPatch, pool: Pool, e: Element, x: u32, y: u32, v: Fx) {
    p.set(pool, e, x, y, v).expect("cell in bounds");
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A raw value in `0..bound`.
    fn below(&mut self, bound: u32) -> i32 {
        i32::try_from(self.next() % u64::from(bound)).expect("below a u32 bound")
    }
}

/// Fills every field with values below 100 whole units, so sums stay far inside `Fx`.
fn random_patch(seed: u64) -> MicroPatch {
    let mut rng = SplitMix64(seed);
    let mut p = MicroPatch::new();
    for pool in [Pool::Inorganic, Pool::Detritus] {
        for e in Element::ALL {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    put(&mut p, pool, e, x, y, fx(rng.below(100 << 16)));
                }
            }
        }
    }
    p
}

fn totals(p: &MicroPatch) -> [Wide; 3] {
    Element::ALL.map(|e| p.total(e))
}

#[test]
fn new_patch_is_empty_and_accessors_are_bounds_checked() {
    let mut p = MicroPatch::new();
    assert_eq!(p.total(C), Wide::ZERO);
    assert_eq!(p.get(Pool::Inorganic, C, SIDE, 0), None);
    assert_eq!(p.get(Pool::Inorganic, C, 0, SIDE), None);
    assert_eq!(p.set(Pool::Inorganic, C, SIDE, 0, Fx::ONE), None);
    assert_eq!(p.total(C), Wide::ZERO);
    put(&mut p, Pool::Detritus, N, SIDE - 1, SIDE - 1, fx(7));
    assert_eq!(at(&p, Pool::Detritus, N, SIDE - 1, SIDE - 1), fx(7));
    // Other fields and cells are untouched.
    assert_eq!(at(&p, Pool::Detritus, P, SIDE - 1, SIDE - 1), Fx::ZERO);
    assert_eq!(at(&p, Pool::Inorganic, N, SIDE - 1, SIDE - 1), Fx::ZERO);
    assert_eq!(at(&p, Pool::Detritus, N, 0, SIDE - 1), Fx::ZERO);
}

#[test]
fn total_sums_both_pools_of_one_element() {
    let mut p = MicroPatch::new();
    put(&mut p, Pool::Inorganic, P, 3, 4, fx(100));
    put(&mut p, Pool::Detritus, P, 100, 4, fx(23));
    put(&mut p, Pool::Detritus, C, 0, 0, fx(1000));
    assert_eq!(p.total(P), Wide::from_raw(123));
    assert_eq!(p.total(C), Wide::from_raw(1000));
    assert_eq!(p.total(N), Wide::ZERO);
}

#[test]
fn point_source_spreads_to_its_four_neighbours() {
    let mut p = MicroPatch::new();
    put(&mut p, Pool::Inorganic, C, 10, 10, Fx::from_int(16));
    p.diffuse(MAX_DIFFUSION_RATE);
    // Each edge moves 16 * 1/8 = 2; the source keeps 8.
    assert_eq!(at(&p, Pool::Inorganic, C, 10, 10), Fx::from_int(8));
    for (x, y) in [(9, 10), (11, 10), (10, 9), (10, 11)] {
        assert_eq!(at(&p, Pool::Inorganic, C, x, y), Fx::from_int(2));
    }
    assert_eq!(at(&p, Pool::Inorganic, C, 11, 11), Fx::ZERO);
    // Other elements and detritus do not move.
    assert_eq!(p.total(N), Wide::ZERO);
}

#[test]
fn diffusion_rounds_each_flux_toward_zero_and_keeps_the_remainder() {
    let mut p = MicroPatch::new();
    // 15 raw * 1/8 = 1.875 -> 1 per edge; source keeps 11, and the sum is still 15.
    put(&mut p, Pool::Inorganic, C, 5, 5, fx(15));
    p.diffuse(MAX_DIFFUSION_RATE);
    assert_eq!(at(&p, Pool::Inorganic, C, 5, 5), fx(11));
    assert_eq!(at(&p, Pool::Inorganic, C, 6, 5), fx(1));
    assert_eq!(p.total(C), Wide::from_raw(15));
    // A difference too small to move one raw unit (below 1 / rate = 8) moves nothing.
    let mut q = MicroPatch::new();
    put(&mut q, Pool::Inorganic, C, 5, 5, fx(7));
    q.diffuse(MAX_DIFFUSION_RATE);
    assert_eq!(at(&q, Pool::Inorganic, C, 5, 5), fx(7));
}

/// At the maximum rate a checkerboard, the pattern most prone to overshoot, flattens in
/// one tick instead of swapping its two values for ever (as it would at 1/4).
#[test]
fn checkerboard_smooths_at_the_maximum_rate() {
    let mut p = MicroPatch::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let v = if (x + y) % 2 == 0 { 16 } else { 0 };
            put(&mut p, Pool::Inorganic, C, x, y, Fx::from_int(v));
        }
    }
    let want = p.total(C);
    p.diffuse(MAX_DIFFUSION_RATE);
    // An interior cell has four edges of 16 * 1/8 = 2: 16 - 8 and 0 + 8.
    assert_eq!(at(&p, Pool::Inorganic, C, 50, 50), Fx::from_int(8));
    assert_eq!(at(&p, Pool::Inorganic, C, 51, 50), Fx::from_int(8));
    assert_eq!(p.total(C), want);
}

/// The snapshot buffer is working storage, not state.
#[test]
fn equality_and_encoding_ignore_diffusion_scratch() {
    let mut p = random_patch(5);
    p.diffuse(fx(8_000));
    let mut bytes = Vec::new();
    p.encode(&mut bytes);
    let fresh = MicroPatch::decode(&bytes).unwrap();
    assert_eq!(p, fresh);
    let (mut a, mut b) = (p, fresh);
    a.diffuse(fx(8_000));
    b.diffuse(fx(8_000));
    assert_eq!(a, b);
}

#[test]
fn edges_are_closed() {
    let mut p = MicroPatch::new();
    for (x, y) in [(0, 0), (SIDE - 1, SIDE - 1)] {
        put(&mut p, Pool::Inorganic, C, x, y, Fx::from_int(16));
    }
    p.diffuse(MAX_DIFFUSION_RATE);
    // A corner has two edges: it keeps 16 - 2 * 2.
    assert_eq!(at(&p, Pool::Inorganic, C, 0, 0), Fx::from_int(12));
    assert_eq!(
        at(&p, Pool::Inorganic, C, SIDE - 1, SIDE - 1),
        Fx::from_int(12)
    );
    assert_eq!(p.total(C), Wide::from_int(32));
    // The right column does not wrap to the next row's left column.
    let mut q = MicroPatch::new();
    put(&mut q, Pool::Inorganic, C, SIDE - 1, 3, Fx::from_int(16));
    q.diffuse(MAX_DIFFUSION_RATE);
    assert_eq!(at(&q, Pool::Inorganic, C, 0, 3), Fx::ZERO);
    assert_eq!(at(&q, Pool::Inorganic, C, 0, 4), Fx::ZERO);
}

#[test]
fn diffusion_uses_a_start_of_step_snapshot() {
    // A uniform field has no gradient, so nothing moves whatever the visit order.
    let mut p = MicroPatch::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            put(&mut p, Pool::Inorganic, C, x, y, Fx::from_int(5));
        }
    }
    let before = p.clone();
    p.diffuse(MAX_DIFFUSION_RATE);
    assert_eq!(p, before);
}

#[test]
fn rate_zero_changes_nothing_and_bad_rates_panic() {
    let mut p = random_patch(1);
    let before = p.clone();
    p.diffuse(Fx::ZERO);
    assert_eq!(p, before);
    for bad in [fx(MAX_DIFFUSION_RATE.to_raw() + 1), fx(-1)] {
        let mut q = before.clone();
        assert!(std::panic::catch_unwind(move || q.diffuse(bad)).is_err());
    }
}

#[test]
fn random_fields_conserve_every_element_each_tick() {
    for seed in 0..3 {
        let mut p = random_patch(seed);
        let want = totals(&p);
        for tick in 0..50 {
            p.diffuse(fx(8_000));
            assert_eq!(totals(&p), want, "seed {seed} tick {tick}");
        }
    }
}

#[test]
fn diffusion_never_makes_a_pool_negative() {
    // Worst case for overdraw: isolated full cells on a zero background, at the largest rate.
    let mut p = MicroPatch::new();
    for y in (1..SIDE).step_by(2) {
        for x in (1..SIDE).step_by(2) {
            put(&mut p, Pool::Inorganic, C, x, y, Fx::from_int(1000));
        }
    }
    for _ in 0..20 {
        p.diffuse(MAX_DIFFUSION_RATE);
        for y in 0..SIDE {
            for x in 0..SIDE {
                assert!(at(&p, Pool::Inorganic, C, x, y) >= Fx::ZERO);
            }
        }
    }
}

#[test]
fn decomposition_moves_a_rounded_share_and_keeps_the_remainder() {
    let mut p = MicroPatch::new();
    put(&mut p, Pool::Detritus, C, 1, 1, Fx::from_int(10));
    put(&mut p, Pool::Inorganic, C, 1, 1, Fx::from_int(1));
    put(&mut p, Pool::Detritus, N, 2, 2, fx(7));
    p.decompose(fx(Fx::ONE.to_raw() / 4));
    assert_eq!(at(&p, Pool::Detritus, C, 1, 1), fx(491_520));
    assert_eq!(at(&p, Pool::Inorganic, C, 1, 1), fx(65_536 + 163_840));
    // 7 raw * 1/4 = 1.75 -> 1 moves, 6 stays.
    assert_eq!(at(&p, Pool::Inorganic, N, 2, 2), fx(1));
    assert_eq!(at(&p, Pool::Detritus, N, 2, 2), fx(6));
}

#[test]
fn decomposition_rate_zero_changes_nothing_and_one_moves_everything() {
    let mut p = random_patch(2);
    let before = p.clone();
    p.decompose(Fx::ZERO);
    assert_eq!(p, before);
    p.decompose(Fx::ONE);
    for e in Element::ALL {
        for y in 0..SIDE {
            for x in 0..SIDE {
                assert_eq!(at(&p, Pool::Detritus, e, x, y), Fx::ZERO);
                assert_eq!(
                    at(&p, Pool::Inorganic, e, x, y),
                    at(&before, Pool::Inorganic, e, x, y) + at(&before, Pool::Detritus, e, x, y)
                );
            }
        }
    }
    assert_eq!(totals(&p), totals(&before));
}

#[test]
fn diffusion_and_decomposition_together_conserve_totals() {
    let mut p = random_patch(3);
    let want = totals(&p);
    for tick in 0..30 {
        p.diffuse(MAX_DIFFUSION_RATE);
        p.decompose(fx(3_277));
        assert_eq!(totals(&p), want, "tick {tick}");
    }
}

#[test]
fn encoding_layout_is_pinned() {
    let mut p = MicroPatch::new();
    put(&mut p, Pool::Inorganic, C, 0, 0, fx(0x0102_0304));
    put(&mut p, Pool::Inorganic, P, 1, 0, fx(5));
    put(&mut p, Pool::Detritus, C, 0, 1, fx(6));
    put(&mut p, Pool::Detritus, P, SIDE - 1, SIDE - 1, fx(7));
    let mut out = Vec::new();
    p.encode(&mut out);
    let cells = CELLS;
    assert_eq!(out.len(), idx(4 + 6 * cells * 4));
    // Prefix: 6 * 16384 = 98304 = 0x0001_8000, little-endian.
    assert_eq!(out[..4], [0x00, 0x80, 0x01, 0x00]);
    // Field 0 (inorganic C), cell 0.
    assert_eq!(out[4..8], [0x04, 0x03, 0x02, 0x01]);
    let word = |field: u32, cell: u32| idx(4 + (field * cells + cell) * 4);
    // Field 2 (inorganic P), cell 1.
    assert_eq!(out[word(2, 1)..word(2, 1) + 4], [5, 0, 0, 0]);
    // Field 3 (detritus C), cell (0, 1) = 128.
    assert_eq!(out[word(3, 128)..word(3, 128) + 4], [6, 0, 0, 0]);
    // Field 5 (detritus P), last cell.
    assert_eq!(
        out[word(5, cells - 1)..word(5, cells - 1) + 4],
        [7, 0, 0, 0]
    );
    // Nothing else is written: 2 prefix bytes, 4 for the first value, 3 single-byte values.
    assert_eq!(out.iter().filter(|b| **b != 0).count(), 9);
}

#[test]
fn encoding_round_trips() {
    let mut p = random_patch(4);
    p.diffuse(fx(7_000));
    let mut out = Vec::new();
    p.encode(&mut out);
    assert_eq!(MicroPatch::decode(&out), Ok(p));
}

#[test]
fn decode_rejects_malformed_input_without_panicking() {
    let mut good = Vec::new();
    MicroPatch::new().encode(&mut good);
    assert_eq!(MicroPatch::decode(&[]), Err(DecodeError::Length));
    assert_eq!(MicroPatch::decode(&good[..3]), Err(DecodeError::Length));
    assert_eq!(
        MicroPatch::decode(&good[..good.len() - 1]),
        Err(DecodeError::Length)
    );
    let mut long = good.clone();
    long.push(0);
    assert_eq!(MicroPatch::decode(&long), Err(DecodeError::Length));
    let mut bad_prefix = good.clone();
    bad_prefix[0] = 1;
    assert_eq!(MicroPatch::decode(&bad_prefix), Err(DecodeError::Prefix));
    let mut negative = good;
    negative[7] = 0x80;
    assert_eq!(MicroPatch::decode(&negative), Err(DecodeError::Negative));
}

#[test]
fn default_is_empty_and_decode_errors_explain_themselves() {
    assert_eq!(MicroPatch::default(), MicroPatch::new());
    for (err, text) in [
        (DecodeError::Length, "wrong byte length"),
        (DecodeError::Prefix, "length prefix is wrong"),
        (DecodeError::Negative, "negative pool"),
    ] {
        assert!(err.to_string().contains(text), "{err}");
    }
}
