//! `GenotypeTable`: one entry per unique genome, with an exact live count (design doc
//! section 4.7). Ids are dense, never reused, and iteration is by id only.

use crate::genome::Genome;
use crate::index::idx;
use std::collections::BTreeMap;

/// Index of a genotype in the table; what `Organism::genotype` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GenotypeId(pub u32);

/// One unique genome and how many organisms currently carry it.
#[derive(Debug, Clone)]
pub struct Genotype {
    /// The genome.
    pub genome: Genome,
    /// BLAKE3 of the genome.
    pub hash: [u8; 32],
    /// Live organisms with this genome. Extinct entries stay at 0.
    pub live_count: u32,
}

/// Dense, ref-counted table of genotypes.
#[derive(Debug, Default)]
pub struct GenotypeTable {
    entries: Vec<Genotype>,
    by_hash: BTreeMap<[u8; 32], GenotypeId>,
}

impl GenotypeTable {
    /// An empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of genotypes ever interned, including extinct ones.
    ///
    /// # Panics
    /// If the table somehow holds more than `u32::MAX` entries.
    #[must_use]
    pub fn len(&self) -> u32 {
        u32::try_from(self.entries.len()).expect("table length fits u32")
    }

    /// Whether nothing was ever interned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Adds one live organism with `genome` and returns its id, appending a new entry
    /// if the genome is new.
    ///
    /// Genomes are matched by their 256-bit BLAKE3 hash alone, without comparing genes.
    ///
    /// # Panics
    /// If the live count or the table length would exceed `u32::MAX`.
    pub fn intern(&mut self, genome: Genome) -> GenotypeId {
        let hash = genome.hash();
        let id = if let Some(&id) = self.by_hash.get(&hash) {
            id
        } else {
            let id = GenotypeId(self.len());
            self.entries.push(Genotype {
                genome,
                hash,
                live_count: 0,
            });
            self.by_hash.insert(hash, id);
            id
        };
        let entry = &mut self.entries[idx(id.0)];
        entry.live_count = entry
            .live_count
            .checked_add(1)
            .expect("genotype live count overflow");
        id
    }

    /// Adds one live organism to `id` without hashing a genome: for a child whose genome
    /// equals its parent's.
    ///
    /// # Panics
    /// If `id` is unknown or the live count would exceed `u32::MAX`.
    pub fn retain(&mut self, id: GenotypeId) {
        let entry = self
            .entries
            .get_mut(idx(id.0))
            .expect("unknown genotype id");
        entry.live_count = entry
            .live_count
            .checked_add(1)
            .expect("genotype live count overflow");
    }

    /// Removes one live organism from `id`.
    ///
    /// # Panics
    /// If `id` is unknown or its count is already 0.
    pub fn release(&mut self, id: GenotypeId) {
        let entry = self
            .entries
            .get_mut(idx(id.0))
            .expect("unknown genotype id");
        entry.live_count = entry
            .live_count
            .checked_sub(1)
            .expect("release of genotype with live count 0");
    }

    /// The entry for `id`, if any.
    #[must_use]
    pub fn get(&self, id: GenotypeId) -> Option<&Genotype> {
        self.entries.get(idx(id.0))
    }

    /// Live count for `id`, or 0 for an unknown id.
    #[must_use]
    pub fn count(&self, id: GenotypeId) -> u32 {
        self.get(id).map_or(0, |e| e.live_count)
    }

    /// Entries in ascending id order.
    pub fn iter(&self) -> impl Iterator<Item = (GenotypeId, &Genotype)> {
        (0..self.len()).map(GenotypeId).zip(&self.entries)
    }
}
