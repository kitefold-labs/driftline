// expect: clippy::cast_possible_truncation
pub fn narrow(x: i64) -> i16 {
    x as i16
}
