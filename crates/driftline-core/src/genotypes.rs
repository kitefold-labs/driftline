//! `GenotypeTable`: one entry per unique genome, with an exact live count (design doc
//! section 4.7). Ids are dense, never reused, and iteration is by id only.
//!
//! The table also assigns species (section 4.3). A species is a dense [`SpeciesId`] with one
//! *representative* genotype, the first genotype of the species. A new genome joins a species
//! if its genetic distance to the representative is at most `tau`, and founds one otherwise.
//! Species are never removed, so representatives are kept for the whole run.

use crate::Fx;
use crate::canon::{CanonError, Reader, Writer};
use crate::genome::{Genome, genetic_distance};
use crate::index::idx;
use std::collections::BTreeMap;

/// Index of a genotype in the table; what `Organism::genotype` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GenotypeId(pub u32);

/// Index of a species; dense, never reused, in the order species were founded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpeciesId(pub u32);

/// The species threshold of a table nobody called [`GenotypeTable::set_tau`] on: 0.25, the
/// default of `speciation.tau_speciation` in the README. A placeholder, like the rules.
pub const DEFAULT_TAU: Fx = Fx::from_raw(1 << 14);

/// One unique genome and how many organisms currently carry it.
#[derive(Debug, Clone)]
pub struct Genotype {
    /// The genome.
    pub genome: Genome,
    /// BLAKE3 of the genome.
    pub hash: [u8; 32],
    /// The species this genotype belongs to; fixed when the genotype is interned.
    pub species: SpeciesId,
    /// Live organisms with this genome. Extinct entries stay at 0.
    pub live_count: u32,
}

/// Dense, ref-counted table of genotypes.
#[derive(Debug)]
pub struct GenotypeTable {
    entries: Vec<Genotype>,
    by_hash: BTreeMap<[u8; 32], GenotypeId>,
    /// The representative of each species, indexed by species id.
    ///
    /// A representative stays in `entries`, with its genome, for as long as its species is
    /// in the table, which is the whole run. [`GenotypeTable::release`] never removes an
    /// entry, so this needs no extra retention; a later compaction of the table must keep
    /// every representative. A representative at live count 0 keeps its role, and a new
    /// child of its species is still measured against it.
    representatives: Vec<GenotypeId>,
    /// Not state: set from the rules, never encoded.
    tau: Fx,
}

impl Default for GenotypeTable {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            by_hash: BTreeMap::new(),
            representatives: Vec::new(),
            tau: DEFAULT_TAU,
        }
    }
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

    /// Sets the species threshold `tau`, from `speciation.tau_speciation`. It is rules, not
    /// state, so a table made by [`GenotypeTable::decode`] needs it set again.
    pub fn set_tau(&mut self, tau: Fx) {
        self.tau = tau;
    }

    /// Number of species ever founded.
    ///
    /// # Panics
    /// If the table somehow holds more than `u32::MAX` species.
    #[must_use]
    pub fn species_count(&self) -> u32 {
        u32::try_from(self.representatives.len()).expect("species count fits u32")
    }

    /// The representative genotype of `species`, if it exists.
    #[must_use]
    pub fn representative(&self, species: SpeciesId) -> Option<GenotypeId> {
        self.representatives.get(idx(species.0)).copied()
    }

    /// Adds one live organism with `genome` and returns its id, appending a new entry
    /// if the genome is new.
    ///
    /// A new genome, which has no parent here, joins the lowest-numbered species whose
    /// representative is within `tau` of it, or founds a new species. A genome already in
    /// the table, extinct or not, keeps its id and species.
    ///
    /// Genomes are matched by their 256-bit BLAKE3 hash alone, without comparing genes.
    ///
    /// # Panics
    /// If the live count or the table length would exceed `u32::MAX`.
    pub fn intern(&mut self, genome: Genome) -> GenotypeId {
        self.intern_in(genome, None).0
    }

    /// [`GenotypeTable::intern`] for a child of `parent`. A new genome keeps the parent's
    /// species unless it is farther than `tau` (strictly) from that species'
    /// representative, which founds a new species. Returns the id and the species founded,
    /// if any. A genome already in the table changes nothing.
    ///
    /// # Panics
    /// If `parent` is unknown, or as [`GenotypeTable::intern`] does.
    pub fn intern_child(
        &mut self,
        genome: Genome,
        parent: GenotypeId,
    ) -> (GenotypeId, Option<SpeciesId>) {
        self.intern_in(genome, Some(parent))
    }

    fn within_tau(&self, species: SpeciesId, genome: &Genome) -> bool {
        let rep = &self.entries[idx(self.representatives[idx(species.0)].0)];
        genetic_distance(genome, &rep.genome) <= self.tau
    }

    fn intern_in(
        &mut self,
        genome: Genome,
        parent: Option<GenotypeId>,
    ) -> (GenotypeId, Option<SpeciesId>) {
        let hash = genome.hash();
        let (id, founded) = if let Some(&id) = self.by_hash.get(&hash) {
            (id, None)
        } else {
            let joined = match parent {
                Some(p) => {
                    let species = self.get(p).expect("unknown parent genotype").species;
                    self.within_tau(species, &genome).then_some(species)
                }
                None => (0..self.species_count())
                    .map(SpeciesId)
                    .find(|s| self.within_tau(*s, &genome)),
            };
            let id = GenotypeId(self.len());
            let (species, founded) = joined.map_or_else(
                || {
                    let species = SpeciesId(self.species_count());
                    self.representatives.push(id);
                    (species, Some(species))
                },
                |s| (s, None),
            );
            self.entries.push(Genotype {
                genome,
                hash,
                species,
                live_count: 0,
            });
            self.by_hash.insert(hash, id);
            (id, founded)
        };
        let entry = &mut self.entries[idx(id.0)];
        entry.live_count = entry
            .live_count
            .checked_add(1)
            .expect("genotype live count overflow");
        (id, founded)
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
    /// The entry stays at count 0, with its genome and species, and so does a species
    /// representative. Interning the same genome again revives it under the same id.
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

/// Fewest bytes an encoded entry takes: its live count, its species, its genome's byte length
/// and an empty genome's gene count.
const MIN_ENTRY_BYTES: u32 = 16;

impl GenotypeTable {
    /// Appends the canonical encoding: a `u32` entry count, then every entry in id order
    /// as its `u32` live count, its `u32` species and its genome's canonical bytes behind
    /// their `u32` length; then a `u32` species count and each species' representative as a
    /// `u32` genotype id, in species order.
    ///
    /// Genome hashes are not written; [`GenotypeTable::decode`] recomputes them.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let mut w = Writer::new(out);
        w.u32(self.len());
        for entry in &self.entries {
            w.u32(entry.live_count);
            w.u32(entry.species.0);
            w.bytes(&entry.genome.encode());
        }
        w.u32(self.species_count());
        for rep in &self.representatives {
            w.u32(rep.0);
        }
    }

    /// Reads the canonical encoding, rehashing every genome. Never panics on bad input.
    ///
    /// # Errors
    /// If the input is cut short, a genome is invalid, two entries hold the same genome, or
    /// the species are inconsistent: a representative that is not an entry or not of its own
    /// species, or an entry of a species that has no representative. A representative at
    /// live count 0 is valid.
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, CanonError> {
        let count = r.count(MIN_ENTRY_BYTES)?;
        let mut table = Self::new();
        for id in 0..count {
            let live_count = r.u32()?;
            let species = SpeciesId(r.u32()?);
            let genome = Genome::decode(r.bytes()?).map_err(CanonError::Genome)?;
            let hash = genome.hash();
            if table.by_hash.insert(hash, GenotypeId(id)).is_some() {
                return Err(CanonError::DuplicateGenome);
            }
            table.entries.push(Genotype {
                genome,
                hash,
                species,
                live_count,
            });
        }
        let species = r.count(4)?;
        for _ in 0..species {
            table.representatives.push(GenotypeId(r.u32()?));
        }
        // Species ids are dense: every entry's species is below the count, and species `i`
        // has a representative that is an entry of species `i`.
        let consistent = table.entries.iter().all(|e| e.species.0 < species)
            && (0..species).all(|i| {
                table
                    .get(table.representatives[idx(i)])
                    .is_some_and(|rep| rep.species == SpeciesId(i))
            });
        if consistent {
            Ok(table)
        } else {
            Err(CanonError::Species)
        }
    }
}
