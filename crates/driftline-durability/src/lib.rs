//! Durability for a Driftline world: a perturbation write-ahead log, checkpoints, the hash
//! chain log and crash recovery (design doc section 4.5).
//!
//! The pure parts, which need no files, live in `driftline-core`: the perturbation type,
//! the per-tile hash and chained root, the epoch record and the replay verifier. This crate
//! does the file I/O around them. It depends on core only, and core never depends on it.
//!
//! See [`Durable`] for how a run is written and [`recover()`] for how it is resumed.

pub mod durable;
pub mod log;
pub mod recover;
pub mod store;
pub mod wal;

pub use durable::{CHECKPOINT_EVERY, Config, Durable, DurableError, Request, Shape};
pub use recover::{Recovery, Replayed, recover, replay_dir};
pub use wal::{Wal, WalError};
