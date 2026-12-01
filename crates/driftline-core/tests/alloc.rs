//! Steady-state ticks allocate nothing. This file holds exactly one test, so no other test
//! thread can allocate while the counter is being read.

// A global allocator can only be written with `unsafe`; it defers to `System` unchanged.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering};

use driftline_core::index::idx;
use driftline_core::{Fx, Organism, Organisms, SpatialGrid};

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

/// `System`, counting every allocation. `realloc` and `alloc_zeroed` are left at their
/// defaults, which call `alloc`, so growth and zeroed allocations are counted too.
struct Counting;

// SAFETY: defers to `System` unchanged; the counter has no effect on the memory returned.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

// `#[global_allocator]` expands to shims that name `usize`, and an allow on the static does
// not reach them, so it sits in its own module. Nothing here is simulation state.
#[allow(clippy::disallowed_types)]
mod install {
    #[global_allocator]
    static GLOBAL: super::Counting = super::Counting;
}

const CAPACITY: u32 = 2_048;
const BIRTHS_PER_TICK: u64 = 100;

struct World {
    organisms: Organisms,
    grid: SpatialGrid,
    dead: Vec<u32>,
    births: Vec<Organism>,
    next_id: u64,
    /// Sum of every neighbour index seen, so the queries cannot be optimised away.
    seen: u64,
}

/// One tick: every fourth organism dies, a batch is born (odd ticks as newborns with new
/// highest ids, even ticks as migrants with ids below every resident), then the grid is
/// rebuilt and every organism queries its neighbourhood.
fn tick(w: &mut World, t: u64) {
    w.dead.clear();
    w.dead
        .extend((0..w.organisms.len()).filter(|i| (u64::from(*i) + t).is_multiple_of(4)));
    w.births.clear();
    for j in 0..BIRTHS_PER_TICK {
        let id = if t.is_multiple_of(2) {
            (1 << 32) - t * BIRTHS_PER_TICK + j
        } else {
            w.next_id + j
        };
        // Wrapping: a plain multiply is within a factor of 1.6 of u64::MAX at these ids.
        let spread =
            i32::try_from(id.wrapping_mul(2_654_435_761) % (128 << 16)).expect("below 2^23");
        w.births.push(Organism {
            id,
            x: Fx::from_raw(spread),
            y: Fx::from_raw((128 << 16) - 1 - spread),
            ..Organism::default()
        });
    }
    w.next_id += BIRTHS_PER_TICK;
    w.organisms.commit(&w.dead, &w.births);
    w.grid.rebuild(&w.organisms);
    for i in 0..w.organisms.len() {
        let (x, y) = (w.organisms.xs()[idx(i)], w.organisms.ys()[idx(i)]);
        w.seen += w
            .grid
            .neighbours(&w.organisms, x, y)
            .map(u64::from)
            .sum::<u64>();
    }
}

#[test]
fn steady_state_ticks_do_not_allocate() {
    let mut w = World {
        organisms: Organisms::with_capacity(CAPACITY),
        grid: SpatialGrid::micro(CAPACITY),
        dead: Vec::with_capacity(idx(CAPACITY)),
        births: Vec::with_capacity(idx(CAPACITY)),
        next_id: 1 << 32,
        seen: 0,
    };
    // Warm-up, so anything lazily set up on first use is already in place.
    tick(&mut w, 1);

    let before = ALLOCATIONS.load(Ordering::Relaxed);
    for t in 2..202 {
        tick(&mut w, t);
    }
    let during = ALLOCATIONS.load(Ordering::Relaxed) - before;
    assert_eq!(during, 0, "allocations across 200 ticks");

    // The ticks did real work: a population at its birth/death balance, and queries that ran.
    assert!(w.organisms.len() > 300, "population {}", w.organisms.len());
    assert!(w.seen > 0);

    // Negative control: the counter does see an allocation, so 0 above is a real 0.
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    drop(black_box(Vec::<u64>::with_capacity(black_box(16))));
    assert!(
        ALLOCATIONS.load(Ordering::Relaxed) > before,
        "counter saw no allocation"
    );
}
