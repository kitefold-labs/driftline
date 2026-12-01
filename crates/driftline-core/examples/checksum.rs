//! Builds the determinism checksum as a wasm32 module for `ci/`. Not for native use.

#[path = "../tests/common/harness.rs"]
mod harness;

/// Exported to the wasm host; the host compares it with the committed constant.
#[unsafe(no_mangle)]
pub extern "C" fn checksum() -> u64 {
    harness::checksum()
}
