// expect: clippy::disallowed_methods
// A suffixed literal makes a float without naming f64, so only the method ban sees this.
pub fn gain() -> bool {
    0.7_f64.sin() > 0.5
}
