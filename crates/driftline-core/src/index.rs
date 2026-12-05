//! The one place in core that names `usize`.

/// Converts a stored fixed-width index into a slice index.
///
/// State holds `u32` indices so its layout is the same on every platform.
#[allow(clippy::disallowed_types)]
#[must_use]
pub const fn idx(i: u32) -> usize {
    // Lossless: every supported target (x86_64, ARM64, wasm32) has at least 32-bit pointers.
    i as usize
}
