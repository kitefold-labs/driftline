// expect: clippy::float_arithmetic
pub fn scaled() -> bool {
    let x = 1.5;
    x * 2.0 > 2.5
}
