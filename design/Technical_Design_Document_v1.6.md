# Driftline: Technical Design Document

**Project:** Driftline, an open-ended evolutionary life simulation platform (Kitefold Labs)  
**Status:** Draft v1.6 (supersedes v1.5)  
**License:** Apache License 2.0  
**Primary Stack:** Rust (Core Kernel, CLI/Server, Telemetry, MCP), Bevy (Web/Mobile/Desktop Viewport), ConnectRPC + Protobuf (single endpoint for control, query and streaming), DuckDB/Parquet (telemetry), WebAssembly / WebGPU. Zenoh and Envoy are deferred to the scale-out phase (§9, Phase 6).

---

## 0. Changes from v1.5

### Design decisions

| # | Decision | Sections affected |
| :--- | :--- | :--- |
| 1 | The canonical world runs slowly (10–30 Fast Ticks/s, nominal 20) and is watched live. 1,000 ticks/s is the headless sandbox and benchmark target only. | §3.3, §4.6, §5.3, §10 |
| 2 | Full agent-based Micro simulation runs on every habitable tile. Adaptive Micro-Abstraction and the continuum/flux model are removed. Inspection is pure observation. | §3.2, §4.7 |
| 3 | Multicellularity evolves in Micro: cells stay individual organisms and adhere into clusters. A cluster that reproduces as a unit above a size threshold promotes to one Meso organism. | §3.2, §4.2, §4.3 |
| 4 | Carbon, nitrogen and phosphorus are each conserved exactly. Energy is a separate, open, fully audited budget. | §3.4, §4.2 |
| 5 | Phylogeny is tracked per genotype, not per organism. | §4.6, §4.7, §4.8 |
| 6 | Bit-exact WASM parity is kept for browser sandboxes and independent verification. Native 64-bit is the performance target. | §4.1, §6.2, §10 |
| 7 | Tectonics act in place on plate boundaries. Tiles and their life never move. | §3.4 |
| 8 | Small-team build: one process and one ConnectRPC endpoint through Phase 5. The MCP server moves forward to Phase 2. | §2, §5, §9 |

### Corrections

*   **Number formats:** `I32F32` is replaced by a 32-bit format with 64-bit accumulators, so no 128-bit arithmetic is needed on any platform (§4.1).
*   **Overflow and rounding:** an explicit policy replaces unspecified behaviour (§4.1, §4.2).
*   **Identifiers:** entity, genotype and species identifiers are allocated in a serial commit step, so parallel tile stepping stays deterministic (§4.1).
*   **Genes:** a gene is now 16 bytes and carries a homology identifier, which makes genetic distance and crossover well defined (§4.3).
*   **Species:** a runtime species definition is added; v1.5 used "clade" without defining it (§4.3).
*   **Serialization:** a canonical encoding defined in `driftline-core` replaces `bincode` for checkpoints and state hashes (§4.5).
*   **Durability:** periodic checkpoints, a state-hash chain and a perturbation write-ahead log are added (§4.5).
*   **Shadow controls:** the demographic tape gains migration, promotion and abiogenesis counts (§4.6, §4.8).
*   **Storage claims:** the 95–99% pruning figure and "zero-overhead" tracking stay withdrawn. §4.6 now states measured volumes for the asexual regime and a pruning ratio of 0 (no deaths exist, so it says nothing about pruning on a real workload).
*   **Agent safety:** SQL lockdown, CI-generated benchmark reports, protected metric definitions and held-out seeds are added (§6.2).

### New sections

Mutation model, sensing and action set, initial conditions (§4.3); world lifecycle (§5.6); identity and tokens (§6.1); test strategy (§4.9); open decisions (§11).

---

## 1. Overview & Goals

This document specifies the architecture, three-tier planetary substrate, data models, communications, governance and engineering invariants for an open-source Artificial Life (ALife) platform designed to foster **Open-Ended Evolution (OEE)**. The platform simulates a procedurally generated **Goldilocks-zone exoplanet** that is closed to matter and open to energy: carbon, nitrogen and phosphorus cycle without loss, while starlight and geothermal heat flow through. Complex virtual organisms emerge through natural selection rather than explicit fitness functions. Geological dynamics and extraterrestrial events reshape the environment, humans interact only by modulating rate-limited boundary conditions, and AI research agents analyse ecological telemetry through an MCP interface to propose improvements to the simulation's rules.

### Core Goals
*   **Bit-Exact Determinism:** Identical seeds and perturbation logs produce bit-for-bit identical world states across Linux servers (x86_64/ARM64), desktop clients and WebAssembly browsers.
*   **Endogenous Emergence:** No hardcoded fitness functions. Survival, reproduction and complexity arise from resource scarcity, conservation laws, predation and changing planetary niches.
*   **Multi-Scale Continuity:** Support major evolutionary transitions, from single cells to evolved multicellular clusters to macroscopic ecology to planetary biogeochemistry, in one engine with one set of conservation laws.
*   **Dynamic Exoplanetary Substrate:** A non-Earth terrestrial planet driven by plate-boundary dynamics, orbital cycles, bidirectional atmospheric feedback and astrophysical perturbations.
*   **Rigorous Scientific Instrumentation:** Built-in genotype-level phylogenetic tracking, a declared unit of individuality, and native **Shadow Controls** (neutral drift baselines) at both Micro and Meso scales.
*   **Live, Watchable World:** The canonical world runs at a pace where every tick can be streamed and observed, on responsive mobile and web viewports.
*   **Scripting & AI Agents:** Auto-generated SDKs and a native MCP interface for AI agents, available early in the build.
*   **Self-Evolving Simulation Rules:** Structured telemetry and CI-gated pull requests so AI agents can run headless parameter sweeps and propose validated rule changes without gaming metrics.

### Non-Goals
*   **Commercial Game Mechanics:** No monetization, progression unlocks, quests or clicker loops.
*   **Molecular-Dynamics Realism:** No atomistic chemistry. The engine uses abstracted chemical fields and a rule-based genome.
*   **Earth Replication:** No Earth geography, atmospheric history or evolutionary path.
*   **To-Scale Geography:** A tile's simulated patch is a representative sample of that tile, not a to-scale map of it (§3.1).

---

## 2. System Architecture

The simulation kernel is strictly decoupled from rendering (Bevy) and from all networking. Through Phase 5 the server is **one process**: `driftline-cli` hosts the kernel, links telemetry as a library, and serves one ConnectRPC endpoint. The `.proto` schemas are the stable contract, so the process can later be split into separate services without changing clients.

### Cargo Workspace Structure
```text
driftline/
├── Cargo.toml
├── proto/                     # Single source of truth .proto definitions (buf-managed)
└── crates/
    ├── driftline-proto/       # Generated Rust Protobuf/ConnectRPC types (buffa / connectrpc)
    ├── driftline-core/        # Pure Rust, no Bevy or network deps. Fixed-point math, 3-tier kernel,
    │                          # SpatialGrid, ledgers, canonical encoding, shadow runner.
    ├── driftline-telemetry/   # Library: genotype tree, demographic tape, Parquet writer, DuckDB queries.
    ├── driftline-cli/         # Server and headless runner: ConnectRPC endpoint, replay verifier,
    │                          # shadow control and benchmark harness.
    ├── driftline-mcp/         # MCP server (rmcp) exposing Resources and Tools for AI agents. Phase 2.
    ├── driftline-bevy/        # Bevy viewport (Desktop + WASM/WebGPU). Phase 5.
    ├── driftline-py/          # Optional PyO3 bindings wrapping driftline-core. Phase 6.
    └── driftline-gateway/     # Separate edge service, introduced only at scale-out. Phase 6.
```

### Execution & Network Topology (Phases 1–5)
```text
[Mobile / Web (Bevy WASM)] ──(Connect / gRPC-Web)─────────┐
[Python / Go Scripts]      ──(Connect / gRPC)─────────────┼─▶ [driftline-cli server process]
[Remote AI Agents] ──(MCP over HTTP)──▶ [driftline-mcp] ──┘      ├─ auth, RBAC, rate limits
[Local AI Agents]  ──(MCP over stdio)─▶ [driftline-mcp]          ├─ driftline-core (kernel)
                                                                 ├─ driftline-telemetry ──▶ Parquet / DuckDB
                                                                 └─ checkpoints + perturbation log
```
TLS is terminated by `driftline-cli` or by any standard reverse proxy in front of it.

### Scale-Out Topology (Phase 6, optional)
When one process is no longer enough, the same schemas are served by separate processes: Zenoh carries high-frequency streams from the kernel to telemetry and gateway nodes, internal gRPC carries control and queries, and Envoy fronts `driftline-gateway` at the edge. This is the v1.5 topology, deferred until load requires it.

---

## 3. Three-Tier Multi-Scale Architecture & Planetary Substrate

The engine implements a **Three-Tier Hierarchical Substrate** coupled by a **Multi-Rate Deterministic Clock**.

### 3.1 The Three Simulation Tiers

| Tier | Biological Scope | Spatial Representation | Core Mechanics |
| :--- | :--- | :--- | :--- |
| **Micro** | Single cells and adhering multicellular clusters | 128×128 cell patch per habitable tile, six chemical fields | Diffusion, uptake, chemotaxis, division, adhesion, abiogenesis, decomposition. |
| **Meso** | Macroscopic organisms descended from promoted clusters | Continuous positions over the same patch, coarser 32×32 interaction grid | Foraging, predation, mate choice, signalling, grazing on Micro life. |
| **Macro** | Species populations and planetary systems | Icosahedral hex planet (162–642 tiles) | Plate-boundary dynamics, climate, atmosphere, cross-tile migration, astrophysical events. |

**Representative-sample rule.** Each tile is hundreds of kilometres across; its patch is not. A tile's patch is a representative sample of the tile's habitat, and its populations stand for the tile's biota. Micro and Meso are two views over the **same patch area**: Meso cell `(i, j)` overlays the 4×4 block of Micro cells beneath it, and both tiers draw on the same element pools in the same units. No scaling factors are applied between tiers, which keeps conservation exact.

### 3.2 Cross-Tier Coupling
*   **Micro -> Meso (Evolutionary Promotion):** Specified in §4.3. A Micro cluster that has reproduced as a unit and exceeds `N_macro` cells is replaced by one Meso organism carrying the same genome and the cluster's entire element and energy content.
*   **Meso -> Micro (Nutrient Loop):** When a Meso organism dies, its carbon, nitrogen and phosphorus are deposited as detritus into the Micro cells beneath it, where decomposers recycle them into inorganic nutrient.
*   **Meso <-> Micro (Grazing & Pathogens):** A Meso organism's ingest action can consume Micro organisms within its footprint. Micro organisms can in turn parasitise Meso organisms they are in contact with, drawing elements from the host's stores. Both are ordinary conservative transfers.
*   **Meso/Micro <-> Macro (Aggregation & Forcing):** Each tile aggregates its organisms by species for planetary summaries, exchanges gases with the atmosphere through a local boundary-layer pool (§3.4), and queues migrations across traversable tile edges.
*   **Compute cost:** Every habitable tile runs full agent-based Micro at all times. Tile count therefore sets the core budget (§10). There is no continuum mode, and inspecting a tile never changes what is simulated.

### 3.3 Multi-Rate Deterministic Clock

| Cadence | Frequency | Simulated Phenomena |
| :--- | :--- | :--- |
| **Fast Tick (1x)** | Every tick | Sensing, neural evaluation, movement, predation, diffusion, births/deaths, day/night insolation (table lookup). |
| **Meso Tick (100x)** | Every 100 ticks | Cross-tile migration (sorted `MigrationBuffer`), seasonal insolation, atmospheric mixing with tile boundary layers, dust decay, genotype census. |
| **Macro Tick (10,000x)** | Every 10,000 ticks | Plate-boundary uplift and subsidence, vent and volcano changes, weathering, abiogenesis checks, epoch transitions, quorum perturbations, state-hash emission. |

**Calibration.** A Micro generation targets 20–50 Fast Ticks, so one Macro Tick spans 200–500 Micro generations. Meso generations are longer because larger bodies take longer to provision; that ratio is emergent, not configured.

**Wall-clock pace of the canonical world.** At the nominal 20 ticks/s, a Micro generation takes 1–2.5 seconds, a Meso Tick 5 seconds and a Macro Tick about 8 minutes. Sandboxes and benchmarks run unthrottled.

### 3.4 Procedural Exoplanet & Biogeochemistry
Each world is initialized deterministically from `world_seed` with a non-Earth planetary profile.

*   **Host Star & Orbit:** Configurable G-type or K-type star (flux, flare frequency), axial tilt (seasons), rotation period in Fast Ticks (day/night), eccentricity, gravity and ocean-to-land ratio. World generation uses fixed-point noise and precomputed icosahedral tables; no floating point.

*   **In-Place Plate-Boundary Tectonics:** Each tile has a fixed `plate_id`. Each plate has a motion vector, re-rolled at rare plate-reorganisation events. Relative motion classifies every plate-boundary edge as convergent, divergent or transform. On each Macro Tick:
    *   Convergent boundaries raise elevation (mountain barriers) and drive volcanism.
    *   Divergent ocean boundaries open **hydrothermal vents**; divergent land boundaries subside into rifts and eventually seaways.
    *   Erosion lowers elevation everywhere and releases rock phosphorus.
    *   Sea level follows global ice volume.
    
    Tiles, their chemistry and their organisms never move. Populations are split and rejoined by land bridges, straits and mountain ranges appearing and disappearing, which changes edge traversability. Continents do not drift across latitudes; long-term climate change comes from orbital cycles and atmospheric composition.

*   **Element Cycles:** Three elements are conserved exactly (§4.2).

| Element | Reservoirs | Biological fluxes | Geological fluxes |
| :--- | :--- | :--- | :--- |
| **Carbon** | Atmosphere (`CO2`, `CH4`), dissolved inorganic C, detritus, biomass, crust | Fixation (phototrophy, chemosynthesis), respiration, methanogenesis | Volcanic outgassing from crust; burial of detritus into crust |
| **Nitrogen** | Atmosphere (`N2`), dissolved inorganic N, detritus, biomass | Fixation (costly gene), assimilation, denitrification back to `N2` | Minor burial and volcanic return |
| **Phosphorus** | Crust, dissolved inorganic P, detritus, biomass | Assimilation, decomposition | Weathering from crust (faster with uplift and warmth); burial into crust |

Phosphorus has no gas phase, so its supply is tied to tectonics: uplift and volcanism expose fresh rock, and quiet geology slowly starves ecosystems of it.

*   **Atmosphere Coupling:** A global `AtmosphereState` holds `CO2`, `CH4`, `N2`, `O2` and `AerosolDust`. Each tile holds a local **boundary-layer gas pool**. Organisms exchange gases only with their tile's pool during Fast Ticks; every Meso Tick the pools mix with the global atmosphere in `TileId` order. This keeps tiles independent between Meso Ticks and prevents any pool from being overdrawn. `CO2` and `CH4` set greenhouse warming; `O2` poisons anaerobes and enables high-yield aerobic respiration. Oxygen accounting is defined in §4.2 and listed as an open decision in §11.

*   **Extraterrestrial & Cataclysmic Forcing:**

| Event Type | Physical Mechanism in `driftline-core` | Evolutionary Pressure |
| :--- | :--- | :--- |
| **Solar Flares / CMEs** | Global or hemispheric spike in ionizing radiation flux. | Raises mutation rates; selects for repair genes, deep-water refuge or fast turnover. |
| **Asteroid Impacts** | Local sterilization (biomass to detritus), then global **impact winter** from aerosol dimming. Impactor mass is drawn from the exogenous reservoir. | Breaks dominant species; mass extinction followed by radiation into vacated niches. |
| **Orbital / Ice Age Cycles** | Slow oscillation in thermal baseline, ice volume and sea level. | Compresses habitable bands; opens and closes land bridges. |
| **Comet / Nutrient Dusting** | Infall of C, N or P from the exogenous reservoir. | Shifts local stoichiometry, relieving one limiting element. |

---

## 4. Core Technical Decisions

### 4.1 Bit-Exact Determinism
`driftline-core` enforces the following invariants across x86_64, ARM64 and wasm32.

*   **Fixed-Point Arithmetic, 32-bit hot path:** Per-cell and per-organism quantities (positions, concentrations, stores, energy, temperature) use `Fx`, a signed 32-bit value with 16 fractional bits. Sums, reservoirs and ledgers use `Wide`, a signed 64-bit value with the same 16 fractional bits, so accumulation is exact with no shifting. Multiplying two `Fx` values uses a 64-bit intermediate. No 128-bit arithmetic is required anywhere, which keeps wasm32 on native instructions.
*   **No floating point:** Float types and float arithmetic are denied by lint in `driftline-core`. Neural activation is a piecewise-linear clamp. Insolation and other curves are precomputed integer tables.
*   **Overflow is a bug, never a behaviour:** `driftline-core` builds with overflow checks enabled in every profile. Arithmetic never saturates or wraps silently, because either would destroy conserved matter. Rules files are validated so that configured maxima cannot overflow.
*   **Canonical Iteration Order:** Organisms are stored in arrays sorted by ascending `EntityId`. Migrants are merged into the sorted order on arrival. Iterating a `HashMap` is forbidden in simulation code (enforced by lint); keyed lookup is allowed.
*   **Parallel tiles, serial commit:** Tiles are independent during a Fast Tick and are stepped in parallel. Anything global is done afterwards in a serial commit step in `TileId` order: allocating `EntityId`, `GenotypeId` and `SpeciesId` values, and updating the genotype table. Identifier assignment therefore never depends on thread scheduling.
*   **Stateless Counter-Based PRNG:** Randomness is a keyed function of `(world_seed, tick, domain, id, salt)`, where the domain separates entity-level, tile-level and world-level draws. One generated block serves an organism's draws in a tick; in the rare case that rejection sampling uses it up, the next block of the same keyed stream follows. The default generator is ChaCha8; a cheaper counter-based generator may replace it if profiling in Phase 1 shows it matters. `driftline-core` implements its own range and probability sampling and does not use library distributions, whose outputs can change between versions.
*   **Platform-independent widths:** `usize` never appears in simulation state, the canonical encoding or hashed data.
*   **Double-Buffered 4-Phase Tick:**
    1.  **Perturb & Geodynamics:** Apply logged perturbations and scheduled events; run Meso and Macro cadence updates when due.
    2.  **Sense & Decide (Read-Only):** Rebuild `SpatialGrid`, read immutable state, write intended actions to an `ActionBuffer`.
    3.  **Resolve Physics & Chemistry:** Resolve movement, collisions, predation, uptake and diffusion from the `ActionBuffer`.
    4.  **Lifecycle & Telemetry:** Per tile: commit births, deaths, bonds and promotions, and compact arrays. Then the serial commit step, then telemetry emission.

### 4.2 Unit of Individuality & Conservation

#### Unit of individuality
*   **Micro:** The individual is the **cell**. Each cell is an `Organism` with a unique, never-reused `EntityId`, element stores (`c`, `n`, `p`), an `energy` store and a `GenotypeId`.
*   **Cluster:** Cells may be bonded into a cluster (§4.3). A cluster is a group, not an `Organism`; it has a `ClusterId`, moves as one body and shares resources among its cells at a genome-controlled rate.
*   **Meso:** The individual is the whole body. A promoted cluster becomes exactly one `Organism` of tier `Meso`.

The transition in individuality from cell to body is therefore something lineages undergo, not something organisms are assigned.

#### Matter ledgers
For each element `X` in {C, N, P}, at the end of every tick:

`Atmosphere(X) + BoundaryLayers(X) + Crust(X) + Grid(Inorganic X + Detritus X) + Organisms(X) + MigrationBuffers(X) + Exogenous(X) = X_total`

*   `X_total` is fixed at world creation and never changes.
*   The **exogenous reservoir** is where perturbations and infall come from: nutrient injection, comet dusting and impactor mass are all withdrawals from it. Nothing is created.
*   Every transfer is computed once as a single amount, then debited from the source and credited to the destination. Diffusion is computed per cell edge in flux form, so what leaves one cell is exactly what enters its neighbour.
*   Rounding is always toward zero on the transferred amount; the remainder stays in the source.
*   On death, 100% of an organism's C, N and P becomes detritus in its cell.

#### Energy budget
Energy is open: it enters and leaves, but every unit is accounted for.

`Organisms(Energy) + e_C × OrganicCarbon(Biomass + Detritus) = E_0 + Sum(E_in) − Sum(E_heat)`

*   Organic carbon carries a fixed chemical energy density `e_C`. Fixing carbon costs energy; oxidizing it releases energy.
*   `E_in` is starlight captured by phototrophs, chemical energy captured at vents, and energy delivered by perturbations.
*   `E_heat` is every dissipative loss: gene maintenance tax, movement, conversion inefficiency, and the free-energy store of an organism at death.
*   Both running sums are part of world state, so the equation is checked exactly.

#### Oxygen
`O2` is an audited pool whose every change is tied to a carbon transfer: oxygenic carbon fixation releases one unit per unit of carbon fixed; aerobic respiration consumes one per unit oxidized; atmospheric methane oxidation consumes two per unit of `CH4`. Chemosynthesis and anaerobic pathways do not touch it. Aerobic respiration is limited by the oxygen available in the tile's boundary layer. See §11 for the alternative of a full fourth ledger.

### 4.3 Genome, Development, Reproduction & Abiogenesis

#### Gene and genome
*   A genome is a variable-length list of 16-byte genes, kept sorted by `homology_id`.
*   Each gene has a 64-bit `homology_id` and a 64-bit payload: gene kind, an **expression condition** (always, when bonded, when on a cluster surface, when in a cluster interior) and parameters.
*   **Structural and metabolic kinds:** chemical sensor, flagellum, uptake, digestive, armor, phototroph, chemosynthetic, nitrogen fixation, aerobic respiration, radiation repair, adhesion, propagule, signal emitter.
*   **Neural kinds:** a connection `(source_node, target_node, weight)` with a 16-bit fixed-point weight, or a node bias.
*   A `homology_id` is created when a gene first arises, as a deterministic hash of the creating event. It is inherited unchanged through copying and point mutation; a duplicated gene receives a new one. No global counter is needed.
*   Every expressed gene incurs a per-tick energy maintenance tax.

#### Sensing and actions
*   **Inputs:** local gradient of each sensed chemical field, light, temperature, own energy and element stores, contact, nearest neighbour direction and distance, neighbour genetic similarity, received signal, bonded-neighbour count.
*   **Outputs:** thrust, turn, ingest/attack, divide, bond, release bond, release propagule, emit signal, mate.
*   **Controller:** a graph of at most 64 nodes evaluated one propagation step per tick, with recurrent state allowed. Output nodes for `ingest` and `divide` have a default positive bias, so a genome with no neural genes still feeds and divides whenever it physically can.
*   Sensing radius is capped at one `SpatialGrid` cell, which is what makes the 3×3 neighbour query sufficient.

#### Mutation
*   **Operators at replication:** payload point mutation, weight perturbation, gene duplication, gene deletion, new connection, expression-condition change.
*   **Rates:** set in `rules.toml` per operator, multiplied by local `radiation_flux`, reduced by expressed radiation-repair genes.
*   A new genotype is recorded only when replication actually changes the genome.

#### Multicellularity and promotion
*   **Clusters form by staying together.** When a cell expressing an adhesion gene divides, the daughter remains bonded to it. Clusters are therefore clonal apart from new mutations. Bonding between unrelated cells is a rules option, off by default.
*   **Differentiation.** Expression conditions let the same genome behave differently on the surface and in the interior of a cluster, giving division of labour without a separate developmental language.
*   **Group reproduction.** A cell expressing a propagule gene can be released to found a new cluster. A cluster founded this way is flagged as having a cluster-level life cycle.
*   **Promotion.** A cluster promotes when it has at least `N_macro` cells and was itself founded by a propagule. Its cells are removed and one Meso organism is created with the same genotype and the sum of the cells' C, N, P and energy.
*   **Development function.** Meso traits come from `develop(genome)`, a deterministic closed-form function that derives a body's cell-type composition from the genome's expression conditions: locomotion from flagellum-expressing fraction, sensory range from sensor fraction, defence from armor, photosynthetic area from phototroph, assimilation from digestive. Neural genes carry over unchanged as the Meso controller. Meso offspring are born as Meso juveniles using the same function.
*   **Honesty check.** CI compares `develop(genome)` against the measured composition of simulated clusters with that genome. A mapping that drifts from what clusters actually do fails the build.

#### Reproductive isolation and species
*   **Genetic distance** between two genomes is computed by a linear merge over `homology_id`: the fraction of genes not shared, plus the mean parameter difference over shared genes.
*   **Crossover** aligns genes by `homology_id`; shared genes are taken from either parent, unshared genes from the fitter-provisioned parent at a fixed probability.
*   **Mating** succeeds only if distance is below `tau_speciation`.
*   **Species.** Each genotype has a `SpeciesId`. A new genotype inherits its parent's species unless its distance from that species' representative genome exceeds `tau_speciation`, in which case it founds a new species. Species drive viewport colours and Macro aggregation.

#### Initial conditions and abiogenesis
*   A canonical world starts sterile. Sandboxes may instead start from a configured primordial seed population.
*   If an ocean tile with an active vent has no organisms and exceeds a geothermal threshold on a Macro Tick, a deterministic low-probability roll seeds a minimal 4-gene replicator: chemosynthetic harvest, nutrient uptake, and bias genes for `ingest` and `divide`. Its matter is drawn from the tile's pools. The event is logged as `SimEvent::Abiogenesis`.

### 4.4 Deterministic Spatial Indexing (`SpatialGrid`)
Every `MicroPatch` and `MesoArena` uses a flat, two-pass **Counting-Sort Uniform Grid** (Compressed Sparse Row layout) rebuilt in `O(N)` each Fast Tick. Because organisms are already sorted by `EntityId`, cell buckets come out sorted by `EntityId` with no sorting calls and no per-tick heap allocation. Neighbour queries iterate 3×3 cells in row-major order. Cell size is fixed per tier and bounds sensing radius.

### 4.5 Epochs, Canonical Encoding & Durability
*   **Epochs.** A world is divided into immutable epochs stamped with `(epoch_id, start_tick, engine_git_sha, schema_version, rules_toml_hash, initial_state_hash)`. Rule changes and schema migrations both take effect only on a Macro Tick boundary and both start a new epoch.
*   **Canonical encoding.** `driftline-core` defines its own byte encoding for world state: little-endian, fixed-width integers, 32-bit lengths, fields in declared order, no padding. Checkpoints are this encoding compressed with `zstd`. The world-state hash is BLAKE3 over the same bytes. One definition serves both, and it does not depend on any third-party serializer's format stability or on in-memory layout.
*   **State-hash chain.** Every Macro Tick the server computes a hash per tile and a root hash over them, chained to the previous root. A divergence is detected within one Macro Tick and localized to a tile.
*   **Periodic checkpoints.** A checkpoint is written every `N` Macro Ticks (default 6, about hourly at nominal pace), as well as at each epoch start.
*   **Perturbation write-ahead log.** A perturbation is assigned a future apply-tick, appended to a durable log and flushed before it can take effect.
*   **Crash recovery.** Load the latest checkpoint, replay the log, and verify against the hash chain.
*   **Replay guarantee.** `DeterministicReplay` is bit-exact within an epoch from any checkpoint in that epoch plus the perturbation log.
*   **Settled in the implementation.**
    *   *Perturbation mapping.* The core `Perturbation` corresponds field by field to `QueuePerturbationRequest`: `tile` to `tile_id`, `x` and `y` to the same, `element` by name, `amount` as raw `Fx` bits, and `kind` `AddInorganic` to `PERTURBATION_KIND_ADD_INORGANIC`. `seq` and `apply_tick` are server-assigned. Other kinds are `UnsupportedKind`.
    *   *Chain root.* The root covers the per-tile hashes and a global hash of the counters and the genotype table, so species (which are not in any tile) are verified too: `BLAKE3(prev_root || tick || global_hash || tile_hashes...)`. Each record also carries a digest of that Macro Tick's births and applied perturbations.
    *   *`tau` comes from the rules.* The species threshold is not in the encoded state, so each epoch's raw rules bytes are stored under their hash, and `World::from_state` and `World::set_rules` set `tau` from them. A new `tau` affects only genotypes interned after the boundary.

### 4.6 Telemetry & Phylogeny
*   **Genotype tree (in-process).** A node is a unique genome, identified in the kernel by a dense `GenotypeId` and in storage by its BLAKE3 hash. Each node records parent genotype(s), `SpeciesId`, origin tick and tile, live count and last-seen tick. Extinct genotypes with no living descendants are pruned by reference counting and folded into `ExtinctCladeSummary`; extinct genotypes that exceeded an abundance or duration threshold are kept.
*   **Genotype census.** Every Meso Tick, each tile emits `(genotype, tier, count)` rows. This is the abundance time series that evolutionary-activity statistics need.
*   **Permanent `DemographicTape`.** Per `(tick, tile, tier)`: asexual births, sexual births, deaths, migrations in, migrations out, promotions out (Micro cells consumed), promotions in (Meso organisms created) and abiogenesis count. Rows that are all zero are omitted.
*   **Hot window.** Full-resolution census and events are kept for the most recent **1,000,000 ticks** (roughly 9–28 hours of canonical wall time). Older census data is downsampled to one row set per Macro Tick.
*   **Storage expectations (measured, asexual regime).** Measured with `driftline-cli telemetry-bench`, which writes the tape, census, events and genotype tree as zstd Parquet (bundled DuckDB v2.0.1, crate `duckdb` 1.20001.0) and reports integers. Setup: 162 tiles, `crates/driftline-cli/bench/telemetry-rules.toml` (a copy of the benchmark rules with `max_organisms_per_tile` = 200), 50 founders per tile, census every 100 ticks, seeds 1 to 3 at commit `216735cd736c37c048b71720e3677cfc546194fb`. Command: `target/release/driftline-cli telemetry-bench crates/driftline-cli/bench/telemetry-rules.toml --seed S --ticks T --tiles 162 --organisms 50`, with T = 10,000 (one Macro Tick) and 30,000. Sizes are compressed bytes on the machine that ran it. `bytes/tick` is total divided by ticks with the remainder dropped, so it is coarse; the totals are exact.

    | Seed | Ticks | Births | Last birth tick | Tape | Census | Events | Tree | Total | Bytes/tick | Nodes created / retained | Pruned (ppm) |
    |---|---|---|---|---|---|---|---|---|---|---|---|
    | 1 | 10,000 | 24,300 | 3 | 3,031 | 11,621 | 10,250 | 10,282 | 35,184 | 3 | 220 / 220 | 0 |
    | 2 | 10,000 | 24,300 | 3 | 3,099 | 11,102 | 11,651 | 11,608 | 37,460 | 3 | 257 / 257 | 0 |
    | 3 | 10,000 | 24,300 | 3 | 2,993 | 11,826 | 10,738 | 10,786 | 36,343 | 3 | 233 / 233 | 0 |
    | 1 | 30,000 | 24,300 | 3 | 3,031 | 33,076 | 10,250 | 10,282 | 56,639 | 1 | 220 / 220 | 0 |
    | 2 | 30,000 | 24,300 | 3 | 3,099 | 30,842 | 11,651 | 11,608 | 57,200 | 1 | 257 / 257 | 0 |
    | 3 | 30,000 | 24,300 | 3 | 2,993 | 32,728 | 10,738 | 10,786 | 57,245 | 1 | 233 / 233 | 0 |

    Min and max over the seeds: 35,184 to 37,460 bytes (10,000 ticks) and 56,639 to 57,245 bytes (30,000 ticks). Re-running seed 1 for 10,000 ticks gave identical counts and identical file sizes (35,184 bytes). The same seed on another machine or DuckDB version may differ in size, which has not been checked.
    *   *Births.* Each run has 24,300 births (150 per tile), and the last one is at tick 3: every tile reaches its capacity of 200 by then, and births stop. The tape gets no rows after that, so later volume is mostly census rows (seed 1: 11,621 bytes at 10,000 ticks and 33,076 at 30,000, about 1 byte per tick for all 162 tiles), which is why bytes per tick falls as the run gets longer (3 at 10,000 ticks, 1 at 30,000).
    *   *Pruning ratio.* 0 ppm in every run: the kernel has no deaths, so no genotype goes extinct and nothing is pruned (created = retained). This is a property of today's workload. A 0 does not show that pruning works on a real workload, and it is not the 95 to 99% claim, which stays unproven. Re-running this command after deaths land would still print 0 ppm: `telemetry-bench` only feeds births to the tree (it never calls `on_release`) and keeps the default `keep_abundance = 100`, while a tree fed with deaths needs `keep_abundance = 1`, which keeps every node. The bench must be extended to feed deaths, with a pruning rule that still applies under them, before it can measure the ratio.
    *   *Extrapolation (arithmetic, not a forecast).* `bytes_per_tick * 30 * 86_400` gives 3 * 2,592,000 = 7,776,000 bytes/day (10,000-tick runs) and 1 * 2,592,000 = 2,592,000 bytes/day (30,000-tick runs), against the 30 GB/day uncompressed estimate this replaces. It holds only for this workload: at most 200 organisms per tile, births (24,300 in total) stopped at tick 3 of 10,000 or 30,000, and no deaths, migration or promotion. It does not estimate a world with ongoing births, full-size tiles (the benchmark uses 5,000 organisms per tile), or the 1,000,000-tick hot window, which these runs never reach, so the downsampling path is not measured.
    *   *Sexual regime: not measured.* No sexual birth path exists yet. The follow-up issue "Connect sexual reproduction to the simulation" (scope in the pull request that added species) covers it, and `telemetry-bench` is re-run for the sexual regime once it is built.
*   **What is not recorded.** Individual parent-child pedigrees. Individual organisms can be inspected live, and their ancestry is reported at genotype level.

### 4.7 Core Rust Data Structures (`driftline-core`)
```rust
pub type Fx = fixed::types::I16F16;    // 32-bit hot-path value
pub type Wide = fixed::types::I48F16;  // 64-bit sums, reservoirs, ledgers

pub struct PlanetState {
    pub tick: u64,
    pub seed: u64,
    pub atmosphere: AtmosphereState,   // CO2, CH4, N2, O2, AerosolDust (Wide)
    pub exogenous: Elements<Wide>,     // Source of all perturbation and infall matter
    pub ledger: Ledger,                // C/N/P totals, E_in and E_heat running sums
    pub plates: Vec<Plate>,            // Motion vector per plate
    pub tiles: Vec<MacroTile>,         // Canonical order by TileId
    pub genotypes: GenotypeTable,      // Dense, ref-counted; iteration by GenotypeId only
    pub next_entity_id: u64,
}

pub struct MacroTile {
    pub id: u16,
    pub neighbors: [u16; 6],           // u16::MAX marks the missing sixth edge on pentagons
    pub plate_id: u8,
    pub elevation: Fx,                 // Relative to current sea level
    pub temperature: Fx,
    pub radiation_flux: Fx,
    pub has_hydrothermal_vent: bool,
    pub crust: Elements<Wide>,         // Rock C and P reservoirs
    pub boundary_layer: GasPool,       // Local CO2, CH4, N2, O2
    pub micro: Option<MicroPatch>,     // None on uninhabitable tiles
    pub meso: Option<MesoArena>,
}

pub struct Organism {                  // Stored struct-of-arrays in practice
    pub id: u64,                       // Monotonic, never reused
    pub tier: SimTier,                 // Micro or Meso
    pub genotype: u32,                 // GenotypeId into the genotype table
    pub cluster: Option<u32>,          // ClusterId, Micro only
    pub birth_tick: u64,
    pub pos: (Fx, Fx),
    pub heading: u16,
    pub energy: Fx,
    pub stores: Elements<Fx>,          // c, n, p
}                                      // Neural node state lives in a parallel array

pub struct Genotype {
    pub hash: [u8; 32],                // BLAKE3 of the genome, for storage and APIs
    pub parent_a: u32,                 // GenotypeId; u32::MAX for abiogenesis or seed
    pub parent_b: Option<u32>,
    pub species: u32,
    pub origin_tick: u64,
    pub live_count: u32,
    pub genome: Vec<Gene>,             // Sorted by homology_id
}

pub enum SimEvent {
    Perturbation { tick: u64, kind: PerturbationKind, tile_id: u16, magnitude: Wide },
    Abiogenesis { tick: u64, tile_id: u16, genotype: [u8; 32] },
    GenotypeCreated { tick: u64, tile_id: u16, genotype: [u8; 32],
                      parent_a: [u8; 32], parent_b: Option<[u8; 32]>, species: u32 },
    GenotypeExtinct { tick: u64, genotype: [u8; 32] },
    SpeciesFounded { tick: u64, species: u32, parent_species: u32, representative: [u8; 32] },
    Promotion { tick: u64, tile_id: u16, genotype: [u8; 32], cells: u32 },
    EpochTransition { tick: u64, new_epoch_id: u64, rules_toml_hash: [u8; 32] },
}
```

### 4.8 Replayable Event Log & Shadow Controls

| Mode | Physics & Metabolism | Birth / Death Triggers | Purpose |
| :--- | :--- | :--- | :--- |
| **`Live`** | Active on all tiers. | Endogenous: organisms divide, starve and are eaten. | Primary simulation. |
| **`DeterministicReplay`** | Active. Re-executes from a checkpoint plus the perturbation log. | Recomputed identically to `Live`. | Auditing, debugging, verification. |
| **`ShadowControl`** | Bypassed. | Driven by the `DemographicTape`. | Neutral drift baseline. |

**Shadow control procedure.** For each `(tick, tile, tier)` the shadow applies the tape's exact counts to individuals chosen uniformly at random: deaths, asexual births (random parent), sexual births (random pair, ignoring `tau_speciation`), migrations (random emigrants to the recorded destinations) and promotions (random Micro genotype becomes a Meso individual, removing the recorded number of cells). The same mutation operators and rates apply. Population sizes in the shadow therefore match `Live` exactly on every tile at every tick, and the only thing removed is selection.

*Settled in the implementation.* Within a row, deaths are applied first (distinct victims, chosen by a partial Fisher-Yates), then births, with parents drawn with replacement from the survivors; a parent drawn again divides what it has left. Each shadow birth has its own mutation key, built from its tile and its ordinal in the row, so a repeated parent does not repeat a mutation. Only asexual births and deaths have a handler today: a tape with a non-zero count in any other column is refused with an error naming the column, never skipped, so a shadow cannot claim an equality it did not apply. Each later mechanic adds its handler in the issue that adds the mechanic.

**Statistics.** Evolutionary activity is computed for two component types: genotypes, and individual genes identified by `homology_id`. Both come from the census.

*Settled in the implementation.* Activity is Bedau-style: a component's activity at a census step is its activity at the step before plus its abundance, while it is present, and it resets to 0 when it goes extinct (a reappearance starts a new history); a gene's abundance is the sum of the abundances of the genotypes that carry it. There is no neutral threshold: the Live-minus-Shadow paired difference is the neutral correction. The report per benchmark window holds the total activity at the window end, the new activity over the window and the number of active components. Live and Shadow censuses come from the same builder, fed by each run's birth and death hook; the Shadow's genotype tree, which receives deaths, is built with `keep_abundance = 1`. Implemented in `driftline_telemetry::metrics`.

### 4.9 Test Strategy
*   **Ledger property tests:** random worlds and random perturbations, with all three matter ledgers and the energy budget asserted every tick.
*   **Differential determinism:** the same seed and log run natively on x86_64 and ARM64 and under a headless WASM runtime, comparing the state-hash chain.
*   **Checkpoint equivalence:** running straight through must equal checkpointing, restoring and continuing.
*   **Shadow invariants:** shadow population counts equal `Live` counts for every tape row.
*   **Decoder fuzzing:** the canonical decoder must reject malformed checkpoints without panicking.
*   **Lints as gates:** no floats, no `HashMap` iteration, no `usize` in state, overflow checks on.
*   **Development honesty check:** as described in §4.3.

---

## 5. Communications, Scripting & AI Agent Interfaces

### 5.1 Single Endpoint (Phases 1–5)
`driftline-cli` serves three Protobuf services over ConnectRPC, which speaks Connect, gRPC and gRPC-Web from one port, so browsers need no translating proxy. All networking is outside the Fast Tick loop: the kernel hands completed tick outputs to a bounded queue, and network tasks read from it.

*   **Determinism guardrails in `.proto`:** fixed-point values are sent as raw `sfixed32` / `sfixed64` bit patterns, never `float` or `double`. State hashes are computed from the canonical encoding (§4.5), never from Protobuf bytes.
*   **Viewport data is the exception:** streams for display are quantized and lossy by design, and are never used to reconstruct state.

| Service | Primary Methods | Consumer |
| :--- | :--- | :--- |
| **`ObservationService`** | `StreamTileDeltas`, `StreamMacroSummary`, `GetOrganism`, `GetGenomeByHash`, `GetStateHash` | Bevy clients, analysis scripts |
| **`WorldControlService`** | `QueuePerturbation`, `CreateCheckpoint`, `ForkSandbox`, `StepTicks` *(sandbox only)* | Curators, experiment scripts |
| **`ExperimentService`** | `RunHeadlessSweep`, `RunShadowControl`, `QueryPhylogenySql` *(read-only)*, `GetHealthMatrix` | Research pipelines, AI agents |

### 5.2 Scale-Out Comms (Phase 6)
If load requires it: Zenoh (SHM/TCP) for one-to-many streams between the kernel process and telemetry or gateway processes, internal gRPC for control and queries, and Envoy in front of `driftline-gateway` for TLS, HTTP/3 and edge rate limiting. Client-facing services and schemas do not change.

### 5.3 Viewport Streaming & Bandwidth

| Client Zoom Level | Streamed Payload | Push Rate | Bandwidth Target |
| :--- | :--- | :--- | :--- |
| **Macro (Planetary)** | Per-tile summaries: dominant species colours, temperature, elevation, atmosphere | Once per Meso Tick (about 0.2 Hz) | < 10 KB/s |
| **Meso / Micro (Tile)** | Viewport-culled entity deltas (`EntityId`, quantized `u16` coordinates, heading, species colour) plus one selected chemical field, quantized to 8 bits and delta-encoded | 10 Hz | 50–150 KB/s |
| **Inspector (Single Entity)** | Genome, neural graph, genotype lineage | Request-response | Negligible |

*   At 10–30 ticks/s a 10 Hz stream carries every second or third tick, so organisms persist across many frames and `driftline-bevy` can interpolate positions honestly at 60 FPS (desktop) or 30+ FPS (mobile).
*   When more organisms are visible than a per-client cap allows, the server sends a density and species-colour map for that view instead of individual entities.

### 5.4 Scripting API
*   **Auto-generated SDKs:** `buf generate` produces typed clients for Python, Go, TypeScript and Rust from `proto/`. Connect's JSON mapping allows `curl` and `jq` debugging.
*   **In-process Python (`driftline-py`, Phase 6):** optional `PyO3` bindings wrapping `driftline-core` for local sweeps at native speed.

### 5.5 AI Agent API (`driftline-mcp`, from Phase 2)
Built on the Rust MCP SDK (`rmcp`), `driftline-mcp` runs over `stdio` for local agents or HTTP for remote agents and calls the same three services.
*   **Resources (read-only):** `driftline://world/{id}/epoch`, `driftline://world/{id}/atmosphere`, `driftline://world/{id}/health`, `driftline://world/{id}/ledger`, `driftline://genome/{blake3_hash}`.
*   **Tools:** `query_phylogeny_sql(world_id, sql)`, `run_headless_benchmark(seed, ticks, rules_diff_toml)`, `run_shadow_control(...)`, `fork_sandbox(...)`, `queue_perturbation(...)` (sandboxes only for agents), and from Phase 6 `propose_rule_pr(branch, rules_diff_toml)`.
*   **Actionable errors:** domain failures (budget exhausted, ledger violation, SQL timeout) are returned as tool-level errors so agents can self-correct.

Bringing this forward means agents can run sweeps and analyse telemetry while the kernel's rules are still being designed.

**Status (Phase 2).** `driftline-mcp` serves stdio only. Resources: `epoch` (tick and state hash; epoch details are not served), `health` and `genome/{blake3_hash}`. `ledger` is not served because the world state holds no reservoirs, and `atmosphere` because the kernel has no atmosphere. Tools: `query_phylogeny_sql`, `run_shadow_control` and `run_headless_benchmark`, which takes no arguments yet: it polls `GetHealthMatrix`, which accepts none, and refuses `seed`, `ticks` and `rules_diff_toml`. `fork_sandbox`, `queue_perturbation`, `propose_rule_pr` and remote HTTP are not built.

### 5.6 World Lifecycle
*   **Create:** from `(world_seed, planetary profile, rules.toml)`.
*   **Canonical worlds:** persistent, throttled to the nominal tick rate, governed by §6.1.
*   **Sandboxes:** forked from any canonical checkpoint or created fresh; unthrottled; private to their creator; expire after a time-to-live.
*   **Browser sandboxes:** the same kernel compiled to WASM, running one or two tiles locally.
*   **Verification:** anyone can download a checkpoint and the perturbation log, replay them, and compare against the published hash chain.

---

## 6. Governance & Agentic Safety

### 6.1 Perturbation Governance, Identity & Access
*   **Identity:** users sign in through an external OpenID Connect provider; the server issues short-lived tokens carrying a role scope. Agents use separately issued, revocable tokens.
*   **World Energy Budget:** each canonical world has a regenerating **Perturbation Energy Pool** per Macro Tick. When it is empty, human interventions wait for the next cycle.
*   **Matter Budget:** perturbations that add matter draw from the exogenous reservoir, which is finite.
*   **Tiered Action Costs:** low-impact actions (nutrient injection, thermal nudge) have small per-user rate limits and are confined to one tile. High-impact actions (physical barrier, solar flare, asteroid impact) require a **Collective Quorum** and execute on the next Macro Tick boundary.
*   **Role-Based Access** (enforced in the server process; at the Envoy edge after scale-out):

| Role / Token Scope | `ObservationService` | `WorldControlService` | `ExperimentService` |
| :--- | :--- | :--- | :--- |
| **Public / Research Script** | Read-only | Rate-limited perturbations (canonical); own sandboxes | Read-only SQL |
| **AI Research Agent** | Read-only | **Blocked** on canonical worlds; unrestricted on own sandboxes | Headless sweeps and `ShadowControl` |
| **Maintainer / Admin** | Full | Epoch transitions and checkpoints | Full |

### 6.2 AI Agent CI Guardrails
Every agent-submitted pull request to `rules.toml` or `driftline-core` must pass a multi-objective CI gate before human maintainer sign-off.

1.  **Hard invariants (must all pass):**
    *   Bit-exact parity between native x86_64 and a headless WASM runtime.
    *   Zero drift in all three matter ledgers and the energy budget across 100,000 ticks.
    *   No throughput regression, measured natively by instruction count or on dedicated hardware rather than wall-clock time on shared runners.
2.  **Ecological Health Matrix:**
    *   *Adaptive signal:* significant excess over `ShadowControl` at both tiers, with the test, effect-size threshold and seed count fixed in advance.
        *   *Fixed in advance (maintainer decision, `metrics/protocol.rs`; only maintainers may change it):* one-sided paired Wilcoxon signed-rank test, exact, zero differences dropped; the statistic per seed is the total activity at the window end, Live minus Shadow, per tier and component type; the median paired difference must be positive and at least 10% of the Shadow median; 20 paired public seeds (`1..=20`); p < 0.01. The window is 100,000 ticks in sub-windows of 10,000, with a census every 100 ticks. The overall verdict is `Pass` only if every tier and component type passes, `Fail` if any available one fails, and `NotAvailable` while a tier (Meso today) cannot be computed. A benchmark run with other parameters (a test build) is marked non-protocol and is never scored.
    *   *Metabolic diversity:* Shannon entropy of active metabolic strategies above a floor.
    *   *Complexity efficiency:* genome length growth must correlate with net energy harvesting efficiency.
    *   *Stability band:* population variance within configured limits.
    *   *Non-plateau:* change, novelty, complexity and ecology measures (the MODES family) must not flatline over the benchmark window.
        *   *Definitions (maintainer decision, to be reviewed by a maintainer; `metrics/modes.rs`):* computed from the Live census per sub-window. Change: genotypes and genes whose presence flipped between consecutive census steps. Novelty: genotypes, genes and species first seen. Complexity: abundance-weighted mean genome length in genes. Ecology: Shannon entropy of genotype abundances in bits. Series are pooled across seeds (summed per sub-window); change and novelty are flat if the last half sums to 0, complexity and ecology if the series is constant; the row passes only if all four are non-flat.
3.  **Process safeguards:**
    *   CI generates the benchmark report itself. Agent-supplied results are never trusted.
    *   Metric definitions, CI configuration and this gate are owned by maintainers; a pull request that touches them cannot be agent-authored.
    *   Part of the benchmark uses held-out seeds that agents cannot query.
    *   Agent code runs in CI in an isolated environment with no credentials.
    *   `QueryPhylogenySql` runs on a read-only DuckDB connection with external file and network access disabled, configuration locked, and row, memory and time limits.

---

## 7. User Interface & Visualization Specifications

In `driftline-bevy`, `PlanetState` (local sandboxes) or the interpolated snapshot buffer (server worlds) is stored in a Bevy `Resource`. Organisms are never spawned as individual ECS entities; field layers are uploaded as dynamic textures and organisms are drawn as batched instanced meshes.

*   **Web & Desktop Viewport:** dark-mode scientific workspace pairing the live 2D viewport (one selectable chemical field plus species-coloured organisms, with cluster bonds drawn) with an Organism Inspector (`EntityId`, genome hash, energy, C/N/P stores, neural graph, genotype lineage) and a telemetry strip showing live phylogeny and **Live vs. Shadow** adaptive activity.
*   **Mobile Viewport:** full-bleed pan-and-zoom with a minimal HUD (tick, population, temperature, mutation rate) and a toolbar limited to boundary-condition tools: **Nutrient Injection**, **Thermal Gradient**, **Physical Barrier**, **Cataclysm Pulse**.
*   **Planetary Dashboard:** the exoplanet with plate boundaries, species distribution, atmosphere and element-reservoir charts, radial genotype tree and neutral shadow baseline.

---

## 8. Key Architectural Decisions Log

| Area | Decision | Rationale | Trade-off / Mitigation |
| :--- | :--- | :--- | :--- |
| **Engine Isolation** | `driftline-core` has no Bevy or network dependencies | Prevents iteration-order non-determinism and I/O in the hot loop. | Thin adapters in `driftline-bevy` and `driftline-cli`. |
| **World Pace** | Canonical world at 10–30 ticks/s | Every tick can be streamed and watched; modest hardware. | Evolution is slower in wall time; sandboxes run unthrottled for research. |
| **Scale Hierarchy** | Three tiers, agent-based Micro everywhere | Observation never alters state; Micro evolution and shadow controls work on every tile. | Tile count sets the core budget. |
| **Major Transition** | Evolved clusters promote to Meso | The cell-to-body transition is earned by lineages. | Requires a development function, validated in CI against real clusters. |
| **Conservation** | Exact C, N, P ledgers; audited open energy budget | Makes scarcity and atmospheric feedback causal. | Three element stores everywhere; flux-form transfers throughout. |
| **Math** | 32-bit fixed point with 64-bit sums | Bit-exact everywhere with no 128-bit arithmetic on WASM. | Narrower range; rules validated against overflow. |
| **Phylogeny** | Per genotype, pruned in-process | Orders of magnitude less data; supports activity statistics. | No individual pedigrees. |
| **Tectonics** | In-place boundary dynamics | Deterministic, conservative, sufficient for isolation and re-contact. | No latitude drift of continents. |
| **Comms** | One ConnectRPC endpoint; Zenoh and Envoy deferred | Small team; effort goes into the kernel first. | Schemas are the contract, so splitting later does not change clients. |
| **Versioning** | Immutable epochs, own canonical encoding, hourly checkpoints | Live rule evolution with verifiable replay and crash recovery. | Cross-epoch replay needs archived engine builds. |

---

## 9. Phased Implementation Roadmap

1.  **Phase 1 — Headless Micro Kernel & Determinism (`driftline-core`, `driftline-cli`):**
    *   `Fx`/`Wide` arithmetic, `MicroPatch` with six fields, `SpatialGrid`, C/N/P ledgers and energy budget, single-cell `Organism`, genes with `homology_id`, mutation operators, asexual division, genotype table.
    *   Canonical encoding, checkpoints, state hash. Native and WASM parity in CI. A hand-written 8-gene chemotaxis genome as the reference organism.
2.  **Phase 2 — Phylogeny, Shadow Controls & Agent Access (`driftline-proto`, `driftline-telemetry`, `driftline-mcp`):**
    *   `proto/` schemas and the single ConnectRPC endpoint. Genotype tree, census, `DemographicTape`, Parquet and DuckDB.
    *   `DeterministicReplay`, `ShadowControl`, sexual reproduction, species assignment, evolutionary-activity and MODES metrics.
    *   `driftline-mcp` over `stdio` with benchmark, shadow and SQL tools. Measure telemetry volume and pruning ratio.
3.  **Phase 3 — Planet & Biogeochemistry (`driftline-core`):**
    *   Icosahedral `PlanetState`, world generator, in-place tectonics, atmosphere with boundary layers, full C/N/P cycles including crust and exogenous reservoirs, abiogenesis, migration, perturbations and the write-ahead log.
4.  **Phase 4 — Multicellularity & Meso (`driftline-core`):**
    *   Adhesion, clusters, expression conditions, propagules. `develop()`, promotion, `MesoArena`, grazing and parasitism couplings, and the development honesty check.
5.  **Phase 5 — Viewport & Public World (`driftline-bevy`, `driftline-cli`):**
    *   Tile and planetary streaming, identity, roles and rate limits, perturbation governance, sandbox forking.
    *   Bevy viewport with field textures, instanced organisms, inspector and mobile controls; WASM/WebGPU builds and browser sandboxes.
6.  **Phase 6 — Scale-Out & Agentic Research Lab (`driftline-gateway`, `driftline-py`):**
    *   SDK publication, `driftline-py`, the full CI guardrail pipeline and `propose_rule_pr`.
    *   Only if load requires: process split with Zenoh, internal gRPC and Envoy.

---

## 10. Success Criteria

### Engineering & Determinism
*   **Bit-Exact Parity:** 50,000 ticks from the same seed and perturbation log produce the same state-hash chain on Linux x86_64, ARM64 and WASM.
*   **Conservation:** zero drift in the C, N and P ledgers and an exactly balanced energy budget across 1,000,000 ticks, including promotions, carcass decomposition, migration, atmospheric mixing and perturbations.
*   **Replay Fidelity:** `DeterministicReplay` from any checkpoint reproduces the state-hash chain and 100% of genotype, species, promotion and abiogenesis events for the rest of the epoch.
*   **Recovery:** after a forced kill, the server resumes from the last checkpoint and log with a matching hash chain.

### Scientific & OEE Validation
*   **Positive Adaptive Signal:** across a 100,000-tick multi-seed benchmark, `Live` runs show significantly higher evolutionary activity than paired `ShadowControl` runs at both tiers.
*   **Sustained Novelty:** MODES measures do not plateau across the benchmark window.
*   **Evolved Multicellularity:** from a single-cell start, at least some seeds produce propagule-founded clusters and subsequent promotion without rule changes mid-run.
*   **Isolation & Coupling:** a boundary change that splits a population yields separate species (`d > tau_speciation`); phototrophic blooms measurably shift atmospheric `CO2`, `O2` and temperature; phosphorus availability tracks geological activity.

### Performance, Bandwidth & Scalability
*   **Headless Throughput:** at least 1,000 Fast Ticks/s natively on one core for one 128×128 patch with 5,000 organisms, scaling near-linearly across cores for multi-tile worlds.
*   **Canonical World:** a 162-tile world holds the nominal 20 ticks/s on at most 8 cores. This follows from the headless target and must be confirmed once Meso load is known.
*   **Browser Sandbox:** one tile at 30 ticks/s or better in WASM on a mid-range laptop.
*   **Client Responsiveness & Bandwidth:** 60 FPS desktop and 30+ FPS mid-tier mobile, under 150 KB/s at tile zoom and under 10 KB/s at planetary zoom.

---

## 11. Open Decisions

| # | Question | Default taken in this draft | Alternative |
| :--- | :--- | :--- | :--- |
| 1 | How is oxygen accounted for? | Audited pool tied one-to-one to carbon transfers (§4.2). | A fourth exact ledger, which also requires tracking oxygen in water, rock and biomass. |
| 2 | Which PRNG? | **Closed: ChaCha8, one block per organism per tick.** See the measurements below. | Switch `rng::DefaultGen` to `Mix64` if profiling of the whole kernel shows the PRNG above 10% of tick time. |
| 3 | Is `develop()` expressive enough? | Closed-form composition from expression conditions, validated against clusters. | A richer developmental model, decided after Phase 4 shows what clusters evolve. |
| 4 | Tile count for the first canonical world? | 162. | 252–642 as core budget allows. |
| 5 | Is 32-bit range sufficient for every quantity? | Yes for positions, energy and stores, with rules validation. **Still open for per-cell concentrations.** See the range check below. | Widen specific fields to `Wide` if Phase 1 finds a quantity that needs it. |
| 6 | Are `buffa` and `connectrpc` mature enough for the single endpoint? | **Closed: yes.** See the checks below. | The fallback was `tonic` + `prost` + `tonic-web`, which needs a second layer for browsers; it was not needed. |
| 7 | Should unrelated cells be able to bond? | Off by default. | On, to allow aggregative multicellularity as a second route. |

### Decision 2: PRNG measurements

Both generators are hand-written in `driftline-core::rng` and share one block interface, so the choice is a one-line type alias. A block is 16 `u32` words. Rejection sampling takes a random number of words, so when an organism-tick uses up its block, `Draws` generates the next block of the same key's stream (block counter + 1). That is rare, and keeps every result a pure function of the key; the first block serves nearly every organism-tick on its own.

ChaCha8 puts each key field and the block counter in its own input word, so distinct keys give distinct inputs. The ChaCha rounds are a permutation, but the final feed-forward addition is not, so distinct outputs are not guaranteed structurally: a collision between two 512-bit blocks is cryptographically negligible. `Mix64` (a SplitMix64 finalizer chained over the key fields) is a bijection in each field alone, but every key passes through one 64-bit state. Two keys that differ in several fields share a stream with probability about 2^-64 per pair, and over the roughly 2^45 keys of a long run the birthday bound makes some shared streams likely.

`cargo bench -p driftline-core --bench rng`: best of 5 runs of 2,000,000 organism-ticks (5,000 organisms, 400 ticks), release profile, rustc 1.100.1, AMD Ryzen 9 9950X3D (one thread, about 5.7 GHz max). One organism-tick builds the key, generates the block and takes four draws (`below(8)`, two `chance`, one `next_u64`). Three consecutive runs agreed within 1%.

"Block only" was measured reading only word 0 of each block, which lets the compiler skip part of the final addition; the bench now folds all 16 words, so that column slightly understates the full block cost. The organism-tick column is unaffected.

| Generator | Block only | One organism-tick | Share of the 200 ns budget |
| :--- | :--- | :--- | :--- |
| ChaCha8 | 22.8 ns | 25.5 ns | 13% |
| Mix64 | 9.3 ns | 12.5 ns | 6% |

The budget is the §10 headless target: 1,000 Fast Ticks/s with 5,000 organisms is 200 ns per organism-tick for everything. Switching to `Mix64` would save about 13 ns, or 6% of the budget, at the cost of its 64-bit state bottleneck. The kernel does not exist yet, so the share of real tick time is not measured; the 10% switch condition above is a threshold chosen here, to be checked once Phase 1 has a profile. Switching changes every random output, so it must happen before any state is stored.

### Decision 5: range check

`Fx` holds -32768 to 32767.99998. The §4.1 quantities were checked against the Phase 1 code:

| Quantity | Largest value | What bounds it |
| :--- | :--- | :--- |
| Positions | Below 128, the patch side. | The patch size: founders are drawn on the patch and decoding rejects a position off it. `SpatialGrid` allows at most 32768 units across. |
| Energy and C, N, P stores | `limits.max_energy` and `limits.max_store`, each at most 32767. | Rules validation. Founders are drawn up to the limits and division only halves. A tile's sums are `Wide`, and validation bounds those too. |
| Concentrations (the six pools of a cell) | **Not bounded.** | Nothing. See below. |
| Temperature | Not in the Phase 1 code. | It arrives with `MacroTile` in Phase 3 and is not checked here. |

No rule limits what one cell can hold. `Ledger::death` adds an organism's stores to the detritus pools of its cell, and `Ledger::inject` and `MicroPatch::decompose` add to the inorganic pools. With `limits.max_store = 512`, the 64th organism that dies with a full store in one cell, before any of it decomposes, takes the pool past 32767. The addition panics with `Fx add overflow` before anything moves, so matter is never lost silently, but the run stops.

This cannot happen in the tick as it stands, which has no death, injection or decomposition. A seeded world starts each inorganic pool below 4 units, and diffusion at a rate of at most 1/8 never raises a cell above its highest neighbour. It has to be settled before death is added to the tick. The two options:

*   **Widen the six patch fields to `Wide`.** Detritus decomposes into inorganic, so all six fields change, not only detritus. Diffusion and decomposition then need a `Wide` by `Fx` product that uses no 128-bit arithmetic, the canonical encoding changes, and a patch grows from 384 KiB to 768 KiB.
*   **Keep `Fx` and cap a pool by rule,** with defined behaviour for an amount that does not fit, for example leaving it in a neighbouring cell.

### Decision 6: `buffa` and `connectrpc`

Checked with a throwaway server (one unary and one server-streaming method, plus `grpc.health.v1.Health`) on the toolchain in `rust-toolchain.toml` (rustc 1.100.1), with `--locked` builds. Versions: `connectrpc` 0.10.0, `connectrpc-build` 0.10.0, `connectrpc-health` 0.10.0, and `buffa` 0.9.2, the version those crates pin (a direct dependency on `buffa` 0.10 gives two copies and the generated code does not compile). `connectrpc` is pre-1.0 and reports passing the Connect conformance suite on all three protocols.

| Check | Result |
| :--- | :--- |
| One port answers Connect, gRPC and gRPC-Web | Yes. `curl` against one `Server::serve` port: Connect JSON unary, gRPC-Web over HTTP/1.1, gRPC over HTTP/2 without TLS. Browsers need no proxy. |
| Server streaming works | Yes, in all three: Connect enveloped JSON, gRPC with a `grpc-status: 0` trailer. |
| Builds on the pinned toolchain with `--locked` | Yes. |
| Code generation inside `cargo build` | Yes, with `connectrpc_build::Config::use_buf()` from `build.rs`. It needs `buf` on `PATH` (or `protoc`), nothing else, and nothing generated is committed. `buf build --path` takes paths relative to the working directory, so `build.rs` runs it inside `proto/`, where `buf.yaml` lives. The generated code also needs the `serde` crate with `derive`, and `buffa` with `json`. |

Reproduce: `cargo build -p driftline-proto --locked` (needs `buf`), then `driftline-cli serve <rules.toml> --seed 1` and call it with `curl -H 'content-type: application/json' -d '{}' http://127.0.0.1:8650/driftline.v1.ObservationService/GetStateHash`. `crates/driftline-cli/src/serve/tests.rs` calls health over Connect, gRPC and gRPC-Web.

Reasons: every check passed on the first working build, so the §5.1 claim stands as written. The costs are `buf` as a build tool in every CI job that builds the workspace, and pre-1.0 APIs, which `Cargo.lock` and the exact versions above contain.
