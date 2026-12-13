//! The neural controller: a genome's connection and bias genes compiled into a graph of at
//! most 64 nodes, evaluated one propagation step per tick (design doc section 4.3).
//!
//! Node ids are part of what a gene means, so the layout in [`node`] is frozen like the gene
//! encoding; a golden test pins it. Inputs come first, then outputs, then hidden nodes. Every
//! input and output in section 4.3 has its id now, including those nothing senses or acts on
//! yet, so adding them later changes no id that a stored genome uses.
//!
//! Only genes with [`Condition::Always`] are expressed. The bonded, surface and interior
//! conditions need clusters, which do not exist yet, so those genes are treated as not
//! expressed.

use crate::canon::{CanonError, Reader, Writer};
use crate::gene::Condition;
use crate::genome::Genome;
use crate::genotypes::{GenotypeId, GenotypeTable};
use crate::index::idx;
use crate::organisms::Organisms;
use crate::{Fx, Wide, activation};

/// Most nodes in a graph. A gene naming a node at or past this is dropped.
pub const MAX_NODES: u8 = 64;
/// Number of input nodes: ids `0..INPUTS`.
pub const INPUTS: u8 = 19;
/// Bias the `ingest` and `divide` outputs start with, before the genome's bias genes are
/// added. It makes a genome with no neural genes ask to feed and divide every tick; whether
/// it physically can (stores, energy, room) is for the phase that applies the actions.
pub const DEFAULT_ACTION_BIAS: Fx = Fx::ONE;

/// [`MAX_NODES`] as an index width: the nodes of one graph, and of one organism's row in
/// [`ControllerState`]. Array lengths are `idx(ROW)`.
const ROW: u32 = MAX_NODES as u32;

/// Node ids. Frozen: changing one changes the behaviour of every stored genome.
///
/// The ids cover every input and output in design doc section 4.3. Those marked *reserved*
/// are not wired up yet: a reserved input reads 0 and a reserved output is computed but not
/// recorded as an action.
pub mod node {
    /// Inorganic carbon gradient along x.
    pub const GRADIENT_C_X: u8 = 0;
    /// Inorganic carbon gradient along y.
    pub const GRADIENT_C_Y: u8 = 1;
    /// Inorganic nitrogen gradient along x.
    pub const GRADIENT_N_X: u8 = 2;
    /// Inorganic nitrogen gradient along y.
    pub const GRADIENT_N_Y: u8 = 3;
    /// Inorganic phosphorus gradient along x.
    pub const GRADIENT_P_X: u8 = 4;
    /// Inorganic phosphorus gradient along y.
    pub const GRADIENT_P_Y: u8 = 5;
    /// Own stored energy.
    pub const ENERGY: u8 = 6;
    /// Own stored carbon.
    pub const STORE_C: u8 = 7;
    /// Own stored nitrogen.
    pub const STORE_N: u8 = 8;
    /// Own stored phosphorus.
    pub const STORE_P: u8 = 9;
    /// 1 when the nearest neighbour is touching, else 0.
    pub const CONTACT: u8 = 10;
    /// X offset to the nearest neighbour.
    pub const NEIGHBOUR_X: u8 = 11;
    /// Y offset to the nearest neighbour.
    pub const NEIGHBOUR_Y: u8 = 12;
    /// Distance to the nearest neighbour.
    pub const NEIGHBOUR_DISTANCE: u8 = 13;
    /// Reserved input: light.
    pub const LIGHT: u8 = 14;
    /// Reserved input: temperature.
    pub const TEMPERATURE: u8 = 15;
    /// Reserved input: genetic similarity to the nearest neighbour.
    pub const NEIGHBOUR_SIMILARITY: u8 = 16;
    /// Reserved input: received signal.
    pub const SIGNAL_IN: u8 = 17;
    /// Reserved input: number of bonded neighbours.
    pub const BOND_COUNT: u8 = 18;
    /// Output: thrust, -1 to 1.
    pub const THRUST: u8 = 19;
    /// Output: turn, -1 to 1.
    pub const TURN: u8 = 20;
    /// Output: ingest (or attack) when above 0.
    pub const INGEST: u8 = 21;
    /// Output: divide when above 0.
    pub const DIVIDE: u8 = 22;
    /// Reserved output: bond.
    pub const BOND: u8 = 23;
    /// Reserved output: release a bond.
    pub const RELEASE_BOND: u8 = 24;
    /// Reserved output: release a propagule.
    pub const PROPAGULE: u8 = 25;
    /// Reserved output: emit a signal.
    pub const SIGNAL_OUT: u8 = 26;
    /// Reserved output: mate.
    pub const MATE: u8 = 27;
    /// The first hidden node; hidden nodes run to `MAX_NODES - 1`.
    pub const FIRST_HIDDEN: u8 = 28;
}

/// A gene's raw 16-bit weight or bias, read as Q8.8: 256 is 1.0, so the range is about ±128.
fn q8_8(raw: i16) -> Fx {
    Fx::from_raw(i32::from(raw) * 256)
}

#[derive(Debug, PartialEq, Eq)]
struct Edge {
    source: u8,
    target: u8,
    weight: Fx,
}

/// One genome's graph, ready to run.
#[derive(Debug, PartialEq, Eq)]
pub struct Controller {
    /// Summed bias of each node. `Wide`, so any number of bias genes on one node fits.
    bias: [Wide; idx(ROW)],
    /// Expressed connections, in genome order.
    edges: Vec<Edge>,
}

impl Controller {
    /// Builds the graph of `genome`. Never fails: a gene that is not expressed, names a node
    /// at or past [`MAX_NODES`], or targets an input node (inputs are overwritten every tick)
    /// is dropped, so no genome can make a tick panic. Bias genes on one node add up, as do
    /// parallel connections.
    #[must_use]
    pub fn compile(genome: &Genome) -> Self {
        let mut bias = [Wide::ZERO; idx(ROW)];
        bias[idx(u32::from(node::INGEST))] = DEFAULT_ACTION_BIAS.widen();
        bias[idx(u32::from(node::DIVIDE))] = DEFAULT_ACTION_BIAS.widen();
        let mut edges = Vec::new();
        let computed = INPUTS..MAX_NODES;
        for gene in genome.genes() {
            if gene.condition != Condition::Always {
                continue;
            }
            if let Some((source, target, weight)) = gene.connection_params() {
                if source < MAX_NODES && computed.contains(&target) {
                    edges.push(Edge {
                        source,
                        target,
                        weight: q8_8(weight),
                    });
                }
            } else if let Some((node, value)) = gene.node_bias_params()
                && computed.contains(&node)
            {
                bias[idx(u32::from(node))] += q8_8(value).widen();
            }
        }
        Self { bias, edges }
    }

    /// One propagation step: `next[t] = activation(bias[t] + sum of weight * prev[s])`.
    ///
    /// On entry the input nodes (ids below [`INPUTS`]) must hold this tick's inputs. Every
    /// node is clamped to -1..=1 first, which changes nothing for values a previous step
    /// produced. Every non-input node is then replaced, each computed from the clamped
    /// values, so a signal crosses one connection per tick.
    #[allow(
        clippy::missing_panics_doc,
        reason = "cannot panic: weights are at most 128 and every node is clamped to 1 first"
    )]
    pub fn step(&self, nodes: &mut [Fx; idx(ROW)]) {
        let first = idx(u32::from(INPUTS));
        for node in nodes.iter_mut() {
            *node = activation(*node);
        }
        // Summed in `Wide`: a node can have any number of incoming connections, so the sum
        // is not bounded by the node count and could overflow `Fx`.
        let mut sums = self.bias;
        for edge in &self.edges {
            let term = edge
                .weight
                .checked_mul(nodes[idx(u32::from(edge.source))])
                .expect("a weight of at most 128 times a clamped value fits");
            sums[idx(u32::from(edge.target))] += term.widen();
        }
        for (node, sum) in nodes.iter_mut().zip(sums).skip(first) {
            *node = activation(sum.clamp(Fx::MIN.widen(), Fx::MAX.widen()).narrow());
        }
    }
}

/// Node values of every organism, in an array parallel to [`Organisms`]: row `i` is the
/// [`MAX_NODES`] nodes of the organism at index `i`. Also caches each genotype's compiled
/// [`Controller`].
///
/// The node array is sized once. Compiling allocates, but only the first time a genotype is
/// seen, so a tick with no new genotype allocates nothing.
///
/// A state is paired with one [`GenotypeTable`] for its whole life: the cache is indexed by
/// `GenotypeId` and only grows by the genotypes appended since the last
/// [`ControllerState::sync`]. Syncing with a different or restored table is a bug; debug
/// builds catch it by checking the newest cached genotype's hash.
#[derive(Debug)]
pub struct ControllerState {
    capacity: u32,
    /// `capacity * MAX_NODES` node values.
    nodes: Vec<Fx>,
    /// The organism id each row belongs to, as of the last `sync`.
    ids: Vec<u64>,
    /// Compiled graphs, indexed by `GenotypeId`. Ids are dense and never reused.
    // shortcut: extinct genotypes keep their graph and every tile compiles its own copy,
    // share one cache per genotype table and drop extinct entries; see `Tile::state`.
    controllers: Vec<Controller>,
    /// Hash of the genome behind the newest entry of `controllers`, to catch a `sync` with a
    /// table this state was not built from.
    newest_hash: Option<[u8; 32]>,
}

impl ControllerState {
    /// State for up to `capacity` organisms, all nodes zero.
    ///
    /// # Panics
    /// If `capacity * MAX_NODES` does not fit in `u32`.
    #[must_use]
    pub fn with_capacity(capacity: u32) -> Self {
        let len = capacity
            .checked_mul(ROW)
            .expect("controller state capacity overflow");
        Self {
            capacity,
            nodes: vec![Fx::ZERO; idx(len)],
            ids: Vec::with_capacity(idx(capacity)),
            controllers: Vec::new(),
            newest_hash: None,
        }
    }

    /// Brings the state in line with `organisms` and `genotypes`. Rows follow their organism
    /// by id when `Organisms::commit` moved it, rows of dead organisms are dropped, newborns
    /// start with every node at zero, and genotypes not seen before are compiled.
    ///
    /// `genotypes` must be the table every earlier `sync` saw, possibly with genotypes
    /// appended since (see [`ControllerState`]).
    ///
    /// # Panics
    /// If there are more organisms than the capacity. In debug builds, also if `genotypes`
    /// no longer holds the newest genotype this state compiled.
    pub fn sync(&mut self, organisms: &Organisms, genotypes: &GenotypeTable) {
        if self.ids != organisms.ids() {
            assert!(
                organisms.len() <= self.capacity,
                "controller state capacity exceeded"
            );
            self.realign(organisms.ids());
        }
        debug_assert!(
            self.newest_hash.is_none_or(|hash| {
                let newest = self.controllers.len() - 1;
                let newest = GenotypeId(u32::try_from(newest).expect("ids fit u32"));
                genotypes.get(newest).is_some_and(|g| g.hash == hash)
            }),
            "controller state synced with a genotype table it was not built from"
        );
        for (_, genotype) in genotypes.iter().skip(self.controllers.len()) {
            self.controllers.push(Controller::compile(&genotype.genome));
            self.newest_hash = Some(genotype.hash);
        }
    }

    /// Moves each surviving row to its organism's new index. Both id lists are strictly
    /// ascending, so this is two linear passes, like `Organisms::commit`.
    fn realign(&mut self, new_ids: &[u64]) {
        let row = idx(ROW);
        // Pass 1: slide the rows whose organism is still alive down over the dead ones.
        let mut kept = 0;
        let mut new = new_ids.iter().peekable();
        for from in 0..self.ids.len() {
            let id = self.ids[from];
            while new.next_if(|n| **n < id).is_some() {}
            if new.peek() == Some(&&id) {
                self.nodes
                    .copy_within(from * row..(from + 1) * row, kept * row);
                self.ids[kept] = id;
                kept += 1;
            }
        }
        // Pass 2: from the back, move each survivor up to its new index and zero the rows
        // of newborns. The survivors left are always the lowest `kept` ids still to place,
        // so a row is never overwritten before it has moved.
        self.ids.resize(new_ids.len(), 0);
        for (to, id) in new_ids.iter().enumerate().rev() {
            if kept > 0 && self.ids[kept - 1] == *id {
                kept -= 1;
                self.nodes
                    .copy_within(kept * row..(kept + 1) * row, to * row);
            } else {
                self.nodes[to * row..(to + 1) * row].fill(Fx::ZERO);
            }
            self.ids[to] = *id;
        }
    }

    /// The input nodes of the organism at `index`, for the sense phase to fill.
    ///
    /// # Panics
    /// If `index` is not below the capacity.
    pub fn inputs_mut(&mut self, index: u32) -> &mut [Fx] {
        let start = index * ROW;
        &mut self.nodes[idx(start)..idx(start + u32::from(INPUTS))]
    }

    /// The [`MAX_NODES`] node values of the organism at `index`.
    ///
    /// # Panics
    /// If `index` is not below the capacity.
    #[must_use]
    pub fn nodes(&self, index: u32) -> &[Fx] {
        &self.nodes[idx(index * ROW)..idx((index + 1) * ROW)]
    }

    /// Runs one propagation step for the organism at `index`, whose inputs are already in
    /// place, and returns its nodes.
    ///
    /// # Panics
    /// If `index` is not below the capacity, or `genotype` was not in the table at the last
    /// [`ControllerState::sync`].
    pub fn step(&mut self, index: u32, genotype: GenotypeId) -> &[Fx] {
        let controller = self
            .controllers
            .get(idx(genotype.0))
            .expect("unknown genotype id: sync before stepping");
        let nodes = &mut self.nodes.as_chunks_mut::<{ idx(ROW) }>().0[idx(index)];
        controller.step(nodes);
        nodes
    }

    /// Appends the node values of every organism in `organisms`, in its order:
    /// [`MAX_NODES`] little-endian `i32` raws each, with no count, because the organism
    /// count is the length.
    ///
    /// An organism this state has not been synced with yet (a newborn) is written as
    /// zeros, which is what [`ControllerState::sync`] gives it, so the bytes do not depend
    /// on whether `sync` has run since the last commit. The compiled controllers are a
    /// cache of the genotype table and are not written.
    pub fn encode(&self, organisms: &Organisms, out: &mut Vec<u8>) {
        let mut w = Writer::new(out);
        let rows = self.nodes.as_chunks::<{ idx(ROW) }>().0;
        let mut rows = self.ids.iter().zip(rows).peekable();
        // Both id lists are strictly ascending: one merge pass.
        for id in organisms.ids() {
            while rows.next_if(|(have, _)| *have < id).is_some() {}
            let row = rows.next_if(|(have, _)| *have == id);
            for node in row.map_or([Fx::ZERO; idx(ROW)], |(_, row)| *row) {
                w.i32(node.to_raw());
            }
        }
    }

    /// Reads the node values [`ControllerState::encode`] wrote for `organisms`, into a
    /// state with their capacity and nothing compiled; the next `sync` compiles every
    /// genotype. Never panics on bad input.
    ///
    /// # Errors
    /// If the input is cut short.
    ///
    /// # Panics
    /// If the capacity of `organisms` times [`MAX_NODES`] does not fit in `u32`.
    pub fn decode(r: &mut Reader<'_>, organisms: &Organisms) -> Result<Self, CanonError> {
        let mut state = Self::with_capacity(organisms.capacity());
        state.ids.extend_from_slice(organisms.ids());
        for node in &mut state.nodes[..idx(organisms.len() * ROW)] {
            *node = Fx::from_raw(r.i32()?);
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests;
