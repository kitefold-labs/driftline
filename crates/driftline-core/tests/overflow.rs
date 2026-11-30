//! Proves integer overflow panics instead of wrapping. CI runs this with
//! `cargo test --release`, where Rust would otherwise wrap silently.

use std::hint::black_box;

#[test]
#[should_panic(expected = "attempt to add with overflow")]
fn integer_overflow_panics() {
    // black_box stops the compiler from folding the sum at compile time.
    let max = black_box(i32::MAX);
    black_box(max + 1);
}
