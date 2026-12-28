//! The census of one run: how many organisms of each genotype each tile held, sampled
//! every `census_interval` ticks, built from the founders and the birth and death records.

use std::collections::BTreeMap;

use driftline_core::GenotypeId;

use super::MetricsError;
use crate::tree::GenotypeTree;
use crate::{CensusRow, Tier};

/// The rows of one sample tick, in `(tile, genotype)` order, with zero counts left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The sample tick: the state after that tick's births and deaths.
    pub tick: u64,
    /// The rows, all with `tick` and `Tier::Micro`.
    pub rows: Vec<CensusRow>,
}

impl Snapshot {
    /// Organisms per genotype, summed over tiles.
    #[must_use]
    pub fn abundances(&self) -> BTreeMap<u32, u64> {
        let mut by_genotype = BTreeMap::new();
        for row in &self.rows {
            *by_genotype.entry(row.genotype).or_default() += u64::from(row.count);
        }
        by_genotype
    }
}

/// The snapshots of a run: tick 0 (the founders), then every `interval` ticks up to the
/// last tick.
// shortcut: every snapshot is kept in memory until the run's metrics are computed, which is
// about ticks / interval times the live genotypes; fold snapshots as they are made if a
// run's census memory ever matters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Census {
    snapshots: Vec<Snapshot>,
}

impl Census {
    /// The snapshots in tick order; the first is tick 0.
    #[must_use]
    pub fn snapshots(&self) -> &[Snapshot] {
        &self.snapshots
    }
}

/// Folds a run's founders and its birth and death records into a [`Census`]. The same
/// builder serves the Live and the Shadow run. Events must arrive in tick order.
#[derive(Debug)]
pub struct CensusBuilder {
    interval: u64,
    counts: BTreeMap<(u16, u32), u32>,
    next_sample: u64,
    last_tick: u64,
    snapshots: Vec<Snapshot>,
    error: Option<MetricsError>,
}

impl CensusBuilder {
    /// A builder that starts from `founders`, the census rows at tick 0, and samples at
    /// every tick divisible by `interval`.
    ///
    /// # Errors
    /// [`MetricsError::Census`] if `interval` is 0.
    pub fn new(interval: u64, founders: &[CensusRow]) -> Result<Self, MetricsError> {
        if interval == 0 {
            return Err(MetricsError::Census("the census interval is 0".into()));
        }
        let counts = founders
            .iter()
            .map(|r| ((r.tile, r.genotype), r.count))
            .collect();
        let mut builder = Self {
            interval,
            counts,
            next_sample: interval,
            last_tick: 0,
            snapshots: Vec::new(),
            error: None,
        };
        builder.sample(0);
        Ok(builder)
    }

    fn sample(&mut self, tick: u64) {
        let rows = self
            .counts
            .iter()
            .map(|(&(tile, genotype), &count)| CensusRow {
                tick,
                tile,
                genotype,
                tier: Tier::Micro,
                count,
            })
            .collect();
        self.snapshots.push(Snapshot { tick, rows });
    }

    /// Takes the samples due before `tick`'s own events, which the state at those sample
    /// ticks does not include yet.
    fn advance(&mut self, tick: u64) {
        if tick < self.last_tick {
            self.fail(format!(
                "an event at tick {tick} came after one at {}",
                self.last_tick
            ));
        }
        self.last_tick = self.last_tick.max(tick);
        while self.next_sample < tick {
            self.sample(self.next_sample);
            self.next_sample += self.interval;
        }
    }

    fn fail(&mut self, why: String) {
        self.error.get_or_insert(MetricsError::Census(why));
    }

    /// One organism of `genotype` was born on `tile` in `tick`.
    pub fn birth(&mut self, tick: u64, tile: u16, genotype: GenotypeId) {
        self.advance(tick);
        let count = self.counts.entry((tile, genotype.0)).or_default();
        match count.checked_add(1) {
            Some(n) => *count = n,
            None => self.fail(format!("tile {tile}, genotype {} overflowed", genotype.0)),
        }
    }

    /// One organism of `genotype` died on `tile` in `tick`.
    pub fn death(&mut self, tick: u64, tile: u16, genotype: GenotypeId) {
        self.advance(tick);
        let key = (tile, genotype.0);
        match self.counts.get_mut(&key) {
            Some(count) if *count > 1 => *count -= 1,
            Some(_) => {
                self.counts.remove(&key);
            }
            None => self.fail(format!(
                "tick {tick}: a death of genotype {} on tile {tile}, which has none",
                genotype.0
            )),
        }
    }

    /// Takes the samples up to `to_tick` and returns the census.
    ///
    /// # Errors
    /// [`MetricsError::Census`] for the first out-of-order event or death with no
    /// organism, or an event past `to_tick`.
    pub fn finish(mut self, to_tick: u64) -> Result<Census, MetricsError> {
        if self.last_tick > to_tick {
            self.fail(format!(
                "an event at tick {} is past tick {to_tick}",
                self.last_tick
            ));
        }
        while self.next_sample <= to_tick {
            self.sample(self.next_sample);
            self.next_sample += self.interval;
        }
        match self.error {
            Some(e) => Err(e),
            None => Ok(Census {
                snapshots: self.snapshots,
            }),
        }
    }
}

/// What each genotype of a run carries: its genes by `homology_id`, its length and its
/// species. Taken from a [`GenotypeTree`], which keeps the genome of every genotype that
/// has ever lived when it is built as `run_seed` builds it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    genes: BTreeMap<u32, Vec<u64>>,
    species: BTreeMap<u32, u32>,
}

impl Catalog {
    /// The genes and species of every node of `tree`.
    #[must_use]
    pub fn from_tree(tree: &GenotypeTree) -> Self {
        let mut catalog = Self::default();
        for (id, node) in tree.nodes() {
            catalog.insert(
                id.0,
                node.genome
                    .genes()
                    .iter()
                    .map(|g| g.homology_id.0)
                    .collect(),
                node.species,
            );
        }
        catalog
    }

    /// Adds a genotype with the `homology_id`s of its genes.
    pub fn insert(&mut self, genotype: u32, mut genes: Vec<u64>, species: u32) {
        genes.sort_unstable();
        genes.dedup();
        self.genes.insert(genotype, genes);
        self.species.insert(genotype, species);
    }

    /// The genes of `genotype`, sorted.
    ///
    /// # Errors
    /// [`MetricsError::UnknownGenotype`] if the catalog does not hold it.
    pub fn genes(&self, genotype: u32) -> Result<&[u64], MetricsError> {
        self.genes
            .get(&genotype)
            .map(Vec::as_slice)
            .ok_or(MetricsError::UnknownGenotype(genotype))
    }

    /// The species of `genotype`.
    ///
    /// # Errors
    /// [`MetricsError::UnknownGenotype`] if the catalog does not hold it.
    pub fn species(&self, genotype: u32) -> Result<u32, MetricsError> {
        self.species
            .get(&genotype)
            .copied()
            .ok_or(MetricsError::UnknownGenotype(genotype))
    }

    /// Organisms per gene: each gene's abundance is the sum of the abundances of the
    /// genotypes that carry it.
    ///
    /// # Errors
    /// [`MetricsError::UnknownGenotype`] or [`MetricsError::Overflow`].
    pub fn gene_abundances(
        &self,
        genotypes: &BTreeMap<u32, u64>,
    ) -> Result<BTreeMap<u64, u64>, MetricsError> {
        let mut by_gene: BTreeMap<u64, u64> = BTreeMap::new();
        for (genotype, n) in genotypes {
            for gene in self.genes(*genotype)? {
                let slot = by_gene.entry(*gene).or_default();
                *slot = slot.checked_add(*n).ok_or(MetricsError::Overflow)?;
            }
        }
        Ok(by_gene)
    }
}
