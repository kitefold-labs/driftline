// expect: clippy::disallowed_types
pub fn elapsed_nanos(start: std::time::Instant) -> u128 {
    start.elapsed().as_nanos()
}
