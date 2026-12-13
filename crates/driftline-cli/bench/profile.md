# Headless benchmark: target, measurement and profile

Recorded once, with the code as of the commit that added this file. It is not regenerated
by CI; re-record it when the tick changes.

## Target

Design doc section 10: at least **1,000 Fast Ticks/s** natively on one core for one
128x128 patch with 5,000 organisms. That is a budget of 200 ns per organism-tick.

## Result: the target is not met

| Where | Ticks/s | ns per organism-tick |
|---|---|---|
| AMD Ryzen 9 9950X3D, one thread, rustc 1.100.1, release profile | 180 to 224 | 890 to 1,110 |
| GitHub Actions `ubuntu-latest` (AMD EPYC 9V74), one CI run, recorded in `baseline.json` | 144 | 1,390 |

The kernel runs at about a fifth of the target on the faster machine and a seventh on the
CI runner. The local figures
are ten runs of the command below, each the best of five; the machine was shared and
busy (load average about 60 on 32 threads), so they are a lower bound for that CPU, and
the spread is the noise.

```sh
cargo build --release --locked -p driftline-cli
target/release/driftline-cli bench crates/driftline-cli/bench/rules.toml --seed 1 --ticks 200
```

Two things make the real gap wider than these numbers show:

- **The tick is incomplete.** It has only sensing and division. Movement, ingestion,
  diffusion, decomposition, death and the ledgers are not in it yet, and each will add
  time.
- **Nothing divides in this benchmark.** `rules.toml` caps the tile at 5,000 organisms so
  that the population is the 5,000 the target names; the kernel has no death, so with room
  the tile would only fill up. The resolve phase and the serial commit therefore find no
  room and do nothing, and no random numbers are drawn. For the same reason the state does
  not change from tick to tick here, apart from the tick counter and the controller node
  values, which are not hashed.

## Where the time goes

Method: `valgrind --tool=callgrind` on the release binary built with debug info,
collecting inside `World::step` only, for `run crates/driftline-cli/bench/rules.toml
--seed 1 --ticks 40`. The plan named `perf` or `cargo flamegraph`, but `perf_event_open`
is not permitted in the sandbox this was recorded in. Callgrind counts instructions, not
time, so cache misses and branch mispredictions are not weighted; treat the shares as
approximate.

2,658,279,611 instructions for 200,000 organism-ticks: about 13,300 per organism-tick.

| Share of instructions | Where |
|---|---|
| 99.5% | `sense_and_decide`, the sense phase |
| 79.3% | of which the nearest-neighbour search (`nearest` in `sense.rs`, inlined into `sense`) |
| 14.8% | of which `Controller::step` |
| 4.4% | of which the rest of `sense`: gradients, stores, reserved inputs |
| 0.5% | `SpatialGrid::rebuild` |
| under 0.1% | `resolve` and `serial_commit` (the tile is full, so nothing divides) |

- **Nearest-neighbour search.** 5,000 organisms on the 16x16 Micro grid is about 20 per
  cell, so the 3x3 query hands each organism about 160 candidates, and every one gets a
  squared distance and a comparison: about 65 instructions a candidate, through a chain of
  iterator adapters. This alone is over the whole 200 ns budget. Smaller grid cells would
  cut the candidates, but the cell width is also the sensing range, so that is a design
  choice, not a tuning one.
- **`Controller::step`.** About 2,000 instructions per organism: it clears and sums all 64
  nodes whatever the genome uses. The founders have 24 connection genes each.
- **Per-tile controller compile cost** (the `shortcut:` on `Tile::state`) does not show:
  with no births there are no new genotypes to compile after the first tick. It will show
  in a run with division and many tiles, which this benchmark is not.
- **PRNG** (design doc section 11, decision 2): no share here, because no draws happen
  in a tick without division. The ChaCha8 or Mix64 question cannot be settled from this
  profile.

None of this is fixed here; this file only records it.
