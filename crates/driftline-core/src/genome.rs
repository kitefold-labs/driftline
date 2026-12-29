//! `Genome`: genes sorted by `homology_id`, with a canonical encoding and BLAKE3 hash
//! (design doc sections 4.3 and 4.5).
//!
//! Encoding: a `u32` little-endian gene count, then each gene's 16 bytes, no padding.
//!
//! `distance` adds the genetic distance between genomes, `mate` and `crossover`.

use crate::gene::{GENE_BYTES, Gene, GeneError};
use std::error::Error;
use std::fmt;

mod distance;
pub use distance::{CROSSOVER_SALT, MateError, Side, crossover, genetic_distance, mate};

/// Why a genome could not be built or decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenomeError {
    /// Two genes share a homology id.
    DuplicateId(u64),
    /// Decoded genes are not in ascending id order.
    Unsorted,
    /// The input ends before the declared genes do, or lacks the count.
    Truncated,
    /// The input has bytes after the declared genes.
    TrailingBytes,
    /// A gene failed to decode.
    Gene(GeneError),
}

impl fmt::Display for GenomeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateId(id) => write!(f, "duplicate homology id {id:#x}"),
            Self::Unsorted => write!(f, "genes are not sorted by homology id"),
            Self::Truncated => write!(f, "genome bytes are truncated"),
            Self::TrailingBytes => write!(f, "genome bytes have trailing data"),
            Self::Gene(e) => write!(f, "invalid gene: {e}"),
        }
    }
}

impl Error for GenomeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Gene(e) => Some(e),
            _ => None,
        }
    }
}

/// Genes in strictly ascending `homology_id` order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Genome {
    genes: Vec<Gene>,
}

impl Genome {
    /// Sorts `genes` by homology id.
    ///
    /// # Errors
    /// [`GenomeError::DuplicateId`] if two genes share an id.
    pub fn new(mut genes: Vec<Gene>) -> Result<Self, GenomeError> {
        genes.sort_by_key(|g| g.homology_id);
        if let Some(w) = genes
            .windows(2)
            .find(|w| w[0].homology_id == w[1].homology_id)
        {
            return Err(GenomeError::DuplicateId(w[0].homology_id.0));
        }
        Ok(Self { genes })
    }

    /// The genes, in ascending id order.
    #[must_use]
    pub fn genes(&self) -> &[Gene] {
        &self.genes
    }

    /// The canonical bytes.
    ///
    /// # Panics
    /// If the genome holds more than `u32::MAX` genes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let count = u32::try_from(self.genes.len()).expect("gene count fits u32");
        let mut out = Vec::with_capacity(4 + self.genes.len() * 16);
        out.extend_from_slice(&count.to_le_bytes());
        for g in &self.genes {
            out.extend_from_slice(&g.encode());
        }
        out
    }

    /// Inverse of [`Genome::encode`]; also enforces the sorted, unique-id invariant.
    ///
    /// # Errors
    /// Truncated or over-long input, a bad gene, or ids that are unsorted or repeated.
    pub fn decode(bytes: &[u8]) -> Result<Self, GenomeError> {
        let (count, body) = bytes
            .split_first_chunk::<4>()
            .ok_or(GenomeError::Truncated)?;
        // Compare lengths before allocating, so a forged count cannot force a huge Vec.
        let want = u64::from(u32::from_le_bytes(*count)) * u64::from(GENE_BYTES);
        let have = u64::try_from(body.len()).unwrap_or(u64::MAX);
        if have < want {
            return Err(GenomeError::Truncated);
        }
        if have > want {
            return Err(GenomeError::TrailingBytes);
        }
        let genes = body
            .as_chunks::<16>()
            .0
            .iter()
            .map(|c| Gene::decode(*c))
            .collect::<Result<Vec<_>, _>>()
            .map_err(GenomeError::Gene)?;
        for w in genes.windows(2) {
            if w[0].homology_id == w[1].homology_id {
                return Err(GenomeError::DuplicateId(w[0].homology_id.0));
            }
            if w[0].homology_id > w[1].homology_id {
                return Err(GenomeError::Unsorted);
            }
        }
        Ok(Self { genes })
    }

    /// BLAKE3 of the canonical encoding. Equal genomes encode identically, so they hash
    /// identically.
    #[must_use]
    pub fn hash(&self) -> [u8; 32] {
        blake3::hash(&self.encode()).into()
    }
}

#[cfg(test)]
mod tests;
