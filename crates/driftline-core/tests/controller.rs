//! Tests for the sense phase end to end: it changes no world state, repeats exactly, and a
//! hand-written genome climbs a nutrient gradient.

use driftline_core::controller::node;
use driftline_core::index::idx;
use driftline_core::micro::{Element, Pool, SIDE};
use driftline_core::{
    Actions, Condition, ControllerState, Fx, Gene, Genome, GenotypeTable, HomologyId, MicroPatch,
    Organism, Organisms, SpatialGrid, sense_and_decide,
};

/// Raw units per whole unit.
const UNIT: i32 = 65_536;
/// 1.0 as a gene's raw Q8.8 weight.
const ONE: i16 = 256;

fn connection(id: u64, source: u8, target: u8, weight: i16) -> Gene {
    Gene::connection(HomologyId(id), Condition::Always, source, target, weight)
}

fn genome(genes: Vec<Gene>) -> Genome {
    Genome::new(genes).expect("distinct ids")
}

struct World {
    organisms: Organisms,
    patch: MicroPatch,
    grid: SpatialGrid,
    genotypes: GenotypeTable,
    state: ControllerState,
    actions: Actions,
}

impl World {
    /// `rows` in ascending id order; an organism's `genotype` indexes `genomes`.
    fn new(patch: MicroPatch, rows: &[Organism], genomes: Vec<Genome>) -> Self {
        let capacity = u32::try_from(rows.len()).expect("a small test world");
        let mut organisms = Organisms::with_capacity(capacity);
        organisms.commit(&[], rows);
        let mut grid = SpatialGrid::micro(capacity);
        grid.rebuild(&organisms);
        let mut genotypes = GenotypeTable::new();
        for genome in genomes {
            genotypes.intern(genome);
        }
        Self {
            organisms,
            patch,
            grid,
            genotypes,
            state: ControllerState::with_capacity(capacity),
            actions: Actions::with_capacity(capacity),
        }
    }

    fn sense(&mut self) {
        sense_and_decide(
            &self.organisms,
            &self.patch,
            &self.grid,
            &self.genotypes,
            &mut self.state,
            &mut self.actions,
        );
    }

    /// The test's own apply step, standing in for the phase that does not exist yet. Every
    /// organism here faces +x, so thrust moves it along x: half a unit per tick at full
    /// thrust, stopping at the patch edge. Turn, ingest and divide are not applied.
    fn apply(&mut self) {
        let last = Fx::from_raw(i32::try_from(SIDE).expect("128") * UNIT - 1);
        let moved: Vec<Organism> = (0..self.organisms.len())
            .map(|i| {
                let mut o = self.organisms.get(i);
                let step = Fx::from_raw(self.actions.thrust()[idx(i)].to_raw() / 2);
                o.x = (o.x + step).clamp(Fx::ZERO, last);
                o
            })
            .collect();
        // Rows only change through `commit`: every row dies and is born again, moved.
        let all: Vec<u32> = (0..self.organisms.len()).collect();
        self.organisms.commit(&all, &moved);
        self.grid.rebuild(&self.organisms);
    }

    fn rows(&self) -> Vec<Organism> {
        (0..self.organisms.len())
            .map(|i| self.organisms.get(i))
            .collect()
    }

    /// Inorganic carbon in the patch cell under the organism at `index`.
    fn carbon_under(&self, index: u32) -> Fx {
        let o = self.organisms.get(index);
        let cell = |v: Fx| u32::try_from(v.to_int()).expect("on the patch");
        self.patch
            .get(Pool::Inorganic, Element::Carbon, cell(o.x), cell(o.y))
            .expect("on the patch")
    }
}

/// Inorganic carbon changing by `slope` raw per cell along x, and never negative.
fn carbon_ramp(slope: i32) -> MicroPatch {
    let mut patch = MicroPatch::new();
    let base = if slope < 0 { -slope * 127 } else { 0 };
    for y in 0..SIDE {
        for (x, xi) in (0..SIDE).zip(0..) {
            let value = Fx::from_raw(base + slope * xi);
            patch
                .set(Pool::Inorganic, Element::Carbon, x, y, value)
                .expect("in bounds");
        }
    }
    patch
}

/// Three organisms mid-patch, far enough apart not to sense each other, one per genotype:
/// 0 has no neural genes, 1 thrusts up the carbon gradient, 2 thrusts down it.
fn climbers(slope: i32) -> World {
    let rows: Vec<Organism> = (0..3)
        .map(|i| Organism {
            id: u64::from(i),
            genotype: i,
            x: Fx::from_int(64),
            y: Fx::from_int(20 + 40 * i32::try_from(i).expect("small")),
            ..Organism::default()
        })
        .collect();
    let thrust_by_gradient = |weight| connection(1, node::GRADIENT_C_X, node::THRUST, weight);
    World::new(
        carbon_ramp(slope),
        &rows,
        vec![
            genome(vec![]),
            genome(vec![thrust_by_gradient(ONE)]),
            genome(vec![thrust_by_gradient(-ONE)]),
        ],
    )
}

#[test]
fn a_hand_written_genome_climbs_a_nutrient_gradient() {
    // 655 raw per cell is a slope of 0.01 units per cell; rising, then falling along x.
    for slope in [655, -655] {
        let mut w = climbers(slope);
        let start = w.carbon_under(0);
        assert_eq!((w.carbon_under(1), w.carbon_under(2)), (start, start));
        for _ in 0..40 {
            w.sense();
            // The genome with no neural genes asks to feed and divide every tick.
            assert!(w.actions.ingest()[0] && w.actions.divide()[0]);
            assert_eq!(w.actions.turn(), [Fx::ZERO; 3]);
            w.apply();
        }
        // The climber gained at least 10 cells' worth of carbon, whichever way is up.
        let gain = w.carbon_under(1) - start;
        assert!(gain >= Fx::from_raw(6_550), "slope {slope}: gain {gain:?}");
        // Controls: no neural genes means no thrust, so no movement; the reversed weight
        // goes down the gradient by at least 10 cells' worth.
        assert_eq!(w.organisms.get(0).x, Fx::from_int(64), "slope {slope}");
        assert_eq!(w.carbon_under(0), start, "slope {slope}");
        let loss = start - w.carbon_under(2);
        assert!(loss >= Fx::from_raw(6_550), "slope {slope}: loss {loss:?}");
    }
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value in `0..bound`.
    fn below(&mut self, bound: i32) -> i32 {
        let bound = u64::try_from(bound).expect("bound is positive");
        i32::try_from(self.next() % bound).expect("below an i32 bound")
    }
}

/// 300 organisms crowded into a quarter of a patch with random fields, on three genotypes:
/// none, a recurrent one that reads every kind of input, and one with random genes.
fn busy_world() -> World {
    let mut rng = SplitMix64(0x0D21_F71E_5EED_0401);
    let mut patch = MicroPatch::new();
    for pool in [Pool::Inorganic, Pool::Detritus] {
        for element in Element::ALL {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let value = Fx::from_raw(rng.below(4 * UNIT));
                    patch.set(pool, element, x, y, value).expect("in bounds");
                }
            }
        }
    }
    let rows: Vec<Organism> = (0..300)
        .map(|id| Organism {
            id,
            genotype: u32::try_from(id % 3).expect("below 3"),
            birth_tick: id,
            x: Fx::from_raw(rng.below(64 * UNIT)),
            y: Fx::from_raw(rng.below(64 * UNIT)),
            heading: 7,
            energy: Fx::from_raw(rng.below(1_024 * UNIT)),
            c: Fx::from_raw(rng.below(512 * UNIT)),
            n: Fx::from_raw(rng.below(512 * UNIT)),
            p: Fx::from_raw(rng.below(512 * UNIT)),
        })
        .collect();
    let hidden = node::FIRST_HIDDEN;
    let wired = genome(vec![
        connection(1, node::GRADIENT_N_Y, hidden, 3 * ONE),
        connection(2, node::ENERGY, hidden, -ONE),
        connection(3, node::NEIGHBOUR_X, hidden, ONE),
        connection(4, hidden, hidden, ONE / 2),
        connection(5, hidden, node::THRUST, ONE),
        connection(6, node::NEIGHBOUR_DISTANCE, node::TURN, -ONE),
        connection(7, node::CONTACT, node::DIVIDE, -2 * ONE),
        connection(8, hidden, node::INGEST, -4 * ONE),
    ]);
    // Any 16 bits are a weight and any byte a node; out-of-range ones are dropped.
    let random = genome(
        (0..200)
            .map(|id| {
                let [source, target, low, high, ..] = rng.next().to_le_bytes();
                let weight = i16::from_le_bytes([low, high]);
                connection(id, source % 80, target % 80, weight)
            })
            .collect(),
    );
    World::new(patch, &rows, vec![genome(vec![]), wired, random])
}

#[test]
fn the_sense_phase_changes_no_world_state() {
    let mut w = busy_world();
    let rows = w.rows();
    let generation = w.organisms.generation();
    let mut patch = Vec::new();
    w.patch.encode(&mut patch);
    let live: Vec<u32> = w.genotypes.iter().map(|(_, g)| g.live_count).collect();

    for _ in 0..5 {
        w.sense();
    }

    assert_eq!(w.rows(), rows);
    assert_eq!(w.organisms.generation(), generation);
    let mut after = Vec::new();
    w.patch.encode(&mut after);
    assert!(after == patch, "the patch changed");
    let live_after: Vec<u32> = w.genotypes.iter().map(|(_, g)| g.live_count).collect();
    assert_eq!(live_after, live);
    // The grid still answers for the same organisms: it was not invalidated either.
    w.sense();

    // The phase did real work: one action row per organism, and every action in use.
    assert_eq!(w.actions.thrust().len(), 300);
    assert!(w.actions.thrust().iter().any(|t| *t > Fx::ZERO));
    assert!(w.actions.thrust().iter().any(|t| *t < Fx::ZERO));
    assert!(w.actions.turn().iter().any(|t| *t != Fx::ZERO));
    for flags in [w.actions.ingest(), w.actions.divide()] {
        assert!(flags.contains(&true) && flags.contains(&false));
    }
}

/// Every node of every organism and every action after 12 ticks of sensing and moving,
/// as bytes.
fn run() -> Vec<u8> {
    let mut w = busy_world();
    for _ in 0..12 {
        w.sense();
        w.apply();
    }
    w.sense();
    let mut out = Vec::new();
    for i in 0..w.organisms.len() {
        for value in w.state.nodes(i) {
            out.extend_from_slice(&value.to_raw().to_le_bytes());
        }
        out.extend_from_slice(&w.actions.thrust()[idx(i)].to_raw().to_le_bytes());
        out.extend_from_slice(&w.actions.turn()[idx(i)].to_raw().to_le_bytes());
        out.push(u8::from(w.actions.ingest()[idx(i)]));
        out.push(u8::from(w.actions.divide()[idx(i)]));
    }
    out
}

#[test]
fn repeating_a_run_gives_identical_state() {
    let first = run();
    // 64 nodes and two actions of 4 bytes each, plus two flags, per organism.
    assert_eq!(first.len(), 300 * (64 * 4 + 4 + 4 + 2));
    assert!(first == run(), "two runs differ");
}
