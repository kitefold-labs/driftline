use super::*;
use crate::gene::{Condition, Gene, HomologyId};
use crate::genome::Genome;
use crate::organisms::Organism;

/// Raw units per whole unit.
const UNIT: i32 = 65_536;

#[path = "../../tests/common/splitmix.rs"]
mod splitmix;
use splitmix::SplitMix64;

/// One organism per raw `(x, y)`, with ids 0, 1, 2, ..., and a grid built over them.
fn world(grid: SpatialGrid, positions: &[(i32, i32)]) -> (Organisms, SpatialGrid) {
    let births: Vec<Organism> = (0..)
        .zip(positions)
        .map(|(id, p)| Organism {
            id,
            x: Fx::from_raw(p.0),
            y: Fx::from_raw(p.1),
            ..Organism::default()
        })
        .collect();
    let mut organisms = Organisms::with_capacity(u32::try_from(positions.len()).unwrap());
    organisms.commit(&[], &births);
    let mut grid = grid;
    grid.rebuild(&organisms);
    (organisms, grid)
}

fn micro(positions: &[(i32, i32)]) -> (Organisms, SpatialGrid) {
    world(SpatialGrid::micro(1_024), positions)
}

/// The inputs of the organism at `index`, as raw values in node order.
fn inputs(o: &Organisms, patch: &MicroPatch, grid: &SpatialGrid, index: u32) -> [i32; 19] {
    let mut out = [Fx::MAX; 19];
    sense(o, patch, grid, index, &mut out);
    out.map(Fx::to_raw)
}

/// The three neighbour inputs: x offset, y offset, distance.
fn neighbour(positions: &[(i32, i32)], index: u32) -> [i32; 3] {
    let (o, grid) = micro(positions);
    let all = inputs(&o, &MicroPatch::new(), &grid, index);
    [all[11], all[12], all[13]]
}

fn contact(positions: &[(i32, i32)]) -> i32 {
    let (o, grid) = micro(positions);
    inputs(&o, &MicroPatch::new(), &grid, 0)[10]
}

/// A patch whose inorganic field of `element` is `f(x, y)` raw.
fn field(patch: &mut MicroPatch, element: Element, f: impl Fn(i32, i32) -> i32) {
    for (y, yi) in (0..crate::micro::SIDE).zip(0..) {
        for (x, xi) in (0..crate::micro::SIDE).zip(0..) {
            let value = Fx::from_raw(f(xi, yi));
            patch.set(Pool::Inorganic, element, x, y, value).unwrap();
        }
    }
}

#[test]
fn gradient_has_the_sign_and_size_of_the_slope() {
    let mut patch = MicroPatch::new();
    // Carbon rises 100 raw per cell along x; nitrogen falls 30 raw per cell along y.
    field(&mut patch, Element::Carbon, |x, _| 100 * x);
    field(&mut patch, Element::Nitrogen, |_, y| 5_000 - 30 * y);
    // Detritus is not sensed.
    patch
        .set(Pool::Detritus, Element::Phosphorus, 11, 20, Fx::ONE)
        .unwrap();
    let (o, grid) = micro(&[(10 * UNIT + 40_000, 20 * UNIT + 7)]);
    let got = inputs(&o, &patch, &grid, 0);
    // The slope times 64: (1100 - 900) * 64 / 2, and (4370 - 4430) * 64 / 2.
    assert_eq!(got[..6], [6_400, 0, 0, -1_920, 0, 0]);
}

#[test]
fn gradient_at_the_patch_edge_is_one_sided() {
    let mut patch = MicroPatch::new();
    field(&mut patch, Element::Phosphorus, |x, y| 100 * x + 10 * y);
    // The four corners and one interior point: on a linear ramp all read the same slope.
    let far = 128 * UNIT - 1;
    let (o, grid) = micro(&[
        (0, 0),
        (far, 0),
        (0, far),
        (far, far),
        (50 * UNIT, 50 * UNIT),
    ]);
    for index in 0..5 {
        let got = inputs(&o, &patch, &grid, index);
        assert_eq!(got[..6], [0, 0, 0, 0, 6_400, 640], "organism {index}");
    }
}

#[test]
fn steep_gradients_clamp_to_one() {
    let mut patch = MicroPatch::new();
    field(&mut patch, Element::Carbon, |x, y| {
        UNIT * x + UNIT * (127 - y)
    });
    let (o, grid) = micro(&[(64 * UNIT, 64 * UNIT)]);
    assert_eq!(inputs(&o, &patch, &grid, 0)[..2], [UNIT, -UNIT]);
}

#[test]
fn a_shallow_settled_field_still_gives_a_gradient() {
    // 8 raw per cell is the largest slope `MicroPatch::diffuse` leaves in place at its
    // maximum rate. Unscaled it would be 0.0001; scaled it is 512 raw.
    let mut patch = MicroPatch::new();
    field(&mut patch, Element::Carbon, |x, _| 8 * x);
    let (o, grid) = micro(&[(64 * UNIT, 64 * UNIT)]);
    assert_eq!(inputs(&o, &patch, &grid, 0)[0], 512);
}

#[test]
fn gradient_is_zero_off_the_patch() {
    // A grid twice the patch's width: positions past 128 have no chemical field under them.
    let mut patch = MicroPatch::new();
    field(&mut patch, Element::Carbon, |x, y| 100 * x + 100 * y);
    let (o, grid) = world(SpatialGrid::new(32, 3, 4), &[(200 * UNIT, 10 * UNIT)]);
    assert_eq!(inputs(&o, &patch, &grid, 0)[..6], [0; 6]);
}

#[test]
fn energy_and_stores_are_scaled_and_clamped() {
    let mut organisms = Organisms::with_capacity(1);
    organisms.commit(
        &[],
        &[Organism {
            energy: Fx::from_int(512),
            c: Fx::from_int(128),
            n: Fx::from_int(1_000),
            p: Fx::from_raw(-512),
            ..Organism::default()
        }],
    );
    let mut grid = SpatialGrid::micro(1);
    grid.rebuild(&organisms);
    let got = inputs(&organisms, &MicroPatch::new(), &grid, 0);
    // 512 / 1024, 128 / 512, 1000 / 512 clamped to 1, and a raw -512 / 512.
    assert_eq!(got[6..10], [UNIT / 2, UNIT / 4, UNIT, -1]);
}

#[test]
fn an_organism_alone_senses_no_neighbour() {
    assert_eq!(neighbour(&[(5 * UNIT, 5 * UNIT)], 0), [0, 0, UNIT]);
    assert_eq!(contact(&[(5 * UNIT, 5 * UNIT)]), 0);
}

#[test]
fn neighbour_offset_and_distance_are_fractions_of_the_cell() {
    // 2 units right and 4 units up of the 8-unit cell: 2/8, -4/8, and (4 + 16) / 64.
    let positions = [(20 * UNIT, 20 * UNIT), (22 * UNIT, 16 * UNIT)];
    assert_eq!(
        neighbour(&positions, 0),
        [UNIT / 4, -UNIT / 2, 20 * UNIT / 64]
    );
    assert_eq!(
        neighbour(&positions, 1),
        [-UNIT / 4, UNIT / 2, 20 * UNIT / 64]
    );
}

#[test]
fn sensing_stops_at_exactly_one_grid_cell() {
    let me = (4 * UNIT, 4 * UNIT);
    // Exactly 8 units away is seen, at the full distance.
    assert_eq!(neighbour(&[me, (12 * UNIT, 4 * UNIT)], 0), [UNIT, 0, UNIT]);
    assert_eq!(neighbour(&[me, (4 * UNIT, 12 * UNIT)], 0), [0, UNIT, UNIT]);
    // One raw unit further is not, although it is still inside the 3x3 cells.
    assert_eq!(neighbour(&[me, (12 * UNIT + 1, 4 * UNIT)], 0), [0, 0, UNIT]);
    assert_eq!(neighbour(&[me, (4 * UNIT, 12 * UNIT + 1)], 0), [0, 0, UNIT]);
    // A diagonal 6 units across: 8 units is reached at sqrt(28) units up, 346,783.9 raw.
    let inside = (10 * UNIT, 4 * UNIT + 346_783);
    let outside = (10 * UNIT, 4 * UNIT + 346_784);
    assert_ne!(neighbour(&[me, inside], 0)[0], 0);
    assert_eq!(neighbour(&[me, outside], 0), [0, 0, UNIT]);
}

#[test]
fn nearest_neighbour_wins_and_ties_go_to_the_lowest_index() {
    // Index 1 is the subject. Indices 0 and 2 are both 8 units away; the grid yields
    // index 2 first (its row comes first), but index 0 must win.
    let above_first = [
        (20 * UNIT, 28 * UNIT),
        (20 * UNIT, 20 * UNIT),
        (20 * UNIT, 12 * UNIT),
    ];
    assert_eq!(neighbour(&above_first, 1), [0, UNIT, UNIT]);
    let below_first = [
        (20 * UNIT, 12 * UNIT),
        (20 * UNIT, 20 * UNIT),
        (20 * UNIT, 28 * UNIT),
    ];
    assert_eq!(neighbour(&below_first, 1), [0, -UNIT, UNIT]);
    // A strictly nearer organism wins whatever its index.
    let nearer_last = [
        (20 * UNIT, 28 * UNIT),
        (20 * UNIT, 20 * UNIT),
        (24 * UNIT, 20 * UNIT),
    ];
    assert_eq!(neighbour(&nearer_last, 1), [UNIT / 2, 0, UNIT / 4]);
    // Two organisms at one point see each other at distance 0.
    assert_eq!(neighbour(&[(UNIT, UNIT), (UNIT, UNIT)], 1), [0, 0, 0]);
}

#[test]
fn contact_is_within_the_contact_radius() {
    let me = (30 * UNIT, 30 * UNIT);
    assert_eq!(contact(&[me, (31 * UNIT, 30 * UNIT)]), UNIT);
    assert_eq!(contact(&[me, (30 * UNIT, 29 * UNIT)]), UNIT);
    assert_eq!(contact(&[me, (31 * UNIT + 1, 30 * UNIT)]), 0);
    // The nearest neighbour decides: a touching one further down the list still counts.
    assert_eq!(
        contact(&[me, (33 * UNIT, 30 * UNIT), (30 * UNIT, 30 * UNIT + 9)]),
        UNIT
    );
}

/// What `sense` must report for the neighbour inputs, by scanning every organism.
fn brute_force(o: &Organisms, cell_units: i64, index: u32) -> [i32; 3] {
    let raw = |v: &[Fx], i: u32| i64::from(v[idx(i)].to_raw());
    let cell = cell_units * i64::from(UNIT);
    let mut best: Option<(i64, i64, i64)> = None;
    for other in (0..o.len()).filter(|other| *other != index) {
        let dx = raw(o.xs(), other) - raw(o.xs(), index);
        let dy = raw(o.ys(), other) - raw(o.ys(), index);
        let distance = dx * dx + dy * dy;
        // Strictly nearer only, scanning in index order, so the lowest index keeps a tie.
        if distance <= cell * cell && best.is_none_or(|b| distance < b.0) {
            best = Some((distance, dx, dy));
        }
    }
    let fraction = |v: i64| i32::try_from(v).unwrap();
    best.map_or([0, 0, UNIT], |(distance, dx, dy)| {
        [
            fraction(dx / cell_units),
            fraction(dy / cell_units),
            fraction(distance / (cell_units * cell_units * i64::from(UNIT))),
        ]
    })
}

#[test]
fn nearest_neighbour_matches_a_brute_force_scan() {
    // (cells per side, cell shift, organisms): the Micro grid sparse and crowded, then
    // 4-unit cells. Crowded runs put many organisms within reach of each other.
    for (side, shift, count, seed) in [
        (16, 3, 60, 0x0D21_F71E_5EED_0301_u64),
        (16, 3, 900, 0x0D21_F71E_5EED_0302),
        (32, 2, 900, 0x0D21_F71E_5EED_0303),
    ] {
        let mut rng = SplitMix64(seed);
        // Whole-unit positions for a third of them, so exact ties and exact-reach cases occur.
        let positions: Vec<(i32, i32)> = (0..count)
            .map(|i| {
                let (x, y) = (rng.below(128 * UNIT), rng.below(128 * UNIT));
                if i % 3 == 0 {
                    (x / UNIT * UNIT, y / UNIT * UNIT)
                } else {
                    (x, y)
                }
            })
            .collect();
        let (o, grid) = world(SpatialGrid::new(side, shift, count), &positions);
        let patch = MicroPatch::new();
        let mut seen = 0;
        for index in 0..o.len() {
            let got = inputs(&o, &patch, &grid, index);
            let want = brute_force(&o, 1 << shift, index);
            assert_eq!(got[11..14], want, "organism {index}, seed {seed:#x}");
            seen += u32::from(want != [0, 0, UNIT]);
        }
        assert!(
            seen > count / 4,
            "only {seen} of {count} had a neighbour in reach"
        );
    }
}

#[test]
fn every_input_is_within_one() {
    let mut rng = SplitMix64(0x0D21_F71E_5EED_0304);
    let mut patch = MicroPatch::new();
    for element in Element::ALL {
        field(&mut patch, element, |x, y| {
            ((x * 7_919 + y * 104_729) % 64) * UNIT
        });
    }
    let positions: Vec<(i32, i32)> = (0..500)
        .map(|_| (rng.below(128 * UNIT), rng.below(128 * UNIT)))
        .collect();
    let (o, grid) = micro(&positions);
    let reserved = [
        node::LIGHT,
        node::TEMPERATURE,
        node::NEIGHBOUR_SIMILARITY,
        node::SIGNAL_IN,
        node::BOND_COUNT,
    ];
    for index in 0..o.len() {
        let all = inputs(&o, &patch, &grid, index);
        for value in all {
            assert!((-UNIT..=UNIT).contains(&value), "organism {index}: {value}");
        }
        for node in reserved {
            assert_eq!(
                all[idx(u32::from(node))],
                0,
                "organism {index}: node {node}"
            );
        }
    }
}

#[test]
#[should_panic(expected = "grid is stale")]
fn sensing_with_a_stale_grid_panics() {
    let (mut o, grid) = micro(&[(UNIT, UNIT)]);
    o.commit(&[], &[]);
    let _ = inputs(&o, &MicroPatch::new(), &grid, 0);
}

#[test]
fn actions_follow_the_output_nodes() {
    // Genotype 0 has no neural genes. Genotype 1 thrusts at -0.5, turns at 1, and
    // switches ingest and divide off: ingest by exactly cancelling the default bias.
    let bias = |id, node, value| Gene::node_bias(HomologyId(id), Condition::Always, node, value);
    let mut genotypes = GenotypeTable::new();
    let tau = Fx::from_raw(1 << 14);
    genotypes.intern(Genome::new(vec![]).unwrap(), tau);
    genotypes.intern(
        Genome::new(vec![
            bias(1, node::THRUST, -128),
            bias(2, node::TURN, 300),
            bias(3, node::INGEST, -256),
            bias(4, node::DIVIDE, -1_000),
        ])
        .unwrap(),
        tau,
    );
    let mut organisms = Organisms::with_capacity(4);
    let row = |id, genotype| Organism {
        id,
        genotype,
        ..Organism::default()
    };
    organisms.commit(&[], &[row(1, 0), row(2, 1), row(3, 0)]);
    let mut grid = SpatialGrid::micro(4);
    grid.rebuild(&organisms);
    let mut state = ControllerState::with_capacity(4);
    // Starts with stale rows, which must be replaced and not appended to.
    let mut actions = Actions::with_capacity(4);
    for _ in 0..2 {
        sense_and_decide(
            &organisms,
            &MicroPatch::new(),
            &grid,
            &genotypes,
            &mut state,
            &mut actions,
        );
    }
    let half = Fx::from_raw(UNIT / 2);
    assert_eq!(actions.thrust(), [Fx::ZERO, -half, Fx::ZERO]);
    assert_eq!(actions.turn(), [Fx::ZERO, Fx::ONE, Fx::ZERO]);
    assert_eq!(actions.ingest(), [true, false, true]);
    assert_eq!(actions.divide(), [true, false, true]);
}
