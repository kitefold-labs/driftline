//! Range limits, conversions and toward-zero rounding for `Fx` and `Wide`.
//! Expected values are written by hand, not computed with the code under test.

use driftline_core::{Fx, Wide};

fn fx(raw: i32) -> Fx {
    Fx::from_raw(raw)
}

#[test]
fn constants_and_range_limits() {
    assert_eq!(Fx::ONE.to_raw(), 65_536);
    assert_eq!(Fx::MAX.to_raw(), 2_147_483_647);
    assert_eq!(Fx::MIN.to_raw(), -2_147_483_648);
    assert_eq!(Wide::ONE.to_raw(), 65_536);
    assert_eq!(Wide::MAX.to_int(), 140_737_488_355_327); // 2^47 - 1
    assert_eq!(Wide::MIN.to_int(), -140_737_488_355_328); // -2^47
}

#[test]
fn from_int_limits() {
    assert_eq!(Fx::checked_from_int(32_767), Some(fx(2_147_418_112)));
    assert_eq!(Fx::checked_from_int(-32_768), Some(Fx::MIN));
    assert_eq!(Fx::checked_from_int(32_768), None);
    assert_eq!(Fx::checked_from_int(-32_769), None);
    assert_eq!(Wide::checked_from_int(1 << 47), None);
    assert_eq!(
        Wide::checked_from_int((1 << 47) - 1).map(Wide::to_int),
        Some((1 << 47) - 1)
    );
    assert_eq!(Wide::checked_from_int(-(1 << 47)), Some(Wide::MIN));
}

#[test]
fn to_int_rounds_toward_zero() {
    assert_eq!(fx(65_535).to_int(), 0);
    assert_eq!(fx(-65_535).to_int(), 0);
    assert_eq!(fx(-65_536).to_int(), -1);
    assert_eq!(fx(-65_537).to_int(), -1);
    assert_eq!(fx(131_071).to_int(), 1);
    assert_eq!(Fx::MAX.to_int(), 32_767);
    assert_eq!(Fx::MIN.to_int(), -32_768);
    assert_eq!(Wide::from_raw(-65_537).to_int(), -1);
}

#[test]
fn mul_rounds_toward_zero_for_every_sign_pair() {
    // 0.5 * raw 1 = 0.5 raw units: truncates to 0, never to -1.
    let half = fx(32_768);
    assert_eq!(half * fx(1), fx(0));
    assert_eq!(half * fx(-1), fx(0));
    assert_eq!(-half * fx(1), fx(0));
    assert_eq!(-half * fx(-1), fx(0));
    // 0.5 * raw 3 = 1.5 raw units: 1 and -1, not 1 and -2.
    assert_eq!(half * fx(3), fx(1));
    assert_eq!(half * fx(-3), fx(-1));
    assert_eq!(-half * fx(3), fx(-1));
    assert_eq!(-half * fx(-3), fx(1));
    // Exact products stay exact.
    assert_eq!(Fx::from_int(3) * Fx::from_int(-4), Fx::from_int(-12));
    assert_eq!(Fx::ONE * Fx::MAX, Fx::MAX);
    assert_eq!(Fx::ONE * Fx::MIN, Fx::MIN);
}

#[test]
fn mul_range_limits() {
    // 181 * 181 = 32761 fits; 182 * 182 = 33124 does not.
    assert_eq!(Fx::from_int(181) * Fx::from_int(181), Fx::from_int(32_761));
    assert_eq!(Fx::from_int(182).checked_mul(Fx::from_int(182)), None);
    // -32768 * 1 fits exactly; -32768 * -1 does not.
    assert_eq!(Fx::MIN.checked_mul(Fx::ONE), Some(Fx::MIN));
    assert_eq!(Fx::MIN.checked_mul(-Fx::ONE), None);
    assert_eq!(Fx::MIN.checked_mul(Fx::MIN), None);
}

#[test]
fn div_rounds_toward_zero_for_every_sign_pair() {
    // 1 raw / 2.0 = 0.5 raw units.
    let two = Fx::from_int(2);
    assert_eq!(fx(1) / two, fx(0));
    assert_eq!(fx(-1) / two, fx(0));
    assert_eq!(fx(1) / -two, fx(0));
    assert_eq!(fx(-1) / -two, fx(0));
    // 1.0 / 3.0 = 21845.33 raw units.
    assert_eq!(Fx::ONE / Fx::from_int(3), fx(21_845));
    assert_eq!(-Fx::ONE / Fx::from_int(3), fx(-21_845));
    assert_eq!(Fx::ONE / -Fx::from_int(3), fx(-21_845));
    assert_eq!(-Fx::ONE / -Fx::from_int(3), fx(21_845));
}

#[test]
fn div_range_limits() {
    assert_eq!(Fx::MIN.checked_div(Fx::ONE), Some(Fx::MIN));
    assert_eq!(Fx::MIN.checked_div(-Fx::ONE), None); // i32::MIN / -1
    assert_eq!(Fx::ONE.checked_div(Fx::ZERO), None);
    assert_eq!(Fx::MAX.checked_div(fx(1)), None);
    assert_eq!(Fx::ONE.checked_div(fx(2)), None); // 1.0 / 2 raw = 32768.0
    assert_eq!(Fx::ONE / fx(32_768), Fx::from_int(2));
}

#[test]
fn add_sub_neg_abs_edges() {
    assert_eq!(Fx::MAX + fx(0), Fx::MAX);
    assert_eq!(Fx::MAX.checked_add(fx(1)), None);
    assert_eq!(Fx::MIN.checked_sub(fx(1)), None);
    assert_eq!(Fx::MIN.checked_add(Fx::MAX), Some(fx(-1)));
    assert_eq!(Fx::MIN.checked_neg(), None);
    assert_eq!(Fx::MIN.checked_abs(), None);
    assert_eq!(fx(i32::MIN + 1).abs(), Fx::MAX);
    assert_eq!(Wide::MAX.checked_add(Wide::from_raw(1)), None);
    assert_eq!(Wide::MIN.checked_sub(Wide::from_raw(1)), None);
    assert_eq!(Wide::MIN.checked_neg(), None);
    assert_eq!(Wide::MIN.checked_abs(), None);
    assert_eq!(Wide::from_raw(i64::MIN + 1).abs(), Wide::MAX);
}

#[test]
fn widen_and_narrow() {
    assert_eq!(Fx::MIN.widen().to_raw(), i64::from(i32::MIN));
    assert_eq!(Fx::MAX.widen().narrow(), Fx::MAX);
    assert_eq!(
        Wide::from_raw(i64::from(i32::MAX) + 1).checked_narrow(),
        None
    );
    assert_eq!(
        Wide::from_raw(i64::from(i32::MIN) - 1).checked_narrow(),
        None
    );
    assert_eq!(Wide::from_raw(-7).narrow(), fx(-7));
}

#[test]
fn wide_sums_fx_values_exactly() {
    let mut total = Wide::ZERO;
    for _ in 0..4 {
        total += Fx::MAX.widen();
    }
    assert_eq!(total.to_raw(), 4 * 2_147_483_647);
    total -= Fx::MAX.widen();
    assert_eq!(total.to_raw(), 3 * 2_147_483_647);
}

#[test]
fn mul_int_scales_exactly() {
    assert_eq!(
        Wide::from_raw(-3).checked_mul_int(5),
        Some(Wide::from_raw(-15))
    );
    assert_eq!(Wide::MAX.checked_mul_int(2), None);
}

#[test]
fn ordering_follows_value() {
    assert!(Fx::MIN < fx(-1) && fx(-1) < Fx::ZERO && Fx::ZERO < fx(1) && fx(1) < Fx::MAX);
    assert!(Wide::MIN < Wide::ZERO && Wide::ZERO < Wide::MAX);
}

#[test]
fn mul_int_matches_i64_checked_mul() {
    // `mul_int` avoids i64::checked_mul (it is 128-bit on wasm32), so compare against it here.
    let edges = [
        0,
        1,
        -1,
        2,
        -2,
        3,
        i64::from(u32::MAX),
        i64::from(u32::MAX) + 1,
        -i64::from(u32::MAX),
        1 << 31,
        1 << 32,
        -(1 << 32),
        (1 << 62) - 1,
        1 << 62,
        -(1 << 62),
        i64::MAX,
        i64::MAX - 1,
        i64::MIN,
        i64::MIN + 1,
    ];
    for a in edges {
        for b in edges {
            assert_eq!(
                Wide::from_raw(a).checked_mul_int(b).map(Wide::to_raw),
                a.checked_mul(b),
                "{a} * {b}"
            );
        }
    }
}

#[test]
fn compound_assignment_matches_the_operators() {
    let mut a = fx(100);
    a += fx(23);
    assert_eq!(a, fx(123));
    a -= fx(200);
    assert_eq!(a, fx(-77));
    let mut w = Wide::from_raw(5);
    w += Wide::from_raw(-8);
    assert_eq!(w, Wide::from_raw(-3));
    w -= Wide::from_raw(4);
    assert_eq!(w, Wide::from_raw(-7));
}
