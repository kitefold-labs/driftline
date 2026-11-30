// expect: clippy::disallowed_types
pub fn total(set: &std::collections::HashSet<u32>) -> u32 {
    let mut sum = 0;
    for value in set {
        sum += value;
    }
    sum
}
