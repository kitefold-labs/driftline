//! `Gene`: a 16-byte unit of heredity (design doc section 4.3).
//!
//! Canonical encoding: `homology_id` then the payload, both `u64` little-endian. Payload
//! bits 0-7 are the kind, bits 8-15 the expression condition and bits 16-63 the parameters.
//! This layout is stored in checkpoints, so it is frozen; a golden-bytes test pins it.

use crate::index::idx;
use crate::rng::{ChaCha8, Draws, Key};
use std::error::Error;
use std::fmt;

/// Bytes in an encoded gene.
pub const GENE_BYTES: u32 = 16;

/// Parameters occupy the top 48 payload bits.
pub(crate) const PARAM_BITS: u32 = 48;
const PARAM_MASK: u64 = (1 << PARAM_BITS) - 1;

/// Identifies a gene across genomes and generations. Created once, when the gene first
/// arises; copies and point mutations keep it, a duplicate gets a new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HomologyId(pub u64);

impl HomologyId {
    /// The id for a gene created by the event `key` names: the first word pair of that
    /// key's random stream, so it is reproducible and needs no global counter. Give a
    /// duplicated gene a different `salt` to get a new id.
    #[must_use]
    pub fn from_event(key: &Key) -> Self {
        Self(Draws::new::<ChaCha8>(key).next_u64())
    }
}

/// What a gene does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum GeneKind {
    /// Chemical sensor.
    ChemicalSensor = 0,
    /// Flagellum.
    Flagellum = 1,
    /// Uptake.
    Uptake = 2,
    /// Digestive.
    Digestive = 3,
    /// Armor.
    Armor = 4,
    /// Phototroph.
    Phototroph = 5,
    /// Chemosynthetic.
    Chemosynthetic = 6,
    /// Nitrogen fixation.
    NitrogenFixation = 7,
    /// Aerobic respiration.
    AerobicRespiration = 8,
    /// Radiation repair.
    RadiationRepair = 9,
    /// Adhesion.
    Adhesion = 10,
    /// Propagule.
    Propagule = 11,
    /// Signal emitter.
    SignalEmitter = 12,
    /// Neural connection; parameters are `(source_node, target_node, weight)`.
    Connection = 13,
    /// Neural node bias; parameters are `(node, bias)`.
    NodeBias = 14,
}

impl GeneKind {
    /// Every kind, in code order.
    pub const ALL: [Self; 15] = [
        Self::ChemicalSensor,
        Self::Flagellum,
        Self::Uptake,
        Self::Digestive,
        Self::Armor,
        Self::Phototroph,
        Self::Chemosynthetic,
        Self::NitrogenFixation,
        Self::AerobicRespiration,
        Self::RadiationRepair,
        Self::Adhesion,
        Self::Propagule,
        Self::SignalEmitter,
        Self::Connection,
        Self::NodeBias,
    ];

    fn from_code(code: u8) -> Result<Self, GeneError> {
        Self::ALL
            .iter()
            .copied()
            .find(|k| *k as u8 == code)
            .ok_or(GeneError::UnknownKind(code))
    }
}

/// When a gene is expressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Condition {
    /// Always.
    Always = 0,
    /// When bonded.
    Bonded = 1,
    /// When on a cluster surface.
    Surface = 2,
    /// When in a cluster interior.
    Interior = 3,
}

impl Condition {
    /// Every condition, in code order.
    pub const ALL: [Self; 4] = [Self::Always, Self::Bonded, Self::Surface, Self::Interior];

    fn from_code(code: u8) -> Result<Self, GeneError> {
        Self::ALL
            .iter()
            .copied()
            .find(|c| *c as u8 == code)
            .ok_or(GeneError::UnknownCondition(code))
    }
}

/// Why a gene could not be built or decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneError {
    /// The kind byte names no kind.
    UnknownKind(u8),
    /// The condition byte names no condition.
    UnknownCondition(u8),
    /// Parameters use more than 48 bits.
    ParamsTooWide(u64),
}

impl fmt::Display for GeneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKind(c) => write!(f, "unknown gene kind {c}"),
            Self::UnknownCondition(c) => write!(f, "unknown expression condition {c}"),
            Self::ParamsTooWide(p) => write!(f, "gene parameters {p:#x} exceed 48 bits"),
        }
    }
}

impl Error for GeneError {}

/// One gene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gene {
    /// Identity across genomes; the genome's sort key.
    pub homology_id: HomologyId,
    /// What the gene does.
    pub kind: GeneKind,
    /// When it is expressed.
    pub condition: Condition,
    params: u64,
}

impl Gene {
    /// A gene with raw parameters.
    ///
    /// # Errors
    /// [`GeneError::ParamsTooWide`] if `params` needs more than 48 bits.
    pub fn new(
        homology_id: HomologyId,
        kind: GeneKind,
        condition: Condition,
        params: u64,
    ) -> Result<Self, GeneError> {
        if params > PARAM_MASK {
            return Err(GeneError::ParamsTooWide(params));
        }
        Ok(Self {
            homology_id,
            kind,
            condition,
            params,
        })
    }

    /// A neural connection. `weight` is a raw 16-bit fixed-point value.
    #[must_use]
    pub fn connection(
        homology_id: HomologyId,
        condition: Condition,
        source_node: u8,
        target_node: u8,
        weight: i16,
    ) -> Self {
        let params = u64::from(source_node)
            | u64::from(target_node) << 8
            | u64::from(u16::from_le_bytes(weight.to_le_bytes())) << 16;
        Self {
            homology_id,
            kind: GeneKind::Connection,
            condition,
            params,
        }
    }

    /// A neural node bias. `bias` is a raw 16-bit fixed-point value.
    #[must_use]
    pub fn node_bias(homology_id: HomologyId, condition: Condition, node: u8, bias: i16) -> Self {
        let params = u64::from(node) | u64::from(u16::from_le_bytes(bias.to_le_bytes())) << 8;
        Self {
            homology_id,
            kind: GeneKind::NodeBias,
            condition,
            params,
        }
    }

    /// The raw 48-bit parameters.
    #[must_use]
    pub fn params(&self) -> u64 {
        self.params
    }

    /// `(source_node, target_node, weight)` if this is a connection gene.
    #[must_use]
    pub fn connection_params(&self) -> Option<(u8, u8, i16)> {
        (self.kind == GeneKind::Connection).then(|| {
            let b = self.params.to_le_bytes();
            (b[0], b[1], i16::from_le_bytes([b[2], b[3]]))
        })
    }

    /// `(node, bias)` if this is a node-bias gene.
    #[must_use]
    pub fn node_bias_params(&self) -> Option<(u8, i16)> {
        (self.kind == GeneKind::NodeBias).then(|| {
            let b = self.params.to_le_bytes();
            (b[0], i16::from_le_bytes([b[1], b[2]]))
        })
    }

    /// The canonical 16 bytes.
    #[must_use]
    pub fn encode(&self) -> [u8; 16] {
        let payload =
            u64::from(self.kind as u8) | u64::from(self.condition as u8) << 8 | self.params << 16;
        let mut out = [0; 16];
        out[..8].copy_from_slice(&self.homology_id.0.to_le_bytes());
        out[8..].copy_from_slice(&payload.to_le_bytes());
        out
    }

    /// Inverse of [`Gene::encode`].
    ///
    /// # Errors
    /// An unknown kind or condition byte; nothing is defaulted.
    pub fn decode(bytes: [u8; 16]) -> Result<Self, GeneError> {
        let word = |at: u32| u64::from_le_bytes(core::array::from_fn(|i| bytes[idx(at) + i]));
        let (id, payload) = (word(0), word(8));
        let [kind, condition, ..] = payload.to_le_bytes();
        Ok(Self {
            homology_id: HomologyId(id),
            kind: GeneKind::from_code(kind)?,
            condition: Condition::from_code(condition)?,
            params: payload >> 16,
        })
    }
}

#[cfg(test)]
mod tests;
