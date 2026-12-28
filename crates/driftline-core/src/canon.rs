//! The canonical byte encoding of world state (design doc section 4.5): little-endian,
//! fixed-width integers, `u32` lengths, fields in declared order, no padding.
//!
//! Checkpoints and the world-state hash are both made from these bytes, so nothing here
//! depends on in-memory layout or on `usize`. [`Writer`] appends. [`Reader`] checks every
//! length against the bytes that remain and returns an error; it never panics.

use crate::genome::GenomeError;
use crate::index::idx;
use crate::micro;
use std::error::Error;
use std::fmt;

/// Why canonical bytes, or a checkpoint made from them, were rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanonError {
    /// The input ends before the declared data does.
    Truncated,
    /// The input has bytes after the declared data.
    TrailingBytes,
    /// The input does not start with the world-state magic.
    Magic,
    /// The schema version is not the one this build reads.
    Version(u32),
    /// A genome failed to decode.
    Genome(GenomeError),
    /// Two genotype entries hold the same genome.
    DuplicateGenome,
    /// A text field is not UTF-8.
    Text,
    /// The species are inconsistent with the genotype entries.
    Species,
    /// A chemical patch failed to decode.
    Patch(micro::DecodeError),
    /// Organism ids are not strictly ascending within a tile, or repeat across tiles.
    OrganismIds,
    /// More tiles, or more organisms in a tile, than the caller allows.
    Capacity,
    /// An organism's position is off its patch.
    Position,
    /// A tile's radiation flux is negative.
    RadiationFlux,
    /// An organism names a genotype that is not in the table.
    UnknownGenotype,
    /// A genotype's live count is not the number of organisms that carry it.
    LiveCount,
    /// The next entity id is not above every organism id.
    NextEntityId,
    /// The checkpoint is not a valid zstd stream.
    Compression,
    /// The checkpoint decompresses to more bytes than the caller allows.
    TooLarge,
}

impl fmt::Display for CanonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "canonical bytes are truncated"),
            Self::TrailingBytes => write!(f, "canonical bytes have trailing data"),
            Self::Magic => write!(f, "not a world state: wrong magic"),
            Self::Version(v) => write!(f, "unsupported schema version {v}"),
            Self::Genome(e) => write!(f, "invalid genome: {e}"),
            Self::DuplicateGenome => write!(f, "two genotypes hold the same genome"),
            Self::Text => write!(f, "a text field is not UTF-8"),
            Self::Species => write!(f, "species and representatives are inconsistent"),
            Self::Patch(e) => write!(f, "invalid patch: {e}"),
            Self::OrganismIds => write!(f, "organism ids are unsorted or repeated"),
            Self::Capacity => write!(f, "more tiles or organisms than allowed"),
            Self::Position => write!(f, "an organism is off its patch"),
            Self::RadiationFlux => write!(f, "a radiation flux is negative"),
            Self::UnknownGenotype => write!(f, "an organism names an unknown genotype"),
            Self::LiveCount => write!(f, "a genotype live count does not match the organisms"),
            Self::NextEntityId => write!(f, "the next entity id is already in use"),
            Self::Compression => write!(f, "checkpoint is not a valid zstd stream"),
            Self::TooLarge => write!(f, "checkpoint decompresses past the allowed size"),
        }
    }
}

impl Error for CanonError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Genome(e) => Some(e),
            Self::Patch(e) => Some(e),
            _ => None,
        }
    }
}

/// Appends canonical values to a byte buffer.
#[derive(Debug)]
pub struct Writer<'a>(&'a mut Vec<u8>);

macro_rules! put {
    ($($name:ident: $ty:ty),*) => {$(
        #[doc = concat!("Appends a little-endian `", stringify!($ty), "`.")]
        pub fn $name(&mut self, value: $ty) {
            self.0.extend_from_slice(&value.to_le_bytes());
        }
    )*};
}

impl<'a> Writer<'a> {
    /// A writer that appends to `out`.
    pub fn new(out: &'a mut Vec<u8>) -> Self {
        Self(out)
    }

    put!(u8: u8, u16: u16, u32: u32, u64: u64, i32: i32, i64: i64);

    /// Appends `bytes` behind their `u32` length.
    ///
    /// # Panics
    /// If `bytes` is longer than `u32::MAX`.
    pub fn bytes(&mut self, bytes: &[u8]) {
        self.u32(u32::try_from(bytes.len()).expect("byte string length fits u32"));
        self.0.extend_from_slice(bytes);
    }
}

/// Reads canonical values from the front of a byte slice. Every method returns
/// [`CanonError::Truncated`] rather than reading past the end.
#[derive(Debug)]
pub struct Reader<'a>(&'a [u8]);

macro_rules! get {
    ($($name:ident: $ty:ty),*) => {$(
        #[doc = concat!("Reads a little-endian `", stringify!($ty), "`.")]
        ///
        /// # Errors
        /// If too few bytes remain.
        pub fn $name(&mut self) -> Result<$ty, CanonError> {
            let (head, rest) = self.0.split_first_chunk().ok_or(CanonError::Truncated)?;
            self.0 = rest;
            Ok(<$ty>::from_le_bytes(*head))
        }
    )*};
}

impl<'a> Reader<'a> {
    /// A reader at the start of `bytes`.
    #[must_use]
    pub fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    get!(u8: u8, u16: u16, u32: u32, u64: u64, i32: i32, i64: i64);

    /// Reads the next `len` bytes.
    ///
    /// # Errors
    /// If fewer than `len` bytes remain.
    pub fn take(&mut self, len: u32) -> Result<&'a [u8], CanonError> {
        let (head, rest) = self
            .0
            .split_at_checked(idx(len))
            .ok_or(CanonError::Truncated)?;
        self.0 = rest;
        Ok(head)
    }

    /// Reads a byte string written by [`Writer::bytes`].
    ///
    /// # Errors
    /// If the length or the bytes it declares are cut short.
    pub fn bytes(&mut self) -> Result<&'a [u8], CanonError> {
        let len = self.u32()?;
        self.take(len)
    }

    /// Reads a `u32` count of items that take at least `min_bytes` each, and checks it
    /// against the bytes that remain, so a forged count cannot make the caller allocate
    /// more than the input could hold.
    ///
    /// # Errors
    /// If the count is cut short or declares more items than the remaining bytes can hold.
    pub fn count(&mut self, min_bytes: u32) -> Result<u32, CanonError> {
        let count = self.u32()?;
        let have = u64::try_from(self.0.len()).unwrap_or(u64::MAX);
        if u64::from(count) * u64::from(min_bytes) > have {
            return Err(CanonError::Truncated);
        }
        Ok(count)
    }

    /// Ends the read.
    ///
    /// # Errors
    /// [`CanonError::TrailingBytes`] if any byte was not read.
    pub fn finish(self) -> Result<(), CanonError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(CanonError::TrailingBytes)
        }
    }
}

#[cfg(test)]
mod tests;
