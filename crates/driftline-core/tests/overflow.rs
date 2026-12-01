//! Proves overflow panics instead of wrapping, for primitive integers and for
//! the fixed-point types. CI runs this with `cargo test --release`, where both
//! would otherwise wrap silently.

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
#[should_panic(expected = "attempt to add with overflow")]
fn fx_add_overflow_panics() {
    black_box(black_box(Fx::MAX) + black_box(Fx::ONE));
}

#[test]
#[should_panic(expected = "overflow")]
fn fx_mul_overflow_panics() {
    let big = black_box(Fx::from_num(30_000));
    black_box(big * big);
}

#[test]
#[should_panic(expected = "overflow")]
fn fx_div_overflow_panics() {
    let big = black_box(Fx::from_num(30_000));
    let tiny = black_box(Fx::from_bits(1));
    black_box(big / tiny);
}

#[test]
#[should_panic(expected = "overflow")]
fn fx_from_num_overflow_panics() {
    black_box(Fx::from_num(black_box(40_000_i64)));
}

#[test]
#[should_panic(expected = "overflow")]
fn wide_mul_overflow_panics() {
    let big = black_box(Wide::from_num(1_i64 << 40));
    black_box(big * big);
}
