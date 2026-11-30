// expect: clippy::disallowed_types
pub fn total(map: &std::collections::HashMap<u32, u32>) -> u32 {
    let mut sum = 0;
    for (key, value) in map {
        sum += key + value;
    }
    sum
}
