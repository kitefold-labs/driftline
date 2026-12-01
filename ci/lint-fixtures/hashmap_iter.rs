// expect: clippy::disallowed_methods
// The type ban is switched off here to show the method ban bites on its own,
// as it must when a map's type is inferred and never named.
#[allow(clippy::disallowed_types)]
pub fn total(map: &std::collections::HashMap<u32, u32>) -> u32 {
    map.values().sum()
}
