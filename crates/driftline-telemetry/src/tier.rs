//! The size tiers a population is counted in.

/// A population tier. Only `Micro` is produced until Meso lands; the demographic tape
/// reuses this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    /// Individual organisms on a tile's patch.
    Micro,
    /// Aggregated populations.
    Meso,
}

impl Tier {
    /// The tier's name as stored in the census table.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Micro => "micro",
            Self::Meso => "meso",
        }
    }
}
