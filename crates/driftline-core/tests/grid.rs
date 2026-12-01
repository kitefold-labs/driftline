//! Tests for `SpatialGrid`: neighbour queries against a brute-force scan.

use driftline_core::index::idx;
use driftline_core::{Fx, Organism, Organisms, SpatialGrid};

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A raw position in `0..bound`.
    fn below(&mut self, bound: i32) -> i32 {
        let bound = u64::try_from(bound).expect("bound is positive");
        i32::try_from(self.next() % bound).expect("below an i32 bound")
    }
}

/// Raw units per whole unit.
const UNIT: i32 = 65_536;

fn at(id: u64, x_raw: i32, y_raw: i32) -> Organism {
    Organism {
        id,
        x: Fx::from_raw(x_raw),
        y: Fx::from_raw(y_raw),
        ..Organism::default()
    }
}

/// Storage holding one organism per `(x_raw, y_raw)`, with ids 0, 1, 2, ...
fn placed(capacity: u32, positions: &[(i32, i32)]) -> Organisms {
    let births: Vec<Organism> = (0..)
        .zip(positions)
        .map(|(id, p)| at(id, p.0, p.1))
        .collect();
    let mut o = Organisms::with_capacity(capacity);
    o.commit(&[], &births);
    o
}

fn query(grid: &SpatialGrid, o: &Organisms, x_raw: i32, y_raw: i32) -> Vec<u32> {
    grid.neighbours(o, Fx::from_raw(x_raw), Fx::from_raw(y_raw))
        .collect()
}

/// What `neighbours` must return, by scanning every organism for each of the 3x3 cells in
/// row-major order. Cells come from whole-unit division, not the grid's own shift.
fn brute_force(o: &Organisms, side: i32, cell_units: i32, x_raw: i32, y_raw: i32) -> Vec<u32> {
    let cell = |raw: i32| Fx::from_raw(raw).to_int() / cell_units;
    let (cx, cy) = (cell(x_raw), cell(y_raw));
    let mut out = Vec::new();
    for ny in (cy - 1).max(0)..=(cy + 1).min(side - 1) {
        for nx in (cx - 1).max(0)..=(cx + 1).min(side - 1) {
            for i in 0..o.len() {
                let (x, y) = (o.xs()[idx(i)].to_raw(), o.ys()[idx(i)].to_raw());
                if cell(x) == nx && cell(y) == ny {
                    out.push(i);
                }
            }
        }
    }
    out
}

/// Random organisms, queried from every organism's position and from random points.
fn check_against_brute_force(side: u32, cell_shift: u32, count: u32, seed: u64) {
    let side_i = i32::try_from(side).expect("test grid side fits in i32");
    let cell_units = 1 << cell_shift;
    let extent_raw = side_i * cell_units * UNIT;
    let mut rng = SplitMix64(seed);
    let positions: Vec<(i32, i32)> = (0..count)
        .map(|_| (rng.below(extent_raw), rng.below(extent_raw)))
        .collect();
    let o = placed(count, &positions);
    let mut grid = SpatialGrid::new(side, cell_shift, count);
    grid.rebuild(&o);
    let points = (0..200).map(|_| (rng.below(extent_raw), rng.below(extent_raw)));
    for (x, y) in positions.iter().copied().chain(points) {
        assert_eq!(
            query(&grid, &o, x, y),
            brute_force(&o, side_i, cell_units, x, y),
            "query at raw ({x}, {y})"
        );
    }
}

#[test]
fn micro_grid_matches_brute_force() {
    let o = placed(4, &[(0, 0), (127 * UNIT, 127 * UNIT)]);
    let mut grid = SpatialGrid::micro(4);
    grid.rebuild(&o);
    // 8-unit cells: 7.99 is still the first cell's neighbourhood, 16.0 is out of it.
    assert_eq!(query(&grid, &o, 8 * UNIT - 1, 15 * UNIT), [0]);
    assert_eq!(query(&grid, &o, 16 * UNIT, 0), [0_u32; 0]);
    assert_eq!(query(&grid, &o, 127 * UNIT, 112 * UNIT), [1]);
    check_against_brute_force(16, 3, 700, 0x0D21_F71E_5EED_0201);
}

#[test]
fn sparse_and_dense_grids_match_brute_force() {
    // Mostly empty cells.
    check_against_brute_force(16, 3, 20, 0x0D21_F71E_5EED_0202);
    // A different shape, as Meso will use: 32x32 cells of 4 units.
    check_against_brute_force(32, 2, 900, 0x0D21_F71E_5EED_0203);
    // One cell: every organism is everyone's neighbour.
    check_against_brute_force(1, 7, 50, 0x0D21_F71E_5EED_0204);
}

#[test]
fn empty_storage_gives_empty_queries() {
    let o = Organisms::with_capacity(8);
    let mut grid = SpatialGrid::micro(8);
    grid.rebuild(&o);
    assert_eq!(query(&grid, &o, 0, 0), [0_u32; 0]);
    assert_eq!(query(&grid, &o, 64 * UNIT, 64 * UNIT), [0_u32; 0]);
}

#[test]
fn corners_and_edges_are_clipped_not_wrapped() {
    // One organism in each cell of a 4x4 grid of 1-unit cells; id = y * 4 + x.
    let positions: Vec<(i32, i32)> = (0..16).map(|i| ((i % 4) * UNIT, (i / 4) * UNIT)).collect();
    let o = placed(16, &positions);
    let mut grid = SpatialGrid::new(4, 0, 16);
    grid.rebuild(&o);
    // Corners see 4 cells, edges 6, the interior 9, all in row-major order.
    assert_eq!(query(&grid, &o, 0, 0), [0, 1, 4, 5]);
    assert_eq!(query(&grid, &o, 3 * UNIT, 0), [2, 3, 6, 7]);
    assert_eq!(query(&grid, &o, 0, 3 * UNIT), [8, 9, 12, 13]);
    assert_eq!(
        query(&grid, &o, 4 * UNIT - 1, 4 * UNIT - 1),
        [10, 11, 14, 15]
    );
    assert_eq!(query(&grid, &o, UNIT, 0), [0, 1, 2, 4, 5, 6]);
    assert_eq!(query(&grid, &o, 0, 2 * UNIT), [4, 5, 8, 9, 12, 13]);
    assert_eq!(
        query(&grid, &o, 2 * UNIT, UNIT),
        [1, 2, 3, 5, 6, 7, 9, 10, 11]
    );
}

#[test]
fn many_organisms_in_one_cell_come_out_in_id_order() {
    // Ids ascend while positions inside the cell descend, so order by position would differ.
    let positions: Vec<(i32, i32)> = (0..100)
        .map(|i| (9 * UNIT - i * 100, 9 * UNIT - i))
        .collect();
    let o = placed(128, &positions);
    let mut grid = SpatialGrid::micro(128);
    grid.rebuild(&o);
    let found = query(&grid, &o, 8 * UNIT, 8 * UNIT);
    assert_eq!(found, (0..100).collect::<Vec<u32>>());
    let ids: Vec<u64> = found.iter().map(|i| o.ids()[idx(*i)]).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn rebuild_after_commit_follows_the_new_indices() {
    let mut o = Organisms::with_capacity(8);
    o.commit(
        &[],
        &[
            at(10, UNIT, UNIT),
            at(20, 2 * UNIT, UNIT),
            at(30, 100 * UNIT, UNIT),
        ],
    );
    let mut grid = SpatialGrid::micro(8);
    grid.rebuild(&o);
    assert_eq!(query(&grid, &o, 0, 0), [0, 1]);
    assert_eq!(query(&grid, &o, 100 * UNIT, 0), [2]);
    // Id 10 dies; id 5 is born beside id 30 and id 25 beside id 20.
    o.commit(&[0], &[at(5, 101 * UNIT, UNIT), at(25, 3 * UNIT, UNIT)]);
    grid.rebuild(&o);
    assert_eq!(o.ids(), [5, 20, 25, 30]);
    assert_eq!(query(&grid, &o, 0, 0), [1, 2]);
    assert_eq!(query(&grid, &o, 100 * UNIT, 0), [0, 3]);
}

#[test]
#[should_panic(expected = "position is outside the grid")]
fn a_negative_position_panics_in_rebuild() {
    SpatialGrid::micro(4).rebuild(&placed(4, &[(UNIT, -1)]));
}

#[test]
#[should_panic(expected = "position is outside the grid")]
fn a_position_at_the_extent_panics_in_rebuild() {
    SpatialGrid::micro(4).rebuild(&placed(4, &[(128 * UNIT, UNIT)]));
}

#[test]
#[should_panic(expected = "position is outside the grid")]
fn a_query_outside_the_grid_panics() {
    let o = Organisms::with_capacity(4);
    let mut grid = SpatialGrid::micro(4);
    grid.rebuild(&o);
    let _ = grid.neighbours(&o, Fx::from_raw(0), Fx::from_raw(128 * UNIT));
}

#[test]
#[should_panic(expected = "grid is stale")]
fn a_query_before_the_first_rebuild_panics() {
    let o = Organisms::with_capacity(4);
    let _ = SpatialGrid::micro(4).neighbours(&o, Fx::from_raw(0), Fx::from_raw(0));
}

#[test]
#[should_panic(expected = "grid is stale")]
fn a_query_after_a_commit_without_a_rebuild_panics() {
    let mut o = placed(4, &[(0, 0), (UNIT, UNIT)]);
    let mut grid = SpatialGrid::micro(4);
    grid.rebuild(&o);
    o.commit(&[0], &[]);
    let _ = grid.neighbours(&o, Fx::from_raw(0), Fx::from_raw(0));
}

#[test]
#[should_panic(expected = "grid extent must be within 1 to 32768 units")]
fn a_grid_with_no_cells_panics() {
    let _ = SpatialGrid::new(0, 3, 4);
}

/// `cell_shift <= 15` keeps `FRAC_BITS + cell_shift` below 32 in the cell lookup, even
/// for a one-cell grid whose extent would otherwise be in range.
#[test]
#[should_panic(expected = "grid extent must be within 1 to 32768 units")]
fn a_cell_shift_above_fifteen_panics() {
    let _ = SpatialGrid::new(1, 16, 4);
}

#[test]
#[should_panic(expected = "grid capacity exceeded")]
fn more_organisms_than_the_capacity_panics() {
    SpatialGrid::micro(1).rebuild(&placed(2, &[(0, 0), (UNIT, UNIT)]));
}

#[test]
#[should_panic(expected = "grid extent must be within 1 to 32768 units")]
fn an_extent_past_the_fx_range_panics() {
    let _ = SpatialGrid::new(4_097, 3, 1);
}
