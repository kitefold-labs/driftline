// expect: clippy::disallowed_methods
// The type ban is switched off here to show the method ban bites on its own.
#[allow(clippy::disallowed_types)]
pub fn total(set: &std::collections::HashSet<u32>) -> u32 {
    set.iter().sum()
}
