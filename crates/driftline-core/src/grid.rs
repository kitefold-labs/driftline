//! `SpatialGrid`: a counting-sort uniform grid over one tile's organisms (design doc
//! section 4.4).
//!
//! Compressed sparse row layout: `entries` holds organism indices grouped by cell, and
//! `cell_start` holds where each cell's group begins. `rebuild` is two passes over the
//! organisms plus a prefix sum over the cells. Organisms are stored in ascending `EntityId`
//! order and are scattered in that order, so every cell's group is ascending by `EntityId`
//! without a sort.

use crate::Fx;
use crate::fx::FRAC_BITS;
use crate::index::idx;
use crate::micro;
use crate::organisms::Organisms;

/// Micro cells are `2^3 = 8` units wide, so the 128-unit patch is a 16x16 grid. The design
/// doc leaves the size open; it caps sensing radius, so changing it retunes behaviour.
pub const MICRO_CELL_SHIFT: u32 = 3;

/// The spatial index of one tile. Sized once; `rebuild` and `neighbours` never allocate.
#[derive(Debug)]
pub struct SpatialGrid {
    /// Cells along one side.
    side: u32,
    /// log2 of the cell width in whole units.
    cell_shift: u32,
    /// Most organisms `rebuild` accepts. Separate from the `Organisms` capacity: the caller
    /// sizes both, and `rebuild` panics if the organisms outnumber this.
    capacity: u32,
    /// `Organisms::generation` at the last `rebuild`; `None` before the first.
    built_for: Option<u64>,
    /// `side * side + 1` offsets into `entries`: cell `c` is `cell_start[c]..cell_start[c + 1]`.
    cell_start: Vec<u32>,
    /// Organism indices, grouped by cell in row-major cell order.
    entries: Vec<u32>,
    /// Scratch: each organism's cell, carried from the counting pass to the scatter pass.
    cell_of: Vec<u32>,
}

impl SpatialGrid {
    /// A grid of `side * side` cells, each `2^cell_shift` units wide, for up to `capacity`
    /// organisms. Positions run from 0 up to, but not including, `side << cell_shift`.
    ///
    /// # Panics
    /// If `side` is 0, if `cell_shift` is above 15, or if the extent is past 32768 units,
    /// the largest an `Fx` can address.
    #[must_use]
    pub fn new(side: u32, cell_shift: u32, capacity: u32) -> Self {
        assert!(
            cell_shift <= 15 && (1..=32_768 >> cell_shift).contains(&side),
            "grid extent must be within 1 to 32768 units"
        );
        Self {
            side,
            cell_shift,
            capacity,
            built_for: None,
            cell_start: vec![0; idx(side * side + 1)],
            entries: Vec::with_capacity(idx(capacity)),
            cell_of: Vec::with_capacity(idx(capacity)),
        }
    }

    /// The Micro grid: 8-unit cells over the 128-unit patch.
    #[must_use]
    pub fn micro(capacity: u32) -> Self {
        Self::new(micro::SIDE >> MICRO_CELL_SHIFT, MICRO_CELL_SHIFT, capacity)
    }

    /// Width of one cell in whole units. Sensing reaches no further than this, which is
    /// what makes the 3x3 `neighbours` query enough.
    #[must_use]
    pub fn cell_size(&self) -> u32 {
        1 << self.cell_shift
    }

    /// The cell column and row holding `(x, y)`. Panics rather than clamps, because a
    /// position off the patch is a bug upstream.
    fn cell_xy(&self, x: Fx, y: Fx) -> (u32, u32) {
        // The shift drops the fraction bits and the offset within the cell: no division.
        let coord = |v: Fx| {
            u32::try_from(v.to_raw())
                .ok()
                .map(|raw| raw >> (FRAC_BITS + self.cell_shift))
                .filter(|c| *c < self.side)
                .expect("position is outside the grid")
        };
        (coord(x), coord(y))
    }

    /// Re-indexes `organisms`. Indices handed out by `neighbours` refer to the arrays as
    /// they are now; after any `Organisms::commit`, `neighbours` panics until the grid is
    /// rebuilt.
    ///
    /// # Panics
    /// If there are more organisms than the capacity, or a position is negative or not
    /// below the extent.
    pub fn rebuild(&mut self, organisms: &Organisms) {
        let count = organisms.len();
        assert!(count <= self.capacity, "grid capacity exceeded");
        let cells = self.side * self.side;

        // Pass 1: count each cell's organisms, one slot up, so the prefix sum below leaves
        // `cell_start[c]` at the start of cell `c`.
        self.cell_start.fill(0);
        self.cell_of.clear();
        for (x, y) in organisms.xs().iter().zip(organisms.ys()) {
            let (cx, cy) = self.cell_xy(*x, *y);
            let cell = cy * self.side + cx;
            self.cell_of.push(cell);
            self.cell_start[idx(cell + 1)] += 1;
        }
        for cell in 0..cells {
            self.cell_start[idx(cell + 1)] += self.cell_start[idx(cell)];
        }

        // Pass 2: scatter in index order, which is id order, using each start as a cursor.
        self.entries.resize(idx(count), 0);
        for (index, cell) in (0..count).zip(&self.cell_of) {
            let cursor = &mut self.cell_start[idx(*cell)];
            self.entries[idx(*cursor)] = index;
            *cursor += 1;
        }
        // Each cursor now sits at the next cell's start; shift them back up by one cell.
        self.cell_start.copy_within(..idx(cells), 1);
        self.cell_start[0] = 0;
        self.built_for = Some(organisms.generation());
    }

    /// Indices into `organisms` of those in the 3x3 cells around `(x, y)`.
    ///
    /// Cells come in row-major order and each cell's organisms in ascending `EntityId`
    /// order. The patch edge is closed: cells past it are skipped, not wrapped. An organism
    /// querying its own position finds itself among the results.
    ///
    /// `organisms` must be the storage the grid was last rebuilt from. The check compares
    /// commit counts, so it catches a missed rebuild after `commit`; it cannot tell two
    /// different `Organisms` apart.
    ///
    /// # Panics
    /// If the grid has not been rebuilt since `organisms` last changed, or if `(x, y)` is
    /// negative or not below the extent.
    pub fn neighbours(
        &self,
        organisms: &Organisms,
        x: Fx,
        y: Fx,
    ) -> impl Iterator<Item = u32> + '_ {
        assert!(
            self.built_for == Some(organisms.generation()),
            "grid is stale: rebuild it after Organisms::commit"
        );
        let (cx, cy) = self.cell_xy(x, y);
        let first = cx.saturating_sub(1);
        let last = (cx + 1).min(self.side - 1);
        // A row's cells are adjacent in `entries`, so each row is one slice.
        (cy.saturating_sub(1)..=(cy + 1).min(self.side - 1)).flat_map(move |row| {
            let start = self.cell_start[idx(row * self.side + first)];
            let end = self.cell_start[idx(row * self.side + last + 1)];
            self.entries[idx(start)..idx(end)].iter().copied()
        })
    }
}
