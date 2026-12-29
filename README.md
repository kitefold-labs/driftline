<p align="center"><img src="assets/logo/driftline-banner.png" alt="Driftline: open-ended evolution on a living exoplanet" width="640"></p>

# Driftline

*by Kitefold Labs*

An open-source artificial life platform for open-ended evolution. Driftline
simulates a procedurally generated exoplanet where virtual organisms evolve by
natural selection, with no fitness functions: single cells, then multicellular
clusters, then macroscopic ecosystems that reshape their planet's atmosphere.

> On a shore, the *driftline* is the band of seaweed and debris left by the
> tide, where what the sea discards feeds new life. In evolution, it is the
> neutral-drift baseline. Driftline measures how far life rises above it.

> Status: **early Phase 1**. The Cargo workspace, lint gates, CI, the `Fx`/`Wide`
> fixed-point types, the counter-based PRNG, the `MicroPatch` chemical fields, organism
> storage, the `SpatialGrid`, genomes, the neural controller, the matter and energy ledgers,
> a four-phase tick with division and mutation, the canonical encoding with checkpoints and
> the world-state hash, a seeded `World`, the Protobuf schemas with a ConnectRPC endpoint, the genotype-tree telemetry with a sealed SQL store, species, the neutral shadow control, the `driftline-mcp` agent server, and the
> `driftline-cli` `run`, `bench`, `shadow` and `serve` commands exist; the rest of the simulation kernel
> does not yet. The design is in
> [design/Technical_Design_Document_v1.6.md](design/Technical_Design_Document_v1.6.md).

- **License:** [Apache License 2.0](LICENSE)
- **Home:** [github.com/kitefold-labs/driftline](https://github.com/kitefold-labs/driftline)

## What it will be

- **A deterministic simulation kernel** in Rust. The same seed and perturbation
  log produce bit-identical worlds on x86_64, ARM64 and WebAssembly.
- **A planet that is closed to matter and open to energy.** Carbon, nitrogen
  and phosphorus are conserved exactly; starlight and geothermal heat flow
  through.
- **Three scales in one engine:** microbes, macroscopic organisms and
  planetary geology and climate.
- **Built-in scientific controls.** Every run can be compared against a
  neutral shadow run that has the same population sizes but no selection.
- **A live world to watch.** One persistent server runs the shared world;
  web and mobile clients view it and can nudge its boundary conditions.
  Private sandboxes can run locally, including in the browser.
- **An interface for AI research agents**, which can run experiments and
  propose rule changes through a gated review process.

## Building and testing

You need [rustup](https://rustup.rs); it installs the Rust version pinned in
`rust-toolchain.toml`.

```sh
cargo build
cargo test                 # also run with --release: overflow must panic there too
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
ci/check-no-platform-cfg.sh  # fails on a platform-specific cfg in driftline-core
ci/check-lints.sh          # proves each determinism lint rejects a violation
ci/check-wasm-no-i128.sh   # needs the wasm32-unknown-unknown target and clang; fails on 128-bit arithmetic
ci/check-proto-no-float.sh # fails on a float or double in proto/ (--self-test proves it bites)
buf lint proto             # the schema lint; ci/check-proto-breaking.sh compares with main
ci/coverage.sh             # runs the tests; fails below 95% line coverage (--html for a report)
```

`driftline-core` denies float types and arithmetic, platform-dependent libm
functions, `HashMap`/`HashSet`, wall-clock time and `usize` in type positions by
lint (`crates/driftline-core/clippy.toml`). `ci/check-no-platform-cfg.sh` rejects any
`cfg` on the target (`target_arch`, `target_os` and the like) in the crate. Lossy `as`
casts are denied
workspace-wide, and overflow panics in every profile, including fixed-point
`Fx`/`Wide` arithmetic. `Fx` and `Wide` round toward zero and use no 128-bit
arithmetic, so wasm32 stays on native instructions; CI checks the wasm32 build
and compares its checksum with the native one under Node. Checkpoints use zstd, which is
C: every build needs a C compiler, and the wasm32 build needs a `clang` that can target
wasm32. `ci/check-lints.sh`
needs `jq`. CI runs all of the above on x86_64 and ARM64 for every pull request.

Beyond the determinism gates, the workspace enables `clippy::pedantic` and
requires docs on every public item, with no `unwrap` outside tests and no
`unsafe` except the wasm export's `#[unsafe(no_mangle)]` (`[workspace.lints]` in
`Cargo.toml`). Unit tests go in their own `tests.rs` file next to the code
(`mod tests;`), so the coverage floor measures library code only. CI also builds the docs with
warnings denied and runs `shellcheck` on `ci/*.sh`.

### Git hooks

[lefthook](https://lefthook.dev) runs the fast checks before each commit
(`rustfmt`, `clippy`, `shellcheck` on staged scripts) and the tests with the
coverage floor, plus the docs build, before each push. The push checks run on
your working tree, not on the commits being pushed. Install lefthook 2.x once (for example with
`brew install lefthook` or `npm install -g lefthook`), plus the tools the hooks
call, then enable the hooks in your clone:

```sh
rustup component add llvm-tools-preview
cargo install cargo-llvm-cov --locked --version 0.9.2
# shellcheck: apt install shellcheck, or brew install shellcheck
lefthook install
```

The hooks are a convenience; CI runs the same checks and is what gates a merge.

To check a rules file:

```sh
cargo run -p driftline-cli -- validate-rules path/to/rules.toml
```

A rules file needs all four sections. `[limits]` and `[division]` values are whole units.
`[chemistry]` rates are raw fixed-point fractions, where 65536 is 1.0. `[mutation]` rates
are parts per million, from 0 to 1000000:

```toml
[limits]
max_energy = 1024
max_store = 512
max_organisms_per_tile = 65536

[chemistry]
diffusion_rate = 8192       # 1/8, the maximum
decomposition_rate = 3277   # about 0.05; at most 65536
e_c = 4                     # energy per unit of organic carbon, in whole units

[division]
min_energy = 8              # least energy a parent must hold to divide; at most max_energy
min_store = 2               # least C, N and P a parent must hold, each; at most max_store

[mutation]                  # chance per division, at a radiation flux of 1
point_ppm = 2000            # flip one parameter bit of one gene
weight_ppm = 5000           # nudge one connection weight
duplication_ppm = 500       # copy one gene under a new homology id
deletion_ppm = 500          # remove one gene
connection_ppm = 1000       # add a random connection gene
condition_ppm = 200         # change one gene's expression condition
max_ppm = 500000            # cap on each rate after flux and repair genes

[speciation]
tau_speciation = 16384      # raw Fx bits (0.25): mating needs a smaller distance, a larger one founds a species
unshared_take_ppm = 500000  # chance crossover keeps one unshared gene of the fitter parent
```

## Running and benchmarking a world

`run` builds a world from a seed, runs it and prints its state hash as 64 hex digits.
The same seed, tick count and rules file give the same hash on every run and platform:

```sh
cargo run --release -p driftline-cli -- run path/to/rules.toml --seed 1 --ticks 100
```

- **World:** one tile, a 128x128 patch, with 5,000 founders (`World::new`). The rules file
  must allow at least 5,000 organisms per tile. Inorganic C, N and P in each cell, the
  founders' positions, headings and stores, and four founder genomes of 24 random
  connection genes all come from the seed through the counter-based PRNG.
- **State hash:** `World::hash` is `WorldState::state_hash` of the world's state; see
  [Canonical encoding, checkpoints and the state hash](#canonical-encoding-checkpoints-and-the-state-hash).
- **Stepping:** `World::step` runs `tick` on each tile in turn and then `serial_commit`.

`bench` times the same run five times and prints a JSON report: whole ticks per second of
the fastest run, the state hash, and the commit and compiler the binary was built from.

```sh
cargo run --release -p driftline-cli -- bench crates/driftline-cli/bench/rules.toml \
    --seed 1 --ticks 200 --baseline crates/driftline-cli/bench/baseline.json --max-slowdown 50
```

With `--baseline FILE` (a saved report) it exits with 1 if the state hash differs from the
baseline's, or if ticks per second is more than `--max-slowdown` percent (default 50) below
it. CI runs exactly the command above. `crates/driftline-cli/bench/` holds the benchmark
rules, in which the tile is full at 5,000 organisms, the baseline with a note of the runner
it was recorded on, and `profile.md`, which records the measured speed against the design
target and where the time goes. To record a new baseline after an intended change, run the
command without `--baseline` on the CI runner type and save its output.

## Schemas and the server

`proto/driftline/v1/` holds the Protobuf schemas, the stable contract
(`ObservationService`, `WorldControlService`, `ExperimentService`), managed by
[buf](https://buf.build/docs/installation). Fixed-point values travel as raw `sfixed32` or
`sfixed64` bits; `float` and `double` are rejected by `ci/check-proto-no-float.sh`. The
`driftline-proto` crate generates the Rust types and services from them during
`cargo build`, so **`buf` must be on `PATH`** to build the workspace. Nothing generated is
committed, and `driftline-core` does not depend on it.

```sh
cargo run --release -p driftline-cli -- serve path/to/rules.toml --seed 1 [--listen ADDR]
```

`serve` builds the same seeded world as `run` and serves it on one port that speaks Connect,
gRPC and gRPC-Web (default `127.0.0.1:8650`; it prints `listening on <address>` and stops
on ctrl-c). The world ticks on its own thread at 20 ticks/s. `grpc.health.v1.Health/Check`
answers `SERVING` for `""` and for each of the three services. `GetStateHash` returns the
last tick and its state hash. `RunShadowControl`, `QueryPhylogenySql` and `GetGenomeByHash`
are served from the telemetry described below, and `GetHealthMatrix` (polled) from the
metrics below; every other method answers `unimplemented` until the work that owns it lands.

**A slow client cannot delay a tick.** The tick thread owns the `World` and publishes
`{tick, hash}` through a `tokio::sync::watch` channel that never waits for a reader.
Network tasks read only that snapshot. Streams added later must read from a bounded
`tokio::sync::broadcast` channel, where a lagging reader drops messages instead of making
the sender wait.

**Telemetry in `serve`.** Each tick the tick thread feeds a fresh `TapeRecorder` from the
birth hook, calls `finish()` and hands the tick's tape rows, owned copies of the hook
records (with the genome of each new genotype) and, on a census tick, the census rows to a
telemetry thread through a bounded channel (`try_send`: the tick thread never waits and
takes no lock on the `World`). That thread owns the `DemographicTape`, the genotype tree
(seeded from the founders), the census and the event log. It publishes the tape and the tick
it covers as an immutable snapshot through a `watch` every `publish_interval` ticks (20),
and builds the sealed SQL store on demand when a query finds it older than
`store_interval_ticks` (200). All the sizes are placeholders in `telemetry::Settings`. If
the channel fills (1,024 ticks, about 50 s at 20 ticks/s), the thread stops, or a tape call
fails, **telemetry is lost**: sending stops, the world keeps ticking, and the three methods
below answer `unavailable`, because a shadow on a partial tape gives wrong comparisons. This
recorder is the telemetry source of the tape and tree; the health matrix runs benchmark
worlds of its own instead.

- **`RunShadowControl`** reads the latest tape snapshot, maps it with `tape::shadow_rows`,
  and replays it on a worker thread with a fresh `World` built from the served seed, rules
  and shape; the served world is never touched. `seed` must be the served seed and `ticks`
  0 (the latest published tick) or an earlier tick. A match answers with the tick covered,
  both state hashes and the genotype counts of both runs (the live hash and live count only
  for the latest tick). A mismatch, a tape column the shadow cannot apply, or any failure answers with
  an error status (`failed_precondition` or `internal`).
- **`QueryPhylogenySql`** runs one `SELECT` on the sealed store on a blocking worker.
  `NotReadOnly` answers `permission_denied`, `RowLimit` `resource_exhausted`, `Timeout`
  `deadline_exceeded`, `Memory` `internal`, and `Db`, a query DuckDB rejects such as one
  naming an unknown column, `invalid_argument`. The store is a snapshot, so a query can be up
  to `store_interval_ticks` ticks behind.
- **`GetGenomeByHash`** answers from `GenotypeTree::genome_by_hash` on the telemetry thread,
  the only genome store in `serve`, with the genome's canonical encoding. An unknown hash,
  or one the tree has folded away, is `not_found`; a hash of the wrong length is
  `invalid_argument`.

## The shadow control

`ShadowControl` is a neutral replay of a live run: same seed, rules and founders, and for
each demographic tape row the same count of deaths and births, but who dies and who divides
is drawn uniformly at random, so selection is the only thing removed (design doc section
4.8). Selection draws come from the tile's key with `SHADOW_SALT`, never from a genome.

```sh
cargo run --release -p driftline-cli -- shadow path/to/rules.toml --seed 1 --ticks 100 \
    [--tiles K] [--organisms M]
```

`shadow` runs the live world with a `TapeRecorder`, maps the tape with `shadow_rows`, runs
the shadow with its own `TapeRecorder` fed by the shadow's sink, and prints both final state
hashes (they differ by design), the genotype counts of both runs and whether the tapes are
identical. `--tiles` and `--organisms` default to the world `run` builds (1 tile, 5,000
founders). A mismatch or an error exits 1, a usage error 2.

- **Core** (`driftline_core::shadow`): `ShadowControl::run(seed, rules, tiles, organisms,
  rows, to_tick, sink)` takes plain `ShadowRow`s and reports each birth and each
  `DeathRecord { tick, tile, genotype }` to a `ShadowSink`. Per row, deaths come first
  (distinct victims, each releasing its genotype), then births from the survivors, drawn with
  replacement; a repeated parent gets a different mutation key. Division is the same
  function `resolve` uses. `NoParent` and `NoVictim` carry the `(tick, tile)`.
- **Telemetry** (`driftline_telemetry::tape`): `shadow_rows` is the one mapping from
  `TapeRow` to `ShadowRow` and returns `Unsupported(column)` for a non-zero column with no
  handler (everything but asexual births and deaths); `compare` reports the first mismatch
  as `(tick, tile, tier, column)`; `TapeRecorder` also folds `DeathRecord`s into the `deaths`
  counter of the same row as that tile's births.
- **A tree fed with deaths** (`GenotypeTree::on_release`) must be built with
  `keep_abundance = 1`, or a pruned genotype that is born again panics `on_birth`. The cost
  is that every genome stays in memory; see the `shortcut:` note there.

## Telemetry

`driftline-telemetry` records a run's phylogeny. It is derived data: it is fed by a birth
hook in `driftline-core`, is never hashed or checkpointed, and is rebuilt by running the
same seeded world again. `driftline-core` does not depend on it, so the wasm32 build is
unchanged.

**The hook.** `World::step_observed(ticks, &mut |tick, record| ..)` calls the observer for
every birth, in commit order, with a `BirthRecord { tile, parent, parent_b, child, born,
founded }`. `born` is `Some(NewGenotype { hash, genome, species })` exactly when the child is
the only living organism of its genotype: the genome is new, or had died out and came back.
`founded` is the species the birth founded, if any.
The record borrows the genotype table for the call, so an observer
copies what it keeps; core allocates nothing for it. `World::step`, `serial_commit` and
`commit_births` call the same code with a no-op observer. `parent_b` is `None` until sexual
births exist. Telemetry reads a birth's species from the record, never from the table, so a
thread that only receives copies of the records can fold them; the founders' species are
copied from the table once, when the tree is seeded.

```rust
let mut world = World::new(seed, &rules, 3, 60)?;
let mut telemetry = Telemetry::new(&world, TelemetryConfig::default());
telemetry.run(&mut world, 1_000);
let store = TelemetryStore::build(&telemetry, QueryLimits::default())?;
let result = store.query("SELECT tick, sum(count) FROM census GROUP BY tick ORDER BY tick")?;
```

- **Events** (`SimEvent`, integers only): `GenotypeCreated`, `GenotypeExtinct`,
  `SpeciesFounded`, `Abiogenesis`, `Perturbation`, `EpochTransition`, in one ordered log.
  A run emits `GenotypeCreated` today (the genotypes alive when telemetry starts, at that
  tick and with no parents, then every genotype that enters the tree) and `SpeciesFounded`
  (one per species in the table when telemetry starts, at that tick, then one per birth
  whose record says it founded a species, with the parent's species as `parent_species`).
  `GenotypeExtinct` is emitted by `GenotypeTree::on_release`, which nothing calls until
  death exists. The other four are stored and queryable, but the mechanics that produce
  them are not built yet; they enter the log through `GenotypeTree::record`.
- **Genotype tree.** Each node keeps its hash, genome, parents, origin, live count, peak
  abundance and last-seen tick; `genome(id)` and `genome_by_hash(hash)` read genomes. An
  extinct node with no children in the tree is folded into an `ExtinctCladeSummary` unless
  it peaked at `keep_abundance` or lived `keep_ticks`; an extinct ancestor of a living
  node is never removed.
- **Census.** Every `census_interval` ticks, one `(tick, tile, genotype, tier, count)` row
  per tile and genotype, zero counts left out. The latest `hot_ticks` ticks stay whole;
  older rows keep one sample per `macro_ticks`.
- **Defaults** are placeholders; their values and what will replace them are in
  `TelemetryConfig` (`crates/driftline-telemetry/src/lib.rs`).
- **Demographic tape** (`tape` module). A permanent, append-only record with one row per
  `(tick, tile, tier)` and eight counters (asexual and sexual births, deaths, migrations
  in and out, promotions out and in, abiogenesis); all-zero rows are not stored and
  nothing removes a row. `TapeRecorder::observe` fed by `step_observed` records Micro
  births, as sexual when `parent_b` is set and asexual otherwise (the only kind that
  exists today); the other columns are filled by later mechanics through
  `DemographicTape::record`. `population(tier, tile, initial,
  up_to_tick)` replays the rows onto a tile's founder count. It is kept in memory only
  (see the `shortcut:` note in `tape.rs`) and is not part of the state hash.
- **The store** is in-process DuckDB with the tables `genotypes`, `census`, `events` and
  `extinct_clades` (genomes stay in the tree). It is loaded, then sealed:
  `enable_external_access` is off (no file or network reads, `COPY`, `ATTACH`, or
  extension install or load), memory and threads are capped, and `lock_configuration` is
  on. `query` accepts exactly one `SELECT` (or `WITH ... SELECT`) as DuckDB's parser sees it,
  and fails with `NotReadOnly`, `RowLimit` (10 000 rows), `Timeout` (5 s, by interrupting
  the connection), `Memory` (256 MB) or `Db`.

DuckDB is bundled and compiled from C++ source: the first build takes several minutes,
and every build needs a C++ compiler (`g++` or `clang++`). CI builds it in each job that
builds the workspace, on x86_64 and ARM64.

`driftline-cli telemetry-bench <rules.toml> --seed N --ticks N [--tiles K] [--organisms M]`
runs a seeded world with the tree, census and tape attached, exports them with
`driftline_telemetry::volume` as zstd Parquet files in a temporary directory, and prints one
JSON report of integers: compressed bytes per file, bytes per tick, births, the last tick
with a birth, and the tree's pruning ratio in parts per million. Use
`crates/driftline-cli/bench/telemetry-rules.toml` (capacity 200 per tile) with
`--organisms 50`; the benchmark's own rules start full and have no births. The measured
numbers are in design doc section 4.6.

## Evolutionary-activity and MODES metrics

`driftline_telemetry::metrics` computes the statistics that show whether evolution is adaptive
and still producing novelty (design doc sections 4.8, 6.2 and 10). It is integer-only: counts
and activity are `u64`, ratios are Q16.16 raw bits, and nothing here uses a float.

- **Census** (`CensusBuilder`): folds a run's founders and its birth and death records into
  one snapshot every `census_interval` ticks. Live and Shadow use the same builder.
- **Activity** (`metrics::activity`): Bedau-style activity of genotypes and of genes by
  `homology_id`, per benchmark window (total, new and active components). It resets on
  extinction. A `GenotypeTree` fed with deaths must be built with `keep_abundance = 1` (see
  the shadow control above); `run_seed` does so for the Shadow's tree.
- **MODES** (`metrics::modes`): change, novelty, complexity and ecology per sub-window from
  the Live census, with the pooled flat rule. These definitions are a maintainer decision;
  they are in the module docs and in design doc section 6.2.
- **Pre-registered protocol** (`metrics::protocol`, maintainers only): one-sided paired
  Wilcoxon signed-rank (exact), median difference at least 10% of the Shadow median, 20 paired
  public seeds, p < 0.01, a 100,000-tick window. Do not tune these after seeing results.
- **Matrix** (`HealthMatrix`, `build_matrix`): the adaptive row per tier and component type,
  the non-plateau row per measure, and the raw numbers per seed. Meso is not built, so the
  overall adaptive verdict is `NotAvailable` at best. The metabolic-diversity,
  complexity-efficiency and stability-band rows are `NotComputed`.

```sh
cargo run --release -p driftline-cli -- bench-health path/to/rules.toml [--tiles K] [--organisms M]
```

`bench-health` runs 20 seeds of Live and Shadow for 100,000 ticks (about an hour on one core
at the 1,000 ticks/s target; seeds run on parallel threads) and prints the matrix as JSON,
with its `provenance`.

**`GetHealthMatrix` is polled.** The first call starts the same benchmark on a worker thread
of its own (never the tick thread) and answers `unavailable` with a `retry-after` header, as
does every call until it ends. Call, wait, call again, until a matrix or a typed error comes
back; after that every call returns the same cached result (`failed_precondition` if the
served rules and shape cannot build a benchmark world, `internal` otherwise). The request
chooses nothing, and the benchmark builds fresh worlds from the served rules and shape and
never touches the served one. The response carries the provenance, both overall verdicts and
the whole matrix as JSON in `matrix_json`.

**The `test-protocol` feature** (`driftline-cli`, which turns on the feature of
`driftline-telemetry`) adds hidden `--ticks N` and `--seeds N` flags to `bench-health` and
`serve`, for **tests and scripted clients only. Never use it in a release build.** A matrix
made with them has provenance `NonProtocol` and the verdict `NotScored`: its per-row numbers
are filled in, but it is not a benchmark result. Without the feature the flags do not exist
(exit 2) and the protocol always applies. The flags are not in the usage text. `--ticks` must
be below 10 or a multiple of 10, so that every sub-window has a census step.

```sh
cargo run -p driftline-cli --features test-protocol -- serve rules.toml --seed 1 --ticks 200 --seeds 3
```

## Agent access (`driftline-mcp`)

`driftline-mcp` is an [MCP](https://modelcontextprotocol.io) server over **stdio** that lets a
local agent read a running world and run experiments on it. It holds no simulation logic and
caches nothing: each Resource read and each Tool call is one call to a method of
`driftline-cli serve`, which must already be running. Remote HTTP is not built yet.

```sh
cargo build --release -p driftline-mcp
target/release/driftline-mcp [--endpoint URL]     # default http://127.0.0.1:8650
```

**Agent setup.** Register the binary as a stdio MCP server in the agent's configuration, with
`--endpoint` if `serve` listens elsewhere, for example
`{"command": "target/release/driftline-mcp", "args": ["--endpoint", "http://127.0.0.1:8650"]}`.
At start-up the server calls `GetStateHash` and exits 1 with a message if `serve` does not
answer; a bad flag or URL exits 2. Later outages are per-call errors, and calls work again as
soon as `serve` is back. stdout carries only MCP messages; messages for a person go to stderr.
There is no authentication yet, because `serve` has none: use it on loopback.

The only world is `default` (`serve` hosts one). Other ids give resource-not-found, or a tool
error naming the valid id.

| Resource | Calls | Body |
|----------|-------|------|
| `driftline://world/default/epoch` | `GetStateHash` | `world_id`, `tick`, `state_hash`, `epoch: null` and a note that epoch details are not served |
| `driftline://world/default/health` | `GetHealthMatrix` | `status: "complete"` with `matrix`, `provenance`, `adaptive_verdict`, `non_plateau_verdict` and `ticks`; or `status: "running"` with `retry_after_seconds` |
| `driftline://genome/{blake3_hash}` (template) | `GetGenomeByHash` | `blake3_hash` and `genome`, the hex of the genome's canonical encoding |

A genome hash must be 64 hex digits; it is checked before any call. Reading the health
resource the first time starts the benchmark job (it runs once per `serve` process).

| Tool | Calls | Arguments |
|------|-------|-----------|
| `query_phylogeny_sql` | `QueryPhylogenySql` | `world_id`, `sql`. The SQL goes through unchanged; the server allows only a read-only `SELECT` and enforces row, memory and time limits. |
| `run_shadow_control` | `RunShadowControl` | `world_id`, `seed` (the seed `serve` hosts), `ticks` (optional; 0 is the latest published tick). |
| `run_headless_benchmark` | `GetHealthMatrix` | None. `seed`, `ticks` and `rules_diff_toml` of design doc section 5.5 are refused with a tool error, never ignored. |

**JSON format.** Hashes are lowercase hex. 64-bit integers that this crate builds from typed
fields (`tick`, the benchmark's `ticks`) are decimal strings, as in the Protobuf JSON mapping,
so no client rounds them. There are no floats. The embedded `matrix` is the exception: it is
`matrix_json` exactly as `serve` wrote it, so its 64-bit integers are plain JSON numbers.
`provenance` and the verdicts come from the typed response fields, never from inside the
matrix.

**Polling the benchmark.** `run_headless_benchmark` (and the health resource) never wait for
the job. While it runs they return `status: "running"` with the `retry-after` value `serve`
sent, as received; call again after that many seconds. A full protocol run is about an hour of
single-core work. A result with provenance `NonProtocol` (from a `test-protocol` build of
`serve`) has the verdict `NotScored` and is never a score.

**Errors.** A failed call behind a Tool is a tool-level error (`is_error`) whose text is the
Connect code and the server's message, such as `deadline_exceeded: the query ran past its time
limit`; that covers an SQL timeout or rejection, the row limit, a shadow mismatch, lost
telemetry, `unimplemented` and an unreachable endpoint. A ledger violation takes the same
path, but no service returns one yet, so it is tested with a fake only. A failed Resource read
is an MCP error for that read alone. `unavailable` from the health call means "running" only
when it carries the `retry-after` header; without it, it is an error. The client time limit is
60 s per call (longer than the SQL store's own 5 s) and 600 s for `RunShadowControl`; a longer
call is reported as a client timeout even if the server is still working. Cancelling an MCP
request drops the RPC.

**Not served yet:** the ledger resource (the world state holds no reservoirs and no RPC
exposes them), epoch details, `driftline://world/{id}/atmosphere`, remote HTTP with
authentication, `fork_sandbox`, `queue_perturbation`, `propose_rule_pr`, `RunHeadlessSweep`
and benchmark arguments.

**End-to-end script.** `ci/mcp-e2e.sh` builds `driftline-cli` with `--features test-protocol`
into `target/mcp-e2e` (never replacing a normal build) and runs
`crates/driftline-mcp/tests/scripted_client.rs` against it: it lists Resources and Tools, reads
the epoch twice, polls the benchmark to completion, reads health, runs a shadow control, runs
a SQL query for a genotype hash and reads that genome, and sends a non-SELECT statement. In a
plain `cargo test` that test is `#[ignore]`d. The script needs `buf` on `PATH` and never
downloads it.

## Organism storage and the spatial grid

`Organisms` holds one tile's organisms as parallel arrays that are always in
ascending `EntityId` order. `commit(dead, births)` is the only way rows come and
go: it removes the rows at the `dead` indices, then merges `births` (newborns or
arriving migrants, already ascending by id) into place. It panics on unsorted
input or a duplicate id. `set_stores` rewrites one organism's energy and element stores
in place.

`SpatialGrid` indexes those organisms by cell. `rebuild` is a counting sort, linear
in the number of organisms plus cells, and `neighbours(x, y)` walks the 3x3 cells
around a point in row-major order. Because the arrays are in id order, each cell's
organisms come out in id order too. The patch edge is closed. Results are indices
into `Organisms`, valid until the next `commit`; querying a grid that was not
rebuilt after a `commit` panics.

- **Cell size:** the Micro grid uses 8-unit cells on the 128-unit patch (16x16).
  The design document does not fix this; it bounds sensing radius, so it is a
  tuning choice. `SpatialGrid::new(side, cell_shift, capacity)` takes power-of-two
  cells up to 2^15 units wide, with the whole grid at most 32768 units across.
- **Capacity:** both types reserve their memory when built and never grow, so a
  tick allocates nothing. Going past the capacity panics, as does a position that
  is negative or beyond the patch.

## Sensing and the neural controller

`sense_and_decide` is the sense phase of a tick. For each organism, in index order,
it reads the inputs, runs one propagation step of the genome's controller and
records the chosen actions in `Actions`. It only reads `Organisms`, `MicroPatch`,
`SpatialGrid` and the genotype table; the resolve phase applies the actions, and so far
only `divide` (see the next section).

- **Graph:** `Controller::compile` turns a genome's connection and bias genes into a
  graph of at most 64 nodes. Node ids 0 to 18 are inputs, 19 to 27 are outputs and
  28 to 63 are hidden. Every input and output in section 4.3 of the design doc has an
  id, so the ids are frozen, like the gene encoding. Inputs 14 to 18 (light,
  temperature, neighbour similarity, signal, bond count) are reserved and read 0;
  outputs 23 to 27 (bond, release bond, propagule, signal, mate) are reserved and
  computed but not recorded. Weights and biases are the gene's 16 bits read as Q8.8 (256 is
  1.0). A gene that names a node past 63, or targets an input, is dropped. Only
  genes with the `Always` condition are expressed until clusters exist.
- **Propagation:** one step per tick, `next = clamp(bias + sum of weight * previous)`,
  so recurrent connections work. Node values live in `ControllerState`, an array
  parallel to `Organisms` whose rows follow their organism through `commit`. A
  `ControllerState` belongs to one genotype table: it compiles only the genotypes
  appended since its last sync, and debug builds check that the table is the same.
- **Defaults:** the ingest and divide outputs start with a bias of +1, so a genome
  with no neural genes asks to feed and divide every tick. Whether it physically can
  is decided when the actions are applied.
- **Inputs:** the gradient of each inorganic field (x and y), own energy and C, N, P
  stores, contact, and the offset and squared distance to the nearest neighbour. All
  are within -1 to 1. Neighbours further than one grid cell are not seen. Offsets and
  gradients are along the patch axes, not relative to the heading: core has no
  integer sine table yet. The scaling constants are in `sense.rs`, not `rules.toml`.

## The tick, division and mutation

`tick` runs one tile through the four phases of section 4.1 of the design doc, and
`serial_commit` then applies every tile's births. Only sensing and division are in the
tick so far: there is no movement, ingestion, diffusion, death or perturbation in it yet,
and division has no energy cost.

- **Double buffering:** the sense phase reads the organisms and the patch and writes the
  `Actions`. The resolve phase reads the `Actions` and the organisms and writes
  `PendingBirth` rows. Neither changes the organisms or the patch, so a tile's `tick` can
  run on any thread. `Tile` holds one tile's state and these buffers.
- **Division:** an organism that asked to divide does so if it holds at least
  `division.min_energy` energy and `division.min_store` of each of C, N and P. The child
  takes half of the energy and of each store, by raw value and rounded toward zero, and the
  parent keeps the rest, so nothing is created or lost. The child starts at the parent's
  position and heading. A tile holds at most `limits.max_organisms_per_tile` organisms
  (and never more than its storage): when room runs out, the lowest ids divide and the
  rest are refused.
- **Mutation:** `mutate` rolls each of the six operators once per division: payload point
  mutation, weight perturbation, gene duplication, gene deletion, new connection and
  expression-condition change. An operator's chance is its `[mutation]` rate times the
  tile's `radiation_flux`, divided by one plus the parent's expressed radiation-repair
  genes, and capped at `max_ppm`. The draws are keyed by the world seed, the tick and the
  parent's id, because the child has no id yet. A copied or point-mutated gene keeps its
  `homology_id`; a duplicate and a new connection get a new one from
  `HomologyId::from_event`. A weight perturbation moves a weight by at most 32 raw units
  (1/8); that step is fixed in `mutation.rs`, not in `rules.toml`.
- **Serial commit:** `serial_commit` walks the tiles in slice order, which must be `TileId`
  order, and each tile's births in parent order. It gives each child the next `EntityId`
  from one world counter, so ids are unique in the world and do not depend on which thread
  stepped which tile. A child whose genome changed is interned as a new genotype; an
  unchanged one adds to its parent's live count (`GenotypeTable::retain`), so a genotype
  is recorded only when replication changes the genome.

## Genetic distance, mating, crossover and species

Section 4.3 of the design doc, in `genome/distance.rs` and `genotypes.rs`. The simulation
does not mate yet: `mate` and `crossover` are tested and exported, but no tick calls them
(there is no sexual birth path). Species are assigned today.

- **Distance:** `genetic_distance(a, b)` merges the two genomes by `homology_id`. A gene is
  *shared* if both hold its id. The distance is `unshared / (shared + unshared)` plus the
  mean over shared genes of `popcount(payload_a ^ payload_b) / 64`, where a gene's payload
  is its kind, condition and parameters. It is an `Fx` in `[0, 2]`, in integers (each term
  floored to Q16.16 bits), symmetric, 0 for equal genomes, and 0 for two empty ones. It
  costs one pass and allocates nothing. The design doc defines a fraction, so the distance
  is normalised by genome length rather than linear in it: appending `k` unshared genes
  to `n` identical ones gives `k / (n + k)`. The Hamming parameter term is a crude metric
  (`shortcut:` in the code); replace it when a measured species-count problem appears or
  the design doc defines a kind-aware one.
- **Mating:** `mate(a, b, tau)` succeeds only when the distance is strictly below `tau`;
  at `tau` it fails with a `MateError`.
- **Crossover:** `crossover(a, b, fitter, key, rules)` takes either parent's copy of a
  shared gene by a fair coin, and an unshared gene only from the fitter parent, each kept
  with probability `unshared_take_ppm`; the other parent's unshared genes are dropped. The
  result is sorted by id, built through `Genome::new`. The caller names the fitter parent
  (`Side`) and builds the `Key` with `CROSSOVER_SALT`, which cannot collide with mutation's
  salts. This reading of "from the fitter-provisioned parent" is an interpretation.
- **Species:** each genotype has a `SpeciesId` and each species a representative, its first
  genotype. `GenotypeTable::intern(genome, tau)` puts a new genome with no parent into the
  lowest species whose representative is within `tau` (distance `<= tau`), or founds one.
  `intern_child(genome, parent, tau)`, which `commit_births` uses, keeps the parent's species
  unless the child is strictly farther than `tau` from that species' representative.
  A genome already in the table changes nothing. Species are never removed. Representatives
  stay in the table with their genomes for the whole run, also at live count 0: `release`
  never removes an entry, a child of the species is still measured against it, and
  interning its genome again revives the same id and species. Species drift follows from
  fixing the representative.
- **Rules:** `[speciation]` has `tau_speciation`, raw `Fx` bits in `0..=131072` (the
  default in the examples is 16384, 0.25), and `unshared_take_ppm`, `0..=1000000` (500000).
  Both are placeholders. `tau` is a rule, not state: the table does not store it, and
  `serial_commit` takes the rules, so a run resumed from a checkpoint uses the `tau` of the
  rules it is stepped with.
- **Birth record:** `NewGenotype` has the child's `species`, and `BirthRecord.founded` is
  `Some(species)` exactly when the birth founded one (then `born.species` is the same). An
  observer needs no table access to learn species.

## Canonical encoding, checkpoints and the state hash

`WorldState` is the root of what is saved and hashed: the tick, the seed, the next entity
id, the genotype table and the tiles (section 4.5 of the design doc). One byte encoding
serves both uses.

- **Encoding:** `WorldState::encode` writes little-endian, fixed-width integers with `u32`
  counts and lengths, fields in declared order and no padding. `canon.rs` has the `Writer`
  and the `Reader` every part uses. The layout starts with the magic `DRFT` and a `u32`
  schema version (2), and is described in `world.rs`.
- **State hash:** `WorldState::state_hash` is BLAKE3 over those bytes. It is the same on
  x86_64, ARM64 and wasm32: the wasm32 harness folds it into its checksum.
- **Checkpoints:** `WorldState::checkpoint` is the encoding compressed with zstd, with a
  content checksum. `WorldState::restore` gives back a world with the same state hash, and
  running on from it equals never having stopped. The compressed bytes can change with
  the zstd version; the hash cannot.
- **What is state:** organisms, controller node values (recurrent connections read last
  tick's values), each tile's radiation flux and chemical fields, genomes, live counts,
  and each genotype's species and each species' representative.
  Left out, and rebuilt: the spatial grid, the action buffer, compiled controllers, genome
  hashes and the table's hash index, and the commit count of `Organisms`. Storage capacity
  is configuration, like the rules: the caller passes it to `restore`, and must pass the
  same value to continue a run exactly. The `Ledger` is not part of `WorldState` yet,
  because the tick does not use it yet.
- **Malformed input:** `decode` and `restore` return a `CanonError` and never panic. Every
  count is checked against the bytes that remain before anything is allocated, and the
  caller bounds the rest: `max_bytes` caps the decompressed size, `max_tiles` the tile
  count and `capacity` the organisms per tile. They also reject state the tick would
  panic on: unsorted or repeated organism ids, an id at or above the next entity id, an
  unknown genotype, a live count that does not match the organisms, a position off the
  patch, a negative radiation flux, and species that do not add up (a representative that
  is not an entry or not of its own species, an entry whose species has no
  representative). A representative or a species with no living organism is valid.
  Version 2 added species to the genotype table; version 1 checkpoints are rejected.

## Durability, replay and recovery

`driftline-core` holds the pure parts of design doc section 4.5 and `driftline-durability`
does the file I/O around them. Core never depends on the durability crate, and neither
depends on `driftline-telemetry`.

- **Perturbations:** `Perturbation { seq, apply_tick, kind, tile, x, y, element, amount }`
  corresponds field by field to `QueuePerturbationRequest` in
  `proto/driftline/v1/world_control.proto` (module docs of `perturbation.rs`). The one kind
  is `PERTURBATION_KIND_ADD_INORGANIC`: add `amount` (raw `Fx` bits) of an element to the
  inorganic pool of one patch cell. Any other kind number is `UnsupportedKind`. The server
  chooses `seq` and `apply_tick`. `World::step_with` applies the ones due in a tick before
  that tick's sensing and reports each one. The amount is not booked against the
  exogenous reservoir yet, because the ledger is not part of the world state.
- **Hash chain:** every Macro Tick has a per-tile hash (BLAKE3 of `Tile::encode`), a global
  hash of the counters and the genotype table (which hold the species), and a root
  `BLAKE3(prev_root || tick || global_hash || tile_hashes...)`. The first root of an epoch
  chains from its `initial_state_hash`. `state_hash` is unchanged. The Macro Tick length
  defaults to `MACRO_TICK` (10,000) and is stored in the epoch record.
- **Events digest:** each hash record also has a BLAKE3 over the canonical bytes of every
  birth and applied perturbation of that Macro Tick, in order, so a replay checks the event
  stream too.
- **Epochs:** `(epoch_id, start_tick, engine_git_sha, schema_version, rules_toml_hash,
  initial_state_hash)` and the Macro Tick length. A rules change is queued and applied only
  at a Macro Tick boundary, where it ends the epoch, writes a checkpoint and starts the
  next one. Each epoch's raw rules bytes are stored under their hash before its start
  checkpoint, because the species threshold `tau` is not in the state: `World::from_state`
  and `World::set_rules` set it from the rules, and replay and recovery need those rules.
  A new `tau` applies only to genotypes interned afterwards.
- **Replay:** `driftline_core::replay::replay` restores a checkpoint, steps with the logged
  perturbations and compares each Macro Tick with the chain: the first difference is
  reported as a tile, the global hash, the root or the events digest.
- **Files** (`Durable`): `wal.log` (perturbations, flushed before they are scheduled),
  `chain.log` (epoch and hash records), `checkpoints/<tick>.ckpt` (every `N` Macro Ticks,
  default 6, and at each epoch start; temp file, flush, rename, flush the directory, and
  only then the chain record) and `rules/<hash>.toml`. A torn tail on either log is dropped;
  damage before the tail is an error.
- **Recovery:** `recover` takes the newest checkpoint that restores, replays forward through
  every record and returns a `Durable` at the last Macro Tick the chain log has. A mismatch,
  or stored rules that are missing or altered, is an error, never a silent resume. It
  replays events to its observer again; pass `&mut ()` when the caller already saw them.
  Ticks after the last boundary are run again by the caller, which gives the same chain.
  A resume with another engine build keeps the epoch and its old `engine_git_sha`;
  `Recovery::engine_changed` reports it, and `run` and `recover` warn on stderr.

```sh
driftline-cli run rules.toml --seed 1 --ticks 100 --data-dir DIR   # new run, or resume DIR
driftline-cli replay DIR [--to-tick N]    # verify every epoch against its chain
driftline-cli recover DIR                 # recover, truncating torn tails, and report
```

`run --data-dir` prints the same state hash as `run` without it. If `DIR` holds a run, `run`
resumes it (the seed must match) and queues a rules change when the rules file differs from
the epoch's. `--macro-tick N` and, for tests, `--perturb tick,tile,amount` (add carbon to cell (0, 0))
apply only when a run starts. `--checkpoint-every N` applies to each invocation and defaults to 6; it is not stored.

**`serve` does not use any of this yet.** Until the follow-up that hosts `Durable` in
`serve` lands, a served world does not survive a restart, and `QueuePerturbation` and
`CreateCheckpoint` return `unimplemented`.

## Matter ledgers and the energy budget

`ledger.rs` audits every movement of carbon, nitrogen, phosphorus and energy (section 4.2
of the design doc).

- **Reservoirs:** `Reservoirs` is the book. It holds one amount per element for each term
  of the matter equation: atmosphere, boundary layers, crust, grid, organisms, migration
  buffers and exogenous. A new world starts with all its matter in the exogenous reservoir
  (`Reservoirs::genesis`). Only the grid and the organisms have state behind them so far;
  the other reservoirs exist in the book alone until the planet does.
- **Transfers:** `Ledger::transfer` is the only code that moves matter between reservoirs.
  It debits and credits one amount, records it as a `Flux`, and returns an error for a
  negative amount or an overdraw instead of clamping. `inject` (exogenous matter into a
  cell) and `death` (all of an organism's C, N and P to detritus in its cell, its energy
  store to heat) go through it. Diffusion and decomposition stay inside the grid.
- **Energy:** `capture` adds to `E_in` and `dissipate` adds to `E_heat`. Organic carbon
  (biomass and detritus) holds `e_c` energy per unit, so oxidizing carbon into an
  organism's energy store needs no entry, while decomposed detritus carbon must be booked
  as heat. `e_c` is a whole number, because core has no `Wide` by `Fx` multiply. The
  ledger stores the `e_c` it was created with (and encodes it), so `E_0` and every check
  use the same value; a new `e_c` means a new ledger at an epoch start. Rules validation
  bounds `max_energy x max_organisms_per_tile + e_c x` the organic carbon a tile can
  hold, so the energy held cannot overflow. `E_in` and `E_heat` are lifetime sums that the
  rules cannot bound: each panics once it passes about 2^47 units, which allows about
  1.4 x 10^8 units a tick over 1,000,000 ticks.
- **Check:** `Ledger::check` compares each element's reservoirs with the total fixed at
  world creation, the grid and organisms reservoirs with the `MicroPatch` and `Organisms`
  they describe, and both sides of the energy equation. All are exact, and large energy
  sums are reported as drift rather than overflowing. `assert_conserved`
  wraps it in a `debug_assert` for the end of a tick; the tests call `check` directly so
  the release test run checks it too.
- **State:** `Ledger` and `Reservoirs` have canonical encodings. The flux log holds the
  current tick only; `begin_tick` clears it.

## Documents

| Doc | What it covers |
|-----|----------------|
| [design/Technical_Design_Document_v1.6.md](design/Technical_Design_Document_v1.6.md) | Architecture, simulation tiers, conservation laws, genome and reproduction, telemetry, interfaces, governance, roadmap, success criteria and open decisions |

## Roadmap

1. Headless Micro kernel and determinism
2. Phylogeny, shadow controls and AI agent access
3. Planet and biogeochemistry
4. Multicellularity and macroscopic life
5. Viewport and public world
6. Scale-out and agentic research lab

Details are in section 9 of the design document.
