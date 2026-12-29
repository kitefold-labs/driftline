//! Cross-platform determinism harness, shared by the native test and the wasm32
//! build. It runs every `Fx`/`Wide` operation on pseudo-random operands, plus the PRNG, and folds
//! the results into one checksum, which must be identical on every platform.
//!
//! `fold_micro` folds a `MicroPatch` run, `grid_tile` an `Organisms` and `SpatialGrid` run,
//! `fold_controller` a sense-phase run and `division_run` a run of whole ticks with division
//! and mutation, and the canonical encoding and state hash of the world it ends with.
//!
//! Operands come from a local integer-only splitmix64; `fold_rng` then folds the
//! production generators in `driftline_core::rng`.

// Operands are named a, b, x, y, v, w as in the arithmetic they exercise.
#![allow(clippy::many_single_char_names)]

use driftline_core::index::idx;
use driftline_core::micro::{Element, Pool, SIDE};
use driftline_core::rng::{BlockFn, ChaCha8, Draws, Key, Mix64};
use driftline_core::rules::{Chemistry, Division, Limits, Mutation, Rules, Speciation};
use driftline_core::{
    Actions, Condition, ControllerState, Fx, Gene, GeneKind, Genome, GenotypeTable, HomologyId,
    MicroPatch, Organism, Organisms, SpatialGrid, Table, TickContext, Tile, Wide, WorldState,
    activation, sense_and_decide, serial_commit, tick,
};

/// Number of operand pairs folded into the checksum.
pub(crate) const ROUNDS: u32 = 20_000;

#[path = "splitmix.rs"]
mod splitmix;
use splitmix::SplitMix64;

/// FNV-1a over 64-bit words.
struct Fnv(u64);

impl Fnv {
    fn word(&mut self, w: u64) {
        for byte in w.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3);
        }
    }

    /// Folds an optional signed result; `None` and `Some(0)` hash differently.
    fn opt(&mut self, v: Option<i64>) {
        match v {
            Some(x) => {
                self.word(1);
                self.word(u64::from_le_bytes(x.to_le_bytes()));
            }
            None => self.word(0),
        }
    }
}

const SAMPLES: [Fx; 5] = [
    Fx::from_raw(-65_536),
    Fx::from_raw(-1),
    Fx::from_raw(30_001),
    Fx::from_raw(20_000),
    Fx::from_raw(65_536),
];

pub(crate) fn checksum() -> u64 {
    let table = Table::new(Fx::from_raw(-65_536), 15, &SAMPLES[..5]);
    let mut rng = SplitMix64(0x0D21_F71E_5EED_0001);
    let mut h = Fnv(0xCBF2_9CE4_8422_2325);
    for round in 0..ROUNDS {
        // Alternate full-range operands (mostly overflow) with small ones (mostly fit).
        let (a, b) = if round % 2 == 0 {
            (rng.next_i32(), rng.next_i32())
        } else {
            (rng.next_i32() >> 14, rng.next_i32() >> 14)
        };
        let (x, y) = (Fx::from_raw(a), Fx::from_raw(b));
        h.opt(x.checked_add(y).map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_sub(y).map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_mul(y).map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_div(y).map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_neg().map(|v| i64::from(v.to_raw())));
        h.opt(x.checked_abs().map(|v| i64::from(v.to_raw())));
        h.opt(Some(i64::from(x.to_int())));
        h.opt(Some(i64::from(activation(x).to_raw())));
        h.opt(Some(i64::from(table.lookup(x).to_raw())));

        let w = Wide::from_raw((i64::from(a) << 20) ^ i64::from(b));
        let v = Wide::from_raw(i64::from(b) << 18);
        h.opt(w.checked_add(v).map(Wide::to_raw));
        h.opt(w.checked_sub(v).map(Wide::to_raw));
        h.opt(w.checked_neg().map(Wide::to_raw));
        h.opt(w.checked_mul_int(i64::from(b)).map(Wide::to_raw));
        // A multiplier past 2^32 reaches the high-half branches of checked_mul_int.
        h.opt(v.checked_mul_int(i64::from(a) << 16).map(Wide::to_raw));
        h.opt(w.checked_mul_int(i64::from(a) << 32).map(Wide::to_raw));
        h.opt(Some(w.to_int()));
        h.opt(w.checked_narrow().map(|v| i64::from(v.to_raw())));
        h.opt(Some(x.widen().to_raw()));
        // Whole-number conversions, so the wasm32 scan covers them too.
        h.opt(Fx::checked_from_int(b >> 14).map(|v| i64::from(v.to_raw())));
        h.opt(Wide::checked_from_int(i64::from(a) << 18).map(Wide::to_raw));
    }
    fold_rng(&mut h);
    fold_micro(&mut h);
    fold_controller(&mut h);
    h.word(division_run(|tiles, ctx| {
        for tile in tiles {
            tick(tile, ctx);
        }
    }));
    for tile in 0..GRID_TILES {
        h.word(grid_tile(tile));
    }
    h.0
}

/// Number of keys folded per generator.
const RNG_KEYS: u64 = 2_000;

/// Folds both block functions and the sampling routines over keys from all three domains,
/// with ids and ticks above 32 bits so the high key words are exercised.
fn fold_rng(h: &mut Fnv) {
    for i in 0..RNG_KEYS {
        let seed = 0x0123_4567_89AB_CDEF ^ (i << 40);
        let tick = i.wrapping_mul(0x1_0000_0001);
        let keys = [
            Key::entity(seed, tick, i << 33 | i, u32::try_from(i).expect("small")),
            Key::tile(seed, tick, u16::try_from(i % 65_536).expect("masked"), 3),
            Key::world(seed, tick, 5),
        ];
        for key in keys {
            for word in ChaCha8::block(&key).into_iter().chain(Mix64::block(&key)) {
                h.word(u64::from(word));
            }
            let mut d = Draws::new::<ChaCha8>(&key);
            h.word(u64::from(d.below(1)));
            h.word(u64::from(d.below(7)));
            h.word(u64::from(d.below(3 << 30)));
            h.word(u64::from(d.chance(1, 3)));
            h.word(d.next_u64());
            // Run past the first block so continuation blocks are covered too.
            for _ in 0..12 {
                h.word(u64::from(d.below(3 << 30)));
            }
            h.word(d.used());
            let mut m = Draws::new::<Mix64>(&key);
            for _ in 0..20 {
                h.word(u64::from(m.next_u32()));
            }
        }
    }
}

/// Folds a `MicroPatch` diffuse/decompose run: the canonical bytes after each of a few ticks.
fn fold_micro(h: &mut Fnv) {
    let mut rng = SplitMix64(0x0D21_F71E_5EED_0002);
    let mut patch = MicroPatch::new();
    for pool in [Pool::Inorganic, Pool::Detritus] {
        for element in Element::ALL {
            for y in 0..SIDE {
                for x in 0..SIDE {
                    // Below 2^22 raw (64 whole units), so pool sums stay inside Fx.
                    let v = Fx::from_raw(rng.next_i32() & 0x003F_FFFF);
                    patch.set(pool, element, x, y, v).expect("in bounds");
                }
            }
        }
    }
    let mut bytes = Vec::new();
    for _ in 0..4 {
        patch.diffuse(Fx::from_raw(8_000));
        patch.decompose(Fx::from_raw(3_277));
        bytes.clear();
        patch.encode(&mut bytes);
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            h.word(u64::from_le_bytes(word));
        }
    }
}

/// Tiles folded into the checksum; each is an independent `grid_tile` run.
pub(crate) const GRID_TILES: u64 = 8;
/// Six ticks of 150 births stay under this.
const GRID_CAPACITY: u32 = 1_024;

/// One tile's organism lifecycle: each tick a random quarter dies, a batch with random ids
/// and positions merges in, the grid is rebuilt and every organism queries its 3x3 cells.
/// Returns a hash of every query result, as ids in the order the grid gave them.
pub(crate) fn grid_tile(tile: u64) -> u64 {
    let mut rng = SplitMix64(0x0D21_F71E_5EED_0003 ^ (tile << 32));
    let mut h = Fnv(0xCBF2_9CE4_8422_2325);
    let mut organisms = Organisms::with_capacity(GRID_CAPACITY);
    let mut grid = SpatialGrid::micro(GRID_CAPACITY);
    for tick in 0..6 {
        let dead: Vec<u32> = (0..organisms.len())
            .filter(|_| rng.next().is_multiple_of(4))
            .collect();
        // Random 64-bit ids, so births land anywhere among the survivors.
        let mut births: Vec<Organism> = (0..150)
            .map(|_| Organism {
                id: rng.next(),
                birth_tick: tick,
                // 23 bits: a position in 0..128 units.
                x: Fx::from_raw(rng.next_i32() & 0x007F_FFFF),
                y: Fx::from_raw(rng.next_i32() & 0x007F_FFFF),
                ..Organism::default()
            })
            .collect();
        births.sort_unstable_by_key(|o| o.id);
        organisms.commit(&dead, &births);
        grid.rebuild(&organisms);
        for i in 0..organisms.len() {
            let o = organisms.get(i);
            h.word(o.id);
            h.word(o.birth_tick);
            for neighbour in grid.neighbours(&organisms, o.x, o.y) {
                h.word(organisms.ids()[idx(neighbour)]);
            }
        }
    }
    h.0
}

/// Organisms in the `fold_controller` run.
const SENSE_COUNT: u32 = 400;

/// Folds a sense-phase run: every node and action of every organism, over a few ticks in
/// which the organisms drift by their own thrust. Genomes are random bytes, so some genes
/// are dropped at compile, and the organisms are crowded enough to sense each other.
fn fold_controller(h: &mut Fnv) {
    let mut rng = SplitMix64(0x0D21_F71E_5EED_0004);
    let mut patch = MicroPatch::new();
    for element in Element::ALL {
        for y in 0..SIDE {
            for x in 0..SIDE {
                let v = Fx::from_raw(rng.next_i32() & 0x0003_FFFF);
                patch
                    .set(Pool::Inorganic, element, x, y, v)
                    .expect("in bounds");
            }
        }
    }
    let mut genotypes = GenotypeTable::new();
    for _ in 0..4 {
        let genes = (0..48)
            .map(|id| {
                let [a, b, c, d, e, ..] = rng.next().to_le_bytes();
                let value = i16::from_le_bytes([c, d]);
                if e < 64 {
                    Gene::node_bias(HomologyId(id), Condition::Always, a % 72, value)
                } else {
                    Gene::connection(HomologyId(id), Condition::Always, a % 72, b % 72, value)
                }
            })
            .collect();
        genotypes.intern(
            Genome::new(genes).expect("distinct ids"),
            Fx::from_raw(16_384),
        );
    }
    let mut rows: Vec<Organism> = (0..SENSE_COUNT)
        .map(|i| Organism {
            id: u64::from(i),
            genotype: i % 4,
            // 22 bits: a position in 0..64 units, a quarter of the patch.
            x: Fx::from_raw(rng.next_i32() & 0x003F_FFFF),
            y: Fx::from_raw(rng.next_i32() & 0x003F_FFFF),
            energy: Fx::from_raw(rng.next_i32() & 0x03FF_FFFF),
            c: Fx::from_raw(rng.next_i32() & 0x01FF_FFFF),
            n: Fx::from_raw(rng.next_i32() & 0x01FF_FFFF),
            p: Fx::from_raw(rng.next_i32() & 0x01FF_FFFF),
            ..Organism::default()
        })
        .collect();
    let all: Vec<u32> = (0..SENSE_COUNT).collect();
    let mut organisms = Organisms::with_capacity(SENSE_COUNT);
    organisms.commit(&[], &rows);
    let mut grid = SpatialGrid::micro(SENSE_COUNT);
    let mut state = ControllerState::with_capacity(SENSE_COUNT);
    let mut actions = Actions::with_capacity(SENSE_COUNT);
    for _ in 0..4 {
        grid.rebuild(&organisms);
        sense_and_decide(
            &organisms,
            &patch,
            &grid,
            &genotypes,
            &mut state,
            &mut actions,
        );
        for (i, row) in (0..SENSE_COUNT).zip(&mut rows) {
            for node in state.nodes(i) {
                h.opt(Some(i64::from(node.to_raw())));
            }
            h.word(u64::from(actions.ingest()[idx(i)]));
            h.word(u64::from(actions.divide()[idx(i)]));
            // Up to one unit along x per tick; positions start below 64, so they stay on
            // the patch.
            row.x += actions.thrust()[idx(i)].abs();
            row.y += actions.turn()[idx(i)].abs();
        }
        organisms.commit(&all, &rows);
    }
}

/// Tiles in the `division_run`.
const DIVISION_TILES: u32 = 8;
/// Room per tile. The rules maximum is lower, so that bound is the one that refuses.
const DIVISION_CAPACITY: u32 = 192;
/// Ticks of the `division_run`.
const DIVISION_TICKS: u64 = 8;
/// World seed of the `division_run`.
const DIVISION_SEED: u64 = 0x0D21_F71E_5EED_0006;

/// Rules of the `division_run`, with mutation rates high enough that most divisions change
/// the genome. Built as a value: rules parsing is kept out of the wasm32 build (see
/// `ci/check-wasm-no-i128.sh`).
fn division_rules() -> Rules {
    Rules {
        limits: Limits {
            max_energy: 1_024,
            max_store: 512,
            max_organisms_per_tile: 160,
        },
        chemistry: Chemistry {
            diffusion_rate: 8_000,
            decomposition_rate: 3_277,
            e_c: 4,
        },
        division: Division {
            min_energy: 8,
            min_store: 2,
        },
        mutation: Mutation {
            point_ppm: 150_000,
            weight_ppm: 200_000,
            duplication_ppm: 100_000,
            deletion_ppm: 50_000,
            connection_ppm: 150_000,
            condition_ppm: 50_000,
            max_ppm: 600_000,
        },
        speciation: Speciation {
            tau_speciation: 16_384,
            unshared_take_ppm: 500_000,
        },
    }
}

/// A division and mutation run: a few founders per tile divide for several ticks, their
/// genomes mutating at a different radiation flux on each tile, until the tiles are full.
///
/// `step_tiles` must run `tick` on every tile, in any order and on any threads; the serial
/// commit follows here. Returns a hash of every organism, the genotype table, the next
/// entity id and the world-state hash, so it covers the split, the mutation operators,
/// identifier assignment and the canonical encoding.
pub(crate) fn division_run(step_tiles: impl Fn(&mut [Tile], &TickContext<'_>)) -> u64 {
    let mut rng = SplitMix64(0x0D21_F71E_5EED_0005);
    let rules = division_rules();
    // Founder genomes: none, random neural genes, and neural genes with two repair genes.
    let mut neural = |repair: u64| {
        let genes = (0..24)
            .map(|id| {
                let [a, b, c, d, ..] = rng.next().to_le_bytes();
                let value = i16::from_le_bytes([c, d]);
                if id < repair {
                    let kind = GeneKind::RadiationRepair;
                    Gene::new(HomologyId(id), kind, Condition::Always, 0).expect("no parameters")
                } else {
                    Gene::connection(HomologyId(id), Condition::Always, a % 64, b % 64, value)
                }
            })
            .collect();
        Genome::new(genes).expect("distinct ids")
    };
    let founders = [Genome::new(vec![]).expect("no genes"), neural(0), neural(2)];
    let mut genotypes = GenotypeTable::new();
    let mut next_entity_id = 0;
    let mut tiles: Vec<Tile> = (0..DIVISION_TILES)
        .map(|t| {
            let mut tile = Tile::with_capacity(DIVISION_CAPACITY);
            // 0.5, 1, 1.5, ...: every tile mutates at its own rate.
            tile.radiation_flux = Fx::from_raw(32_768 * i32::try_from(t + 1).expect("small"));
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let v = Fx::from_raw(rng.next_i32() & 0x0003_FFFF);
                    tile.patch
                        .set(Pool::Inorganic, Element::Carbon, x, y, v)
                        .expect("in bounds");
                }
            }
            let rows: Vec<Organism> = (0..6)
                .map(|i| {
                    let id = next_entity_id;
                    next_entity_id += 1;
                    Organism {
                        id,
                        genotype: genotypes
                            .intern(founders[i % 3].clone(), rules.speciation.tau())
                            .0,
                        // 22 bits: a position in 0..64 units.
                        x: Fx::from_raw(rng.next_i32() & 0x003F_FFFF),
                        y: Fx::from_raw(rng.next_i32() & 0x003F_FFFF),
                        heading: 0,
                        birth_tick: 0,
                        energy: Fx::from_raw(rng.next_i32() & 0x03FF_FFFF),
                        c: Fx::from_raw(rng.next_i32() & 0x01FF_FFFF),
                        n: Fx::from_raw(rng.next_i32() & 0x01FF_FFFF),
                        p: Fx::from_raw(rng.next_i32() & 0x01FF_FFFF),
                    }
                })
                .collect();
            tile.organisms.commit(&[], &rows);
            tile
        })
        .collect();

    for tick in 1..=DIVISION_TICKS {
        let ctx = TickContext {
            genotypes: &genotypes,
            rules: &rules,
            world_seed: DIVISION_SEED,
            tick,
        };
        step_tiles(&mut tiles, &ctx);
        serial_commit(&mut tiles, &mut genotypes, &rules, &mut next_entity_id);
    }

    let mut h = Fnv(0xCBF2_9CE4_8422_2325);
    for tile in &tiles {
        for i in 0..tile.organisms.len() {
            let o = tile.organisms.get(i);
            h.word(o.id);
            h.word(u64::from(o.genotype));
            h.word(o.birth_tick);
            for store in [o.energy, o.c, o.n, o.p] {
                h.opt(Some(i64::from(store.to_raw())));
            }
        }
    }
    for (_, genotype) in genotypes.iter() {
        for chunk in genotype.hash.as_chunks::<8>().0 {
            h.word(u64::from_le_bytes(*chunk));
        }
        h.word(u64::from(genotype.live_count));
    }
    h.word(next_entity_id);
    fold_world(
        &mut h,
        &WorldState {
            tick: DIVISION_TICKS,
            seed: DIVISION_SEED,
            next_entity_id,
            genotypes,
            tiles,
        },
    );
    h.0
}

/// Folds a world through the canonical encoding: its state hash, and the hash of what a
/// checkpoint of it restores to, so the wasm32 build runs the encoder, zstd, the decoder
/// and the hash. Only hashes of the state are folded: compressed bytes may change with zstd.
fn fold_world(h: &mut Fnv, world: &WorldState) {
    let mut bytes = Vec::new();
    world.encode(&mut bytes);
    let size = u64::try_from(bytes.len()).expect("a length fits u64");
    let restored =
        WorldState::restore(&world.checkpoint(), size, DIVISION_TILES, DIVISION_CAPACITY)
            .expect("a world restores from its own checkpoint");
    for hash in [world.state_hash(), restored.state_hash()] {
        for chunk in hash.as_chunks::<8>().0 {
            h.word(u64::from_le_bytes(*chunk));
        }
    }
}
