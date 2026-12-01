//! The checksum must match the constant below on every platform. CI runs it
//! natively and, through `ci/check-wasm-checksum.mjs`, under wasm32.

#[path = "common/harness.rs"]
mod harness;

/// Update only for an intended change to arithmetic semantics. `ci/check-wasm-checksum.mjs`
/// reads this constant from here, so nothing in `ci/` needs changing with it.
pub const EXPECTED_CHECKSUM: u64 = 14_254_896_012_221_965_974;

#[test]
fn checksum_matches_committed_value() {
    assert_eq!(harness::checksum(), EXPECTED_CHECKSUM);
}
