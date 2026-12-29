//! The genotype tree (design doc sections 4.6 and 4.7): every genotype's parents, origin,
//! genome and abundance, with extinct lineages folded away once nothing descends from them.

use crate::TelemetryConfig;
use crate::event::SimEvent;
use driftline_core::{BirthRecord, Genome, GenotypeId, GenotypeTable, SpeciesId};
use std::collections::BTreeMap;

/// One genotype in the tree.
#[derive(Debug, Clone)]
pub struct Node {
    /// BLAKE3 of the genome.
    pub hash: [u8; 32],
    /// The genome, kept for as long as the node is in the tree.
    pub genome: Genome,
    /// First parent; `None` for a genotype the tree was seeded with.
    pub parent_a: Option<GenotypeId>,
    /// Second parent; always `None` while reproduction is asexual.
    pub parent_b: Option<GenotypeId>,
    /// The species, from the core table for a founder and from the birth record otherwise.
    pub species: u32,
    /// Tick the genotype entered the tree; a later one if it was folded and came back.
    pub origin_tick: u64,
    /// Tile it entered the tree on.
    pub origin_tile: u16,
    /// Organisms carrying it now.
    pub live_count: u32,
    /// Most organisms it ever had at once, as seen at births and deaths.
    pub peak_abundance: u32,
    /// Tick of its latest birth or death.
    pub last_seen: u64,
    /// Child nodes still in the tree.
    children: u32,
}

/// A lineage with no living descendants that was dropped from the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtinctCladeSummary {
    /// The oldest genotype of the clade.
    pub clade_root: GenotypeId,
    /// Genotypes folded into it.
    pub genotypes: u64,
    /// Highest peak abundance of any of them.
    pub peak_abundance: u32,
    /// Tick the first of them appeared.
    pub first_tick: u64,
    /// Tick the last of them was seen.
    pub last_tick: u64,
}

/// Genotypes by id, the event log, and the summaries of what was folded.
#[derive(Debug)]
pub struct GenotypeTree {
    nodes: BTreeMap<GenotypeId, Node>,
    by_hash: BTreeMap<[u8; 32], GenotypeId>,
    summaries: Vec<ExtinctCladeSummary>,
    events: Vec<SimEvent>,
    config: TelemetryConfig,
    /// Nodes ever inserted, founders included.
    created: u64,
}

impl GenotypeTree {
    /// A tree seeded with the living genotypes in `table`: roots with their hash, genome and
    /// species, and a `GenotypeCreated` event each at `tick`, the world's current tick, then a
    /// `SpeciesFounded` event at `tick` for every species in the table. Extinct genotypes are
    /// left out; one that comes back enters the tree at that birth. Species are all kept, so
    /// a species' founder may be a genotype the tree does not hold. `tile_of` says which tile
    /// each root is on. This is the only place the tree reads the table: births carry their
    /// species in the record.
    ///
    /// # Panics
    /// If a species in the table has no representative (a corrupt table).
    #[must_use]
    pub fn from_table(
        table: &GenotypeTable,
        tick: u64,
        config: TelemetryConfig,
        tile_of: impl Fn(GenotypeId) -> u16,
    ) -> Self {
        let mut tree = Self {
            nodes: BTreeMap::new(),
            by_hash: BTreeMap::new(),
            summaries: Vec::new(),
            events: Vec::new(),
            config,
            created: 0,
        };
        for (id, g) in table.iter().filter(|(_, g)| g.live_count > 0) {
            let tile = tile_of(id);
            tree.insert(
                id,
                &g.hash,
                &g.genome,
                [None, None],
                g.species.0,
                (tick, tile),
            );
            if let Some(node) = tree.nodes.get_mut(&id) {
                node.live_count = g.live_count;
                node.peak_abundance = g.live_count;
            }
        }
        for species in 0..table.species_count() {
            let founder = table
                .representative(SpeciesId(species))
                .expect("species ids are dense");
            tree.events.push(SimEvent::SpeciesFounded {
                tick,
                species,
                parent_species: None,
                founder,
            });
        }
        tree
    }

    fn insert(
        &mut self,
        id: GenotypeId,
        hash: &[u8; 32],
        genome: &Genome,
        parents: [Option<GenotypeId>; 2],
        species: u32,
        (tick, tile): (u64, u16),
    ) {
        self.nodes.insert(
            id,
            Node {
                hash: *hash,
                genome: genome.clone(),
                parent_a: parents[0],
                parent_b: parents[1],
                species,
                origin_tick: tick,
                origin_tile: tile,
                live_count: 0,
                peak_abundance: 0,
                last_seen: tick,
                children: 0,
            },
        );
        self.by_hash.insert(*hash, id);
        self.created += 1;
        self.events.push(SimEvent::GenotypeCreated {
            tick,
            tile,
            genotype: id,
            hash: *hash,
            parent_a: parents[0],
            parent_b: parents[1],
            species,
        });
    }

    /// Records one birth from the core hook: a genotype the tree does not hold becomes a
    /// node (copying its genome and species out of the record) and its parent gains a child,
    /// and a founded species emits `SpeciesFounded` after the genotype's own event; the
    /// child's count goes up. A genotype that returns after it was folded is a new node; one
    /// that returns while its extinct node is still here keeps that node, parents included.
    /// It reads only the tick and the record, never the core table.
    ///
    /// # Panics
    /// If the record names a genotype the tree does not hold (the tree was not seeded from
    /// the same world), or the child's count overflows.
    pub fn on_birth(&mut self, tick: u64, record: &BirthRecord<'_>) {
        if let Some(born) = record.born
            && !self.nodes.contains_key(&record.child)
        {
            let parent = self
                .nodes
                .get_mut(&record.parent)
                .expect("a birth's parent is in the tree");
            parent.children += 1;
            let parent_species = parent.species;
            self.insert(
                record.child,
                born.hash,
                born.genome,
                [Some(record.parent), record.parent_b],
                born.species.0,
                (tick, record.tile),
            );
            if let Some(species) = record.founded {
                self.events.push(SimEvent::SpeciesFounded {
                    tick,
                    species: species.0,
                    parent_species: Some(parent_species),
                    founder: record.child,
                });
            }
        }
        let node = self
            .nodes
            .get_mut(&record.child)
            .expect("a birth's child is in the tree");
        node.live_count = node.live_count.checked_add(1).expect("live count fits u32");
        node.peak_abundance = node.peak_abundance.max(node.live_count);
        node.last_seen = tick;
    }

    /// Genotype nodes ever made, founders included.
    #[must_use]
    pub fn created(&self) -> u64 {
        self.created
    }

    /// Genotype nodes in the tree now.
    #[must_use]
    pub fn retained(&self) -> u64 {
        u64::try_from(self.nodes.len()).unwrap_or(u64::MAX)
    }

    /// Genotype nodes folded into extinct-clade summaries: `created` minus `retained`.
    #[must_use]
    pub fn pruned(&self) -> u64 {
        self.summaries.iter().map(|s| s.genotypes).sum()
    }

    /// Records one death. A genotype whose count reaches 0 emits `GenotypeExtinct` and is
    /// folded away if nothing descends from it and it is not worth keeping.
    ///
    /// A tree fed with deaths should be built with `keep_abundance = 1`, which keeps every
    /// extinct node (each has peaked at 1 or more). Otherwise a genotype that is folded and
    /// then born again is a new node, and its history and place in the tree are lost. The
    /// core table keeps extinct genotypes, so the shadow's births can revive one.
    // shortcut: a tree fed with deaths needs keep_abundance = 1 and keeps every genome in memory, upgrade when shadow tree memory limits long runs
    ///
    /// # Panics
    /// If `id` is not in the tree or its count is already 0.
    pub fn on_release(&mut self, tick: u64, id: GenotypeId) {
        let node = self
            .nodes
            .get_mut(&id)
            .expect("a released genotype is in the tree");
        node.live_count = node
            .live_count
            .checked_sub(1)
            .expect("release of genotype with live count 0");
        node.last_seen = tick;
        if node.live_count == 0 {
            self.events
                .push(SimEvent::GenotypeExtinct { tick, genotype: id });
            self.prune(id);
        }
    }

    /// Whether an extinct node stays in the tree: it peaked high enough or lived long enough.
    /// A threshold of 0 never keeps anything.
    fn worth_keeping(&self, node: &Node) -> bool {
        let c = &self.config;
        (c.keep_abundance > 0 && node.peak_abundance >= c.keep_abundance)
            || (c.keep_ticks > 0 && node.last_seen - node.origin_tick >= c.keep_ticks)
    }

    /// Removes `start` and then each ancestor left extinct and childless, merging the
    /// removed nodes into one summary per call. A clade folded over several calls gets
    /// several summaries. Stops at the first node that is alive, has children or is worth
    /// keeping.
    // shortcut: only `parent_a` keeps an ancestor in the tree; count `parent_b` as a
    // parent here when sexual reproduction (which fills it) lands.
    fn prune(&mut self, start: GenotypeId) {
        let mut id = start;
        let mut carry: Option<ExtinctCladeSummary> = None;
        loop {
            let removable = self
                .nodes
                .get(&id)
                .is_some_and(|n| n.live_count == 0 && n.children == 0 && !self.worth_keeping(n));
            if !removable {
                break;
            }
            let node = self.nodes.remove(&id).expect("checked above");
            self.by_hash.remove(&node.hash);
            let own = ExtinctCladeSummary {
                clade_root: id,
                genotypes: 1,
                peak_abundance: node.peak_abundance,
                first_tick: node.origin_tick,
                last_tick: node.last_seen,
            };
            let merged = carry.take().map_or(own.clone(), |c| ExtinctCladeSummary {
                clade_root: id,
                genotypes: c.genotypes + 1,
                peak_abundance: c.peak_abundance.max(own.peak_abundance),
                first_tick: c.first_tick.min(own.first_tick),
                last_tick: c.last_tick.max(own.last_tick),
            });
            let Some(parent) = node.parent_a else {
                self.summaries.push(merged);
                return;
            };
            if let Some(p) = self.nodes.get_mut(&parent) {
                p.children -= 1;
            }
            carry = Some(merged);
            id = parent;
        }
        self.summaries.extend(carry);
    }

    /// Adds an event from outside the tree to the log, after those already in it.
    pub fn record(&mut self, event: SimEvent) {
        self.events.push(event);
    }

    /// The event log, in emit order.
    #[must_use]
    pub fn events(&self) -> &[SimEvent] {
        &self.events
    }

    /// Clades folded so far, in the order they were folded.
    #[must_use]
    pub fn summaries(&self) -> &[ExtinctCladeSummary] {
        &self.summaries
    }

    /// The node for `id`, if it is still in the tree.
    #[must_use]
    pub fn node(&self, id: GenotypeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    /// Nodes in ascending id order.
    pub fn nodes(&self) -> impl Iterator<Item = (GenotypeId, &Node)> {
        self.nodes.iter().map(|(id, n)| (*id, n))
    }

    /// The genome of `id`, while the node is in the tree.
    #[must_use]
    pub fn genome(&self, id: GenotypeId) -> Option<&Genome> {
        self.node(id).map(|n| &n.genome)
    }

    /// The hash of `id`, while the node is in the tree.
    #[must_use]
    pub fn hash(&self, id: GenotypeId) -> Option<&[u8; 32]> {
        self.node(id).map(|n| &n.hash)
    }

    /// The genome with this hash, while its node is in the tree.
    #[must_use]
    pub fn genome_by_hash(&self, hash: &[u8; 32]) -> Option<&Genome> {
        self.by_hash.get(hash).and_then(|id| self.genome(*id))
    }
}
