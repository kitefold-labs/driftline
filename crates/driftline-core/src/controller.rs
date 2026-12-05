//! The neural controller: a genome's connection and bias genes compiled into a graph of at
//! most 64 nodes, evaluated one propagation step per tick (design doc section 4.3).
//!
//! Node ids are part of what a gene means, so the layout in [`node`] is frozen like the gene
//! encoding; a golden test pins it. Inputs come first, then outputs, then hidden nodes.
//!
//! Only genes with [`Condition::Always`] are expressed. The bonded, surface and interior
//! conditions need clusters, which do not exist yet, so those genes are treated as not
//! expressed.

use crate::gene::Condition;
use crate::genome::Genome;
use crate::genotypes::{GenotypeId, GenotypeTable};
use crate::index::idx;
use crate::organisms::Organisms;
use crate::{Fx, Wide, activation};

/// Most nodes in a graph. A gene naming a node at or past this is dropped.
pub const MAX_NODES: u8 = 64;
/// Number of input nodes: ids `0..INPUTS`.
pub const INPUTS: u8 = 14;
/// Bias the `ingest` and `divide` outputs start with, before the genome's bias genes are
/// added. It makes a genome with no neural genes ask to feed and divide every tick; whether
/// it physically can (stores, energy, room) is for the phase that applies the actions.
pub const DEFAULT_ACTION_BIAS: Fx = Fx::ONE;

/// Nodes per organism in [`ControllerState`], as an index width.
const ROW: u32 = 64;

/// Node ids. Frozen: changing one changes the behaviour of every stored genome.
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
    /// Output: thrust, -1 to 1.
    pub const THRUST: u8 = 14;
    /// Output: turn, -1 to 1.
    pub const TURN: u8 = 15;
    /// Output: ingest when above 0.
    pub const INGEST: u8 = 16;
    /// Output: divide when above 0.
    pub const DIVIDE: u8 = 17;
    /// The first hidden node; hidden nodes run to `MAX_NODES - 1`.
    pub const FIRST_HIDDEN: u8 = 18;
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
    bias: [Wide; 64],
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
        let mut bias = [Wide::ZERO; 64];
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
    /// On entry the input nodes (ids below [`INPUTS`]) must hold this tick's inputs; they are
    /// clamped to -1..=1 here. Every other node is replaced, each computed from the values
    /// the nodes held on entry, so a signal crosses one connection per tick.
    #[allow(
        clippy::missing_panics_doc,
        reason = "cannot panic: weights are at most 128 and node values within 1"
    )]
    pub fn step(&self, nodes: &mut [Fx; 64]) {
        let first = idx(u32::from(INPUTS));
        for input in &mut nodes[..first] {
            *input = activation(*input);
        }
        // Summed in `Wide`: a node can have any number of incoming connections, so the sum
        // is not bounded by the 64 nodes and could overflow `Fx`.
        let mut sums = self.bias;
        for edge in &self.edges {
            let term = edge
                .weight
                .checked_mul(nodes[idx(u32::from(edge.source))])
                .expect("a weight of at most 128 times a value within 1 fits");
            sums[idx(u32::from(edge.target))] += term.widen();
        }
        for (node, sum) in nodes.iter_mut().zip(sums).skip(first) {
            *node = activation(sum.clamp(Fx::MIN.widen(), Fx::MAX.widen()).narrow());
        }
    }
}

/// Node values of every organism, in an array parallel to [`Organisms`]: row `i` is the 64
/// nodes of the organism at index `i`. Also caches each genotype's compiled [`Controller`].
///
/// The node array is sized once. Compiling allocates, but only the first time a genotype is
/// seen, so a tick with no new genotype allocates nothing.
#[derive(Debug)]
pub struct ControllerState {
    capacity: u32,
    /// `capacity * 64` node values.
    nodes: Vec<Fx>,
    /// The organism id each row belongs to, as of the last `sync`.
    ids: Vec<u64>,
    /// Compiled graphs, indexed by `GenotypeId`. Ids are dense and never reused.
    // shortcut: extinct genotypes keep their graph and every tile compiles its own copy,
    // share one cache per genotype table and drop extinct entries when the tick loop exists.
    controllers: Vec<Controller>,
}

impl ControllerState {
    /// State for up to `capacity` organisms, all nodes zero.
    ///
    /// # Panics
    /// If `capacity * 64` does not fit in `u32`.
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
        }
    }

    /// Brings the state in line with `organisms` and `genotypes`. Rows follow their organism
    /// by id when `Organisms::commit` moved it, rows of dead organisms are dropped, newborns
    /// start with every node at zero, and genotypes not seen before are compiled.
    ///
    /// # Panics
    /// If there are more organisms than the capacity.
    pub fn sync(&mut self, organisms: &Organisms, genotypes: &GenotypeTable) {
        if self.ids != organisms.ids() {
            assert!(
                organisms.len() <= self.capacity,
                "controller state capacity exceeded"
            );
            self.realign(organisms.ids());
        }
        for (_, genotype) in genotypes.iter().skip(self.controllers.len()) {
            self.controllers.push(Controller::compile(&genotype.genome));
        }
    }

    /// Moves each surviving row to its organism's new index. Both id lists are strictly
    /// ascending, so this is two linear passes, like `Organisms::commit`.
    fn realign(&mut self, new_ids: &[u64]) {
        // Pass 1: slide the rows whose organism is still alive down over the dead ones.
        let mut kept = 0;
        let mut new = new_ids.iter().peekable();
        for from in 0..self.ids.len() {
            let id = self.ids[from];
            while new.next_if(|n| **n < id).is_some() {}
            if new.peek() == Some(&&id) {
                self.nodes
                    .copy_within(from * 64..(from + 1) * 64, kept * 64);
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
                self.nodes.copy_within(kept * 64..(kept + 1) * 64, to * 64);
            } else {
                self.nodes[to * 64..(to + 1) * 64].fill(Fx::ZERO);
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

    /// The 64 node values of the organism at `index`.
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
        let nodes = &mut self.nodes.as_chunks_mut::<64>().0[idx(index)];
        controller.step(nodes);
        nodes
    }
}

#[cfg(test)]
mod tests;
