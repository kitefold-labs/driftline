//! The Protobuf messages and Connect services of `proto/driftline/v1`, generated at
//! build time by `build.rs` (it needs `buf` on `PATH`). `driftline-core` never depends
//! on this crate.

/// Generated code, which cannot meet the workspace's doc and style lints. Allowing
/// `clippy::pedantic` also allows its deny-level `cast_*` lints in this module.
#[allow(
    missing_docs,
    unreachable_pub,
    rust_2018_idioms,
    unused_qualifications,
    clippy::pedantic
)]
mod generated {
    connectrpc::include_generated!();
}

pub use generated::driftline::v1;

#[cfg(test)]
mod tests;
