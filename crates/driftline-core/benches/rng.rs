//! Compares the block generators on a representative organism-tick: build the key, generate
//! one block, take four draws. Run with `cargo bench -p driftline-core --bench rng`.
//!
//! Wall-clock timing is not simulation state, so the lint that bans `Instant` in core is
//! allowed here only. Results are machine-dependent; record the hardware with them.
#![allow(clippy::disallowed_types)]

use std::hint::black_box;
use std::time::Instant;

use driftline_core::rng::{BlockFn, ChaCha8, Draws, Key, Mix64};

const ORGANISMS: u64 = 5_000;
const TICKS: u64 = 400;
const REPEATS: u32 = 5;

/// One organism's draws for a tick: a heading, a mutation roll, a division roll and a wide word.
fn organism_tick<G: BlockFn>(seed: u64, tick: u64, id: u64) -> u64 {
    let mut d = Draws::new::<G>(&Key::entity(seed, tick, id, 0));
    let heading = d.below(8);
    let mutates = d.chance(1, 1000);
    let divides = d.chance(1, 50);
    u64::from(heading) ^ u64::from(mutates) ^ u64::from(divides) ^ d.next_u64()
}

/// Folds every word, so the compiler cannot skip computing any of them.
fn block_only<G: BlockFn>(seed: u64, tick: u64, id: u64) -> u64 {
    G::block(&Key::entity(seed, tick, id, 0))
        .iter()
        .fold(0, |acc, &w| acc ^ u64::from(w))
}

/// Best of `REPEATS` runs, in tenths of a nanosecond per organism-tick.
fn measure(name: &str, what: &str, f: impl Fn(u64, u64, u64) -> u64) {
    let mut best = u64::MAX;
    let mut sink = 0_u64;
    for _ in 0..REPEATS {
        let start = Instant::now();
        for tick in 0..TICKS {
            for id in 0..ORGANISMS {
                sink ^= f(
                    black_box(0x0D21_F71E_5EED_0001),
                    black_box(tick),
                    black_box(id),
                );
            }
        }
        let nanos = u64::try_from(start.elapsed().as_nanos()).expect("run is far under 2^64 ns");
        best = best.min(nanos);
    }
    black_box(sink);
    let tenths = best * 10 / (ORGANISMS * TICKS);
    println!(
        "{name:8} {what:12} {}.{} ns per organism-tick",
        tenths / 10,
        tenths % 10
    );
}

fn main() {
    measure("ChaCha8", "block only", block_only::<ChaCha8>);
    measure("Mix64", "block only", block_only::<Mix64>);
    measure("ChaCha8", "4 draws", organism_tick::<ChaCha8>);
    measure("Mix64", "4 draws", organism_tick::<Mix64>);
}
