//! The canonical encoding, checkpoints and the world-state hash (design doc sections 4.5
//! and 4.9): the byte layout, round trips, checkpoint equivalence and rejection of
//! malformed input.

use driftline_core::canon::Writer;
use driftline_core::controller::node;
use driftline_core::genome::GenomeError;
use driftline_core::index::idx;
use driftline_core::micro::{self, Element, Pool};
use driftline_core::rules::{Chemistry, Division, Limits, Mutation, Rules, Speciation};
use driftline_core::{
    CanonError, Condition, Fx, Gene, Genome, GenotypeId, GenotypeTable, HomologyId, Organism,
    TickContext, Tile, WorldState, serial_commit, tick,
};

const TILES: u32 = 3;
const CAPACITY: u32 = 48;
/// Above the size of every encoding in this file.
const MAX_BYTES: u64 = 1 << 22;
/// Bytes of one encoded patch behind its length: two `u32` prefixes and six fields.
const PATCH_BYTES: u32 = 8 + 6 * 128 * 128 * 4;

/// Mutation rates high enough that most divisions make a new genotype, and a tile
/// maximum below the capacity so that some divisions are refused.
fn rules() -> Rules {
    Rules {
        limits: Limits {
            max_energy: 1_024,
            max_store: 512,
            max_organisms_per_tile: 40,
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

/// A genome that divides every other tick: a hidden node flips between 0 and 0.5 through
/// a connection to itself and drives the divide output. Its behaviour depends on the
/// node values carried from the tick before, so a restore that lost them would diverge.
fn oscillator() -> Genome {
    let hidden = node::FIRST_HIDDEN;
    let always = Condition::Always;
    Genome::new(vec![
        Gene::node_bias(HomologyId(1), always, node::DIVIDE, -256),
        Gene::connection(HomologyId(2), always, hidden, node::DIVIDE, 512),
        Gene::node_bias(HomologyId(3), always, hidden, 128),
        Gene::connection(HomologyId(4), always, hidden, hidden, -256),
    ])
    .expect("distinct ids")
}

/// A new world: in each tile two oscillators and two organisms with no genes, which
/// divide every tick, on a nutrient gradient to sense.
fn new_world() -> WorldState {
    let tau = rules().speciation.tau();
    let mut genotypes = GenotypeTable::new();
    let mut next_entity_id = 0;
    let tiles = (0..TILES)
        .map(|t| {
            let mut tile = Tile::with_capacity(CAPACITY);
            let t = i32::try_from(t).expect("small");
            tile.radiation_flux = Fx::from_raw(40_000 * (t + 1));
            for x in 0..16 {
                let amount = Fx::from_int(i32::try_from(x).expect("small") + t);
                tile.patch
                    .set(Pool::Inorganic, Element::Carbon, x, 5, amount)
                    .expect("in bounds");
            }
            let rows: Vec<Organism> = (0..4)
                .map(|i| {
                    let id = next_entity_id;
                    next_entity_id += 1;
                    let genome = if i % 2 == 0 {
                        oscillator()
                    } else {
                        Genome::new(vec![]).expect("no genes")
                    };
                    Organism {
                        id,
                        genotype: genotypes.intern(genome, tau).0,
                        x: Fx::from_int(3 * i + t),
                        y: Fx::from_int(5),
                        heading: 0x1234,
                        energy: Fx::from_int(1_000),
                        c: Fx::from_int(300),
                        n: Fx::from_int(200),
                        p: Fx::from_int(100),
                        ..Organism::default()
                    }
                })
                .collect();
            tile.organisms.commit(&[], &rows);
            tile
        })
        .collect();
    WorldState {
        tick: 0,
        seed: 0xC4EC_4901_5EED,
        next_entity_id,
        genotypes,
        tiles,
    }
}

/// One whole tick: every tile, then the serial commit.
fn step(world: &mut WorldState, rules: &Rules) {
    world.tick += 1;
    let ctx = TickContext {
        genotypes: &world.genotypes,
        rules,
        world_seed: world.seed,
        tick: world.tick,
    };
    for tile in &mut world.tiles {
        tick(tile, &ctx);
    }
    serial_commit(
        &mut world.tiles,
        &mut world.genotypes,
        rules,
        &mut world.next_entity_id,
    );
}

fn run(world: WorldState, ticks: u64) -> WorldState {
    run_with(world, ticks, &rules())
}

fn run_with(mut world: WorldState, ticks: u64, rules: &Rules) -> WorldState {
    for _ in 0..ticks {
        step(&mut world, rules);
    }
    world
}

fn encoded(world: &WorldState) -> Vec<u8> {
    let mut out = Vec::new();
    world.encode(&mut out);
    out
}

fn decode(bytes: &[u8]) -> Result<WorldState, CanonError> {
    WorldState::decode(bytes, TILES, CAPACITY)
}

fn restore(checkpoint: &[u8]) -> Result<WorldState, CanonError> {
    WorldState::restore(checkpoint, MAX_BYTES, TILES, CAPACITY)
}

fn hex(hash: [u8; 32]) -> String {
    blake3::Hash::from_bytes(hash).to_hex().to_string()
}

/// A world of one tile per slice of rows, every organism carrying the empty genome,
/// with consistent live counts and next entity id.
fn tiny(tiles: &[&[Organism]]) -> WorldState {
    let mut genotypes = GenotypeTable::new();
    let mut next_entity_id = 0;
    let tiles = tiles
        .iter()
        .map(|rows| {
            let mut tile = Tile::with_capacity(CAPACITY);
            for row in *rows {
                genotypes.intern(
                    Genome::new(vec![]).expect("no genes"),
                    rules().speciation.tau(),
                );
                next_entity_id = next_entity_id.max(row.id + 1);
            }
            tile.organisms.commit(&[], rows);
            tile
        })
        .collect();
    WorldState {
        tick: 3,
        seed: 9,
        next_entity_id,
        genotypes,
        tiles,
    }
}

fn org(id: u64) -> Organism {
    Organism {
        id,
        x: Fx::from_int(1),
        y: Fx::from_int(2),
        ..Organism::default()
    }
}

#[test]
fn an_empty_world_is_its_header_and_three_zero_counts() {
    let world = WorldState {
        tick: 0x0102,
        seed: 0x0304,
        next_entity_id: 0x0506,
        genotypes: GenotypeTable::new(),
        tiles: vec![],
    };
    let mut want = b"DRFT".to_vec();
    want.extend([2, 0, 0, 0]);
    want.extend([2, 1, 0, 0, 0, 0, 0, 0]);
    want.extend([4, 3, 0, 0, 0, 0, 0, 0]);
    want.extend([6, 5, 0, 0, 0, 0, 0, 0]);
    // The entry count, the species count and the tile count.
    want.extend([0; 12]);
    assert_eq!(encoded(&world), want);
}

#[test]
fn a_tile_is_laid_out_field_by_field_with_no_padding() {
    let mut world = tiny(&[&[Organism {
        id: 0x0807_0605_0403_0201,
        genotype: 0,
        birth_tick: 0x11,
        x: Fx::from_raw(0x0002_0001),
        y: Fx::from_raw(0x0004_0003),
        heading: 0xBBAA,
        energy: Fx::from_raw(-1),
        c: Fx::from_raw(5),
        n: Fx::from_raw(6),
        p: Fx::from_raw(7),
    }]]);
    world.tiles[0].radiation_flux = Fx::from_raw(0x0A0B_0C0D);
    let bytes = encoded(&world);

    // Header 32, then the table: one entry with live count 1, species 0 and an empty
    // genome, then one species whose representative is genotype 0.
    assert_eq!(
        bytes[32..52],
        [1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0]
    );
    assert_eq!(bytes[52..60], [1, 0, 0, 0, 0, 0, 0, 0]);
    // One tile: its flux, then one organism.
    assert_eq!(bytes[60..64], [1, 0, 0, 0]);
    assert_eq!(bytes[64..68], [0x0D, 0x0C, 0x0B, 0x0A]);
    assert_eq!(bytes[68..72], [1, 0, 0, 0]);
    let mut row = vec![1, 2, 3, 4, 5, 6, 7, 8];
    row.extend([0, 0, 0, 0]);
    row.extend([0x11, 0, 0, 0, 0, 0, 0, 0]);
    row.extend([1, 0, 2, 0, 3, 0, 4, 0]);
    row.extend([0xAA, 0xBB]);
    row.extend([0xFF, 0xFF, 0xFF, 0xFF]);
    row.extend([5, 0, 0, 0, 6, 0, 0, 0, 7, 0, 0, 0]);
    assert_eq!(row.len(), 46);
    assert_eq!(bytes[72..118], row[..]);
    // 64 node values, all zero before the first tick, then the patch to the end.
    assert_eq!(bytes[118..374], [0; 256]);
    assert_eq!(bytes.len(), idx(374 + PATCH_BYTES));
    let patch_len = PATCH_BYTES - 4;
    assert_eq!(bytes[374..378], patch_len.to_le_bytes());
}

#[test]
fn decode_then_encode_is_byte_identical() {
    for ticks in [0, 1, 6] {
        let bytes = encoded(&run(new_world(), ticks));
        let decoded = decode(&bytes).unwrap();
        assert_eq!(encoded(&decoded), bytes, "after {ticks} ticks");
    }
}

#[test]
fn a_decoded_world_holds_the_same_state() {
    let world = run(new_world(), 5);
    let decoded = decode(&encoded(&world)).unwrap();
    assert_eq!(decoded.tick, 5);
    assert_eq!(decoded.seed, world.seed);
    assert_eq!(decoded.next_entity_id, world.next_entity_id);
    assert_eq!(decoded.genotypes.len(), world.genotypes.len());
    for ((id, a), (_, b)) in decoded.genotypes.iter().zip(world.genotypes.iter()) {
        // The hash is not in the encoding: decode recomputed it.
        assert_eq!((a.hash, a.live_count), (b.hash, b.live_count), "{id:?}");
        assert_eq!(a.genome, b.genome);
    }
    for (a, b) in decoded.tiles.iter().zip(&world.tiles) {
        assert_eq!(a.radiation_flux, b.radiation_flux);
        assert_eq!(a.patch, b.patch);
        assert_eq!(a.organisms.capacity(), CAPACITY);
        assert_eq!(a.organisms.len(), b.organisms.len());
        for i in 0..a.organisms.len() {
            assert_eq!(a.organisms.get(i), b.organisms.get(i));
        }
    }
}

#[test]
fn a_checkpoint_restores_to_a_state_with_the_same_hash() {
    let world = run(new_world(), 6);
    let checkpoint = world.checkpoint();
    assert!(checkpoint.len() < encoded(&world).len() / 10);
    let restored = restore(&checkpoint).unwrap();
    assert_eq!(restored.state_hash(), world.state_hash());
}

/// Update only for an intended change to the encoding (with a new `SCHEMA_VERSION`) or
/// to simulation behaviour. wasm32 is covered through `EXPECTED_CHECKSUM` in
/// `tests/determinism.rs`, which folds a state hash too.
const EXPECTED_STATE_HASH: &str =
    "a12e5ec79ba0ceaf7d53a22b4f817a8eb815f6a4c4081417389c595e0fb31dab";

#[test]
fn state_hash_matches_committed_value() {
    assert_eq!(hex(run(new_world(), 8).state_hash()), EXPECTED_STATE_HASH);
}

#[test]
fn the_hash_follows_the_state() {
    let world = run(new_world(), 4);
    let hash = world.state_hash();
    assert_eq!(hash, run(new_world(), 4).state_hash());
    assert_ne!(hash, run(new_world(), 5).state_hash());

    let mut changed = run(new_world(), 4);
    let o = changed.tiles[2].organisms.get(0);
    changed.tiles[2]
        .organisms
        .set_stores(0, o.energy, o.c, o.n, o.p + Fx::from_raw(1));
    assert_ne!(hash, changed.state_hash());

    let mut changed = run(new_world(), 4);
    changed.tiles[1].state.inputs_mut(0)[0] += Fx::from_raw(1);
    assert_ne!(hash, changed.state_hash());
}

#[test]
fn the_hash_does_not_depend_on_caches() {
    let mut world = run(new_world(), 3);
    let hash = world.state_hash();
    // The last commit added newborns that the controller state has no rows for yet.
    // Syncing gives them zeroed rows and compiles the new genotypes: no state changes.
    for tile in &mut world.tiles {
        tile.state.sync(&tile.organisms, &world.genotypes);
        tile.grid.rebuild(&tile.organisms);
    }
    assert_eq!(world.state_hash(), hash);
    // A decoded world has fresh buffers, nothing compiled and a commit count of 0.
    let decoded = decode(&encoded(&world)).unwrap();
    assert_ne!(
        decoded.tiles[0].organisms.generation(),
        world.tiles[0].organisms.generation()
    );
    assert_eq!(decoded.state_hash(), hash);
}

/// Checkpoint equivalence: running straight through equals saving, restoring and
/// continuing, wherever the save falls.
#[test]
fn running_straight_through_equals_save_restore_and_continue() {
    const TICKS: u64 = 8;
    let straight = run(new_world(), TICKS);
    // The run fills tiles, so the room limit is in play, and makes new genotypes.
    assert!(straight.tiles.iter().any(|t| t.organisms.len() == 40));
    assert!(straight.genotypes.len() > 2);
    for saved_at in [0, 1, 2, 5, TICKS] {
        let checkpoint = run(new_world(), saved_at).checkpoint();
        let resumed = run(restore(&checkpoint).unwrap(), TICKS - saved_at);
        assert_eq!(resumed.tick, TICKS);
        assert_eq!(
            hex(resumed.state_hash()),
            hex(straight.state_hash()),
            "saved at tick {saved_at}"
        );
    }
}

/// The species threshold is a rule and not in the checkpoint, so a resumed run must take it
/// from the rules it is stepped with.
#[test]
fn a_resumed_run_founds_the_same_species_at_any_tau() {
    const TICKS: u64 = 8;
    let mut species = Vec::new();
    for tau in [0, 16_384, 131_072] {
        let mut rules = rules();
        rules.speciation.tau_speciation = tau;
        let straight = run_with(new_world(), TICKS, &rules);
        let checkpoint = run_with(new_world(), 2, &rules).checkpoint();
        let resumed = run_with(restore(&checkpoint).unwrap(), TICKS - 2, &rules);
        assert_eq!(
            hex(resumed.state_hash()),
            hex(straight.state_hash()),
            "tau {tau}"
        );
        species.push(straight.genotypes.species_count());
    }
    // The threshold matters in this run: a larger one founds fewer species.
    assert!(species.is_sorted_by(|a, b| a > b), "{species:?}");
}

#[test]
#[should_panic(expected = "between ticks")]
fn a_tile_with_pending_births_is_not_encoded() {
    let mut world = new_world();
    let rules = rules();
    let ctx = TickContext {
        genotypes: &world.genotypes,
        rules: &rules,
        world_seed: world.seed,
        tick: 1,
    };
    assert_ne!(tick(&mut world.tiles[0], &ctx), []);
    let _ = world.state_hash();
}

#[test]
fn a_bad_header_or_length_is_rejected() {
    let bytes = encoded(&tiny(&[&[org(1), org(2)]]));
    assert!(decode(&bytes).is_ok());

    let mut bad = bytes.clone();
    bad[0] ^= 1;
    assert_eq!(decode(&bad).unwrap_err(), CanonError::Magic);

    let mut bad = bytes.clone();
    bad[4] = 1;
    assert_eq!(decode(&bad).unwrap_err(), CanonError::Version(1));

    let mut bad = bytes.clone();
    bad.push(0);
    assert_eq!(decode(&bad).unwrap_err(), CanonError::TrailingBytes);

    assert_eq!(
        decode(&bytes[..bytes.len() - 1]).unwrap_err(),
        CanonError::Truncated
    );
    assert_eq!(decode(&[]).unwrap_err(), CanonError::Truncated);

    // A forged organism count: far more rows than the remaining bytes could hold.
    let mut bad = bytes.clone();
    bad[68..72].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode(&bad).unwrap_err(), CanonError::Truncated);
    // A forged genotype count.
    let mut bad = bytes.clone();
    bad[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(decode(&bad).unwrap_err(), CanonError::Truncated);
}

#[test]
fn more_than_the_caller_allows_is_rejected() {
    let bytes = encoded(&tiny(&[&[org(1), org(2)], &[org(3)]]));
    assert!(WorldState::decode(&bytes, 2, 2).is_ok());
    assert_eq!(
        WorldState::decode(&bytes, 1, 2).unwrap_err(),
        CanonError::Capacity
    );
    assert_eq!(
        WorldState::decode(&bytes, 2, 1).unwrap_err(),
        CanonError::Capacity
    );
}

#[test]
fn unsorted_or_repeated_organism_ids_are_rejected() {
    let bytes = encoded(&tiny(&[&[org(1), org(2)]]));
    // The first organism's id is at 72: after the header, a one-entry table with one
    // species, the tile count, the flux and the organism count.
    assert_eq!(bytes[72..80], 1_u64.to_le_bytes());
    for id in [2_u64, 9] {
        let mut bad = bytes.clone();
        bad[72..80].copy_from_slice(&id.to_le_bytes());
        assert_eq!(decode(&bad).unwrap_err(), CanonError::OrganismIds, "{id}");
    }
    // The same id in two tiles.
    let bytes = encoded(&tiny(&[&[org(7)], &[org(7)]]));
    assert_eq!(decode(&bytes).unwrap_err(), CanonError::OrganismIds);
}

#[test]
fn state_the_tick_would_panic_on_is_rejected() {
    for (x, y) in [(128, 0), (0, 128), (-1, 0), (0, -1)] {
        let row = Organism {
            x: Fx::from_int(x),
            y: Fx::from_int(y),
            ..org(1)
        };
        let bytes = encoded(&tiny(&[&[row]]));
        assert_eq!(decode(&bytes).unwrap_err(), CanonError::Position, "{x} {y}");
    }
    // Just inside the patch is fine.
    let row = Organism {
        x: Fx::from_raw(Fx::from_int(128).to_raw() - 1),
        y: Fx::ZERO,
        ..org(1)
    };
    assert!(decode(&encoded(&tiny(&[&[row]]))).is_ok());

    let mut world = tiny(&[&[org(1)]]);
    world.tiles[0].radiation_flux = Fx::from_raw(-1);
    assert_eq!(
        decode(&encoded(&world)).unwrap_err(),
        CanonError::RadiationFlux
    );

    let row = Organism {
        genotype: 1,
        ..org(1)
    };
    let bytes = encoded(&tiny(&[&[row]]));
    assert_eq!(decode(&bytes).unwrap_err(), CanonError::UnknownGenotype);

    let mut world = tiny(&[&[org(1)]]);
    world.genotypes.retain(GenotypeId(0));
    assert_eq!(decode(&encoded(&world)).unwrap_err(), CanonError::LiveCount);

    let mut world = tiny(&[&[org(1)], &[org(4)]]);
    world.next_entity_id = 4;
    assert_eq!(
        decode(&encoded(&world)).unwrap_err(),
        CanonError::NextEntityId
    );
}

#[test]
fn a_bad_genome_table_or_patch_is_rejected() {
    // A world with no tiles and a table of `entries`, each `(live count, genome bytes)`,
    // all of species 0 when there are any, with entry 0 as that species' representative.
    let table = |entries: &[(u32, &[u8])]| {
        let mut out = encoded(&tiny(&[]));
        out.truncate(32);
        let mut w = Writer::new(&mut out);
        w.u32(u32::try_from(entries.len()).unwrap());
        for (live_count, genome) in entries {
            w.u32(*live_count);
            w.u32(0);
            w.bytes(genome);
        }
        w.u32(u32::from(!entries.is_empty()));
        if !entries.is_empty() {
            w.u32(0);
        }
        w.u32(0);
        out
    };
    let empty = Genome::new(vec![]).unwrap().encode();
    let genes = oscillator().encode();
    assert!(decode(&table(&[(0, &empty), (0, &genes)])).is_ok());
    assert_eq!(
        decode(&table(&[(0, &empty), (0, &empty)])).unwrap_err(),
        CanonError::DuplicateGenome
    );
    assert_eq!(
        decode(&table(&[(0, &genes[..genes.len() - 1])])).unwrap_err(),
        CanonError::Genome(GenomeError::Truncated)
    );

    // The last four bytes are the last patch value of the last tile.
    let mut bytes = encoded(&tiny(&[&[org(1)]]));
    let end = bytes.len();
    bytes[end - 1] = 0x80;
    assert_eq!(
        decode(&bytes).unwrap_err(),
        CanonError::Patch(micro::DecodeError::Negative)
    );
}

/// Decoder fuzzing: no flipped or missing byte makes the decoder panic, and whatever it
/// accepts is canonical, so it encodes back to exactly the bytes that were read.
#[test]
fn flipped_and_truncated_bytes_never_panic() {
    let mut world = tiny(&[&[org(1), org(5)]]);
    world
        .genotypes
        .intern(oscillator(), rules().speciation.tau());
    world.genotypes.release(GenotypeId(1));
    let bytes = encoded(&world);
    assert!(decode(&bytes).is_ok());

    // Every byte before the patch values, and a sample of those: they are all alike.
    let head = bytes.len() - idx(PATCH_BYTES) + 8;
    let offsets = (0..head).chain((head..bytes.len()).step_by(4_099));
    let mut accepted = 0;
    for offset in offsets.clone() {
        for mask in [0x01, 0xFF] {
            let mut bad = bytes.clone();
            bad[offset] ^= mask;
            if let Ok(decoded) = decode(&bad) {
                assert_eq!(encoded(&decoded), bad, "offset {offset}");
                accepted += 1;
            }
        }
        assert!(decode(&bytes[..offset]).is_err(), "cut at {offset}");
    }
    // Some flips only change a value (a store, a node, a pool) and are still valid.
    assert!(accepted > 0);
}

#[test]
fn a_decompression_bomb_is_rejected() {
    let world = tiny(&[&[org(1)]]);
    let checkpoint = world.checkpoint();
    let size = u64::try_from(encoded(&world).len()).unwrap();
    assert!(WorldState::restore(&checkpoint, size, 1, 4).is_ok());
    assert_eq!(
        WorldState::restore(&checkpoint, size - 1, 1, 4).unwrap_err(),
        CanonError::TooLarge
    );

    // 64 MiB of zeros in a few kilobytes.
    let bomb = zstd::encode_all(&vec![0_u8; 1 << 26][..], 3).unwrap();
    assert!(bomb.len() < 1 << 16);
    assert_eq!(
        WorldState::restore(&bomb, 1 << 20, 1, 4).unwrap_err(),
        CanonError::TooLarge
    );
}

#[test]
fn a_corrupt_checkpoint_is_rejected() {
    let world = tiny(&[&[org(1), org(5)]]);
    let hash = world.state_hash();
    let checkpoint = world.checkpoint();
    assert_eq!(restore(b"not zstd").unwrap_err(), CanonError::Compression);
    assert_eq!(
        restore(&checkpoint[..checkpoint.len() - 1]).unwrap_err(),
        CanonError::Compression
    );
    // Valid zstd, but not a world.
    let other = zstd::encode_all(&b"hello"[..], 3).unwrap();
    assert_eq!(restore(&other).unwrap_err(), CanonError::Magic);

    // A flipped byte is caught by zstd or by the decoder. The few that zstd ignores
    // (unused header bits) restore the same state.
    let mut rejected = 0;
    for offset in 0..checkpoint.len() {
        let mut bad = checkpoint.clone();
        bad[offset] ^= 0xFF;
        match restore(&bad) {
            Ok(restored) => assert_eq!(restored.state_hash(), hash, "offset {offset}"),
            Err(_) => rejected += 1,
        }
    }
    assert!(rejected * 10 > checkpoint.len() * 9);
}
