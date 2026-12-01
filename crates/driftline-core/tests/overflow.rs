//! Proves overflow panics instead of wrapping, for primitive integers and for
//! the fixed-point types. CI runs this with `cargo test --release`.

use std::hint::black_box;

use driftline_core::{Fx, Wide};

#[test]
#[should_panic(expected = "attempt to add with overflow")]
fn integer_overflow_panics() {
    // black_box stops the compiler from folding the sum at compile time.
    let max = black_box(i32::MAX);
    black_box(max + 1);
}

#[test]
#[should_panic(expected = "Fx add overflow")]
fn fx_add_overflow_panics() {
    black_box(black_box(Fx::MAX) + black_box(Fx::ONE));
}

#[test]
#[should_panic(expected = "Fx sub overflow")]
fn fx_sub_overflow_panics() {
    black_box(black_box(Fx::MIN) - black_box(Fx::ONE));
}

#[test]
#[should_panic(expected = "Fx neg overflow")]
fn fx_neg_overflow_panics() {
    black_box(-black_box(Fx::MIN));
}

#[test]
#[should_panic(expected = "Fx abs overflow")]
fn fx_abs_overflow_panics() {
    black_box(black_box(Fx::MIN).abs());
}

#[test]
#[should_panic(expected = "Fx mul overflow")]
fn fx_mul_overflow_panics() {
    let big = black_box(Fx::from_int(30_000));
    black_box(big * big);
}

#[test]
#[should_panic(expected = "Fx div overflow")]
fn fx_div_overflow_panics() {
    let big = black_box(Fx::from_int(30_000));
    let tiny = black_box(Fx::from_raw(1));
    black_box(big / tiny);
}

#[test]
#[should_panic(expected = "Fx div overflow")]
fn fx_div_by_zero_panics() {
    black_box(black_box(Fx::ONE) / black_box(Fx::ZERO));
}

#[test]
#[should_panic(expected = "Fx::from_int overflow")]
fn fx_from_int_overflow_panics() {
    black_box(Fx::from_int(black_box(40_000)));
}

#[test]
#[should_panic(expected = "Wide add overflow")]
fn wide_add_overflow_panics() {
    black_box(black_box(Wide::MAX) + black_box(Wide::from_raw(1)));
}

#[test]
#[should_panic(expected = "Wide sub overflow")]
fn wide_sub_overflow_panics() {
    black_box(black_box(Wide::MIN) - black_box(Wide::from_raw(1)));
}

#[test]
#[should_panic(expected = "Wide neg overflow")]
fn wide_neg_overflow_panics() {
    black_box(-black_box(Wide::MIN));
}

#[test]
#[should_panic(expected = "Wide mul_int overflow")]
fn wide_mul_int_overflow_panics() {
    black_box(black_box(Wide::from_int(1_i64 << 40)).mul_int(black_box(1_i64 << 40)));
}

#[test]
#[should_panic(expected = "Wide::narrow overflow")]
fn wide_narrow_overflow_panics() {
    black_box(black_box(Wide::from_raw(1_i64 << 40)).narrow());
}
