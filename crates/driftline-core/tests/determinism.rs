//! The checksum must match the constant below on every platform. CI runs it
//! natively and, through `ci/check-wasm-checksum.mjs`, under wasm32.

#[path = "common/harness.rs"]
mod harness;

/// Update only for an intended change to arithmetic semantics, and update `ci/` in step.
pub const EXPECTED_CHECKSUM: u64 = 8_515_675_662_221_735_630;

#[test]
fn checksum_matches_committed_value() {
    assert_eq!(harness::checksum(), EXPECTED_CHECKSUM);
}
