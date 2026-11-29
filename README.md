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

> Status: **design stage**. There is no code yet. The design is in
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
