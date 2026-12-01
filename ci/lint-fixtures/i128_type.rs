// expect: clippy::disallowed_types
pub fn widen(x: i64) -> i128 {
    i128::from(x)
}
