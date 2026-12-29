//! The per-tile hash chain, the epoch record and the pure replay verifier.

use driftline_core::canon::Reader;
use driftline_core::index::idx;
use driftline_core::micro::Element;
use driftline_core::observe::{AppliedPerturbation, EventDigest, Observer, Recording};
use driftline_core::replay::{
    Divergence, Limits, ReplayError, ReplayInput, check_wal, epoch_rules, replay, verify_chain,
};
use driftline_core::rules::Rules;
use driftline_core::world::SCHEMA_VERSION;
use driftline_core::{
    BirthRecord, Epoch, EpochStart, Fx, HashRecord, MACRO_TICK, Perturbation, PerturbationKind,
    World, chain_root, rules_hash,
};

const MACRO: u64 = 2;
const TILES: u16 = 2;
const ORGANISMS: u32 = 6;
const LIMITS: Limits = Limits {
    max_bytes: 1 << 30,
    max_tiles: 16,
    capacity: 400,
};

fn rules_text(tau: i64) -> String {
    format!(
        "[limits]\nmax_energy = 1024\nmax_store = 512\nmax_organisms_per_tile = 400\n\
     [chemistry]\ndiffusion_rate = 8192\ndecomposition_rate = 3277\ne_c = 4\n\
     [division]\nmin_energy = 8\nmin_store = 2\n\
     [mutation]\npoint_ppm = 150000\nweight_ppm = 200000\nduplication_ppm = 100000\n\
     deletion_ppm = 50000\nconnection_ppm = 150000\ncondition_ppm = 50000\nmax_ppm = 600000\n\
     [speciation]\ntau_speciation = {tau}\nunshared_take_ppm = 500000\n"
    )
}

fn rules(tau: i64) -> Rules {
    rules_text(tau).parse().expect("valid rules")
}

fn perturbation(seq: u64, apply_tick: u64, tile: u16, amount: i32) -> Perturbation {
    Perturbation {
        seq,
        apply_tick,
        kind: PerturbationKind::AddInorganic,
        tile,
        x: 1,
        y: 2,
        element: Element::Carbon,
        amount: Fx::from_raw(amount),
    }
}

/// Counts what a replay reports.
#[derive(Default)]
struct Events {
    births: u64,
    perturbations: Vec<AppliedPerturbation>,
    epochs: Vec<EpochStart>,
}

impl Observer for Events {
    fn birth(&mut self, _: u64, _: &BirthRecord<'_>) {
        self.births += 1;
    }
    fn perturbation(&mut self, applied: AppliedPerturbation, _: &Perturbation) {
        self.perturbations.push(applied);
    }
    fn epoch(&mut self, start: EpochStart) {
        self.epochs.push(start);
    }
}

/// A live run of `windows` Macro Ticks, with what a durable runner would have recorded:
/// a checkpoint at the start and after every window, and one hash record per window.
struct Live {
    epoch: Epoch,
    rules: String,
    checkpoints: Vec<Vec<u8>>,
    records: Vec<HashRecord>,
    wal: Vec<Perturbation>,
    events: Events,
}

fn live(tau: i64, windows: u64, wal: &[Perturbation]) -> Live {
    let text = rules_text(tau);
    let mut world = World::new(11, &rules(tau), TILES, ORGANISMS).expect("founders fit");
    let epoch = Epoch::new(0, "abc123", text.as_bytes(), world.state(), MACRO);
    let mut checkpoints = vec![world.state().checkpoint()];
    let mut records = Vec::new();
    let mut events = Events::default();
    let mut digest = EventDigest::new();
    let mut prev = epoch.initial_state_hash;
    for _ in 0..windows {
        let end = world.state().tick + MACRO;
        let mut due: Vec<Perturbation> = wal
            .iter()
            .filter(|p| p.apply_tick <= end && p.apply_tick > end - MACRO)
            .copied()
            .collect();
        due.sort_by_key(Perturbation::key);
        world
            .step_with(
                MACRO,
                &due,
                &mut Recording {
                    digest: &mut digest,
                    inner: &mut events,
                },
            )
            .expect("steps");
        let record = HashRecord::new(world.state(), &prev, &mut digest);
        prev = record.root;
        records.push(record);
        checkpoints.push(world.state().checkpoint());
    }
    Live {
        epoch,
        rules: text,
        checkpoints,
        records,
        wal: wal.to_vec(),
        events,
    }
}

fn input(l: &Live, checkpoint: u32, to_tick: u64) -> ReplayInput<'_> {
    ReplayInput {
        checkpoint: &l.checkpoints[idx(checkpoint)],
        epoch: &l.epoch,
        rules: l.rules.as_bytes(),
        wal: &l.wal,
        chain: &l.records,
        to_tick,
        limits: LIMITS,
    }
}

fn count(l: &Live) -> u32 {
    u32::try_from(l.checkpoints.len()).expect("few")
}

const TAU_SMALL: i64 = 1;
const TAU_DEFAULT: i64 = 16384;

fn wal() -> Vec<Perturbation> {
    vec![
        perturbation(0, 2, 1, 700),
        perturbation(1, 5, 0, 900),
        perturbation(2, 5, 0, 100),
    ]
}

#[test]
fn the_epoch_stamp_has_the_documented_fields() {
    let w = World::new(1, &rules(TAU_DEFAULT), 1, 5).expect("fits");
    let e = Epoch::new(3, "deadbeef", b"rules bytes", w.state(), 42);
    assert_eq!(e.epoch_id, 3);
    assert_eq!(e.start_tick, 0);
    assert_eq!(e.engine_git_sha, "deadbeef");
    assert_eq!(e.schema_version, SCHEMA_VERSION);
    assert_eq!(e.rules_toml_hash, rules_hash(b"rules bytes"));
    assert_eq!(e.initial_state_hash, w.hash());
    assert_eq!(e.macro_tick, 42);
    assert_ne!(rules_hash(b"rules bytes"), rules_hash(b"rules byteS"));
    assert_eq!(MACRO_TICK, 10_000);
}

#[test]
fn the_epoch_and_hash_record_encodings_round_trip_and_reject_forgeries() {
    let l = live(TAU_DEFAULT, 1, &[]);
    let mut bytes = Vec::new();
    l.epoch.encode(&mut bytes);
    assert_eq!(
        Epoch::decode(&mut Reader::new(&bytes)).expect("decodes"),
        l.epoch
    );
    for len in 0..bytes.len() {
        assert!(Epoch::decode(&mut Reader::new(&bytes[..len])).is_err());
    }
    // A commit that is not UTF-8.
    let mut invalid = Vec::new();
    {
        let mut w = driftline_core::canon::Writer::new(&mut invalid);
        w.u64(0);
        w.u64(0);
        w.bytes(&[0xff]);
    }
    invalid.extend_from_slice(&[0; 4 + 8 + 64]);
    assert!(Epoch::decode(&mut Reader::new(&invalid)).is_err());

    let mut bytes = Vec::new();
    l.records[0].encode(&mut bytes);
    assert_eq!(
        HashRecord::decode(&mut Reader::new(&bytes)).expect("decodes"),
        l.records[0]
    );
    for len in 0..bytes.len() {
        assert!(HashRecord::decode(&mut Reader::new(&bytes[..len])).is_err());
    }
    // A forged tile count cannot make the decoder allocate more than the bytes could hold.
    bytes[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(HashRecord::decode(&mut Reader::new(&bytes)).is_err());
}

#[test]
fn changing_one_tile_changes_only_its_hash_and_every_later_root() {
    let a = live(TAU_DEFAULT, 2, &[]);
    let b = live(TAU_DEFAULT, 2, &[perturbation(0, 1, 1, 5)]);
    // Tile 1 differs from the first Macro Tick on, tile 0 never does.
    for (ra, rb) in a.records.iter().zip(&b.records) {
        assert_eq!(ra.tile_hashes[0], rb.tile_hashes[0]);
        assert_ne!(ra.tile_hashes[1], rb.tile_hashes[1]);
        assert_ne!(ra.root, rb.root);
    }
    let state = World::new(1, &rules(TAU_DEFAULT), 2, 5).expect("fits");
    let hashes = state.state().tile_hashes();
    assert_eq!(state.state().tile_hash(0), Some(hashes[0]));
    assert_eq!(state.state().tile_hash(1), Some(hashes[1]));
    assert_eq!(state.state().tile_hash(2), None);
    assert_ne!(
        chain_root(&[0; 32], 1, &[0; 32], &hashes),
        chain_root(&[0; 32], 2, &[0; 32], &hashes)
    );
    assert_ne!(
        chain_root(&[0; 32], 1, &[0; 32], &hashes),
        chain_root(&[1; 32], 1, &[0; 32], &hashes)
    );
}

#[test]
fn two_runs_of_the_same_seed_give_identical_chains() {
    let a = live(TAU_SMALL, 3, &wal());
    let b = live(TAU_SMALL, 3, &wal());
    assert_eq!(a.records, b.records);
}

#[test]
fn replay_from_every_checkpoint_matches_the_whole_chain() {
    let l = live(TAU_DEFAULT, 4, &wal());
    assert!(l.events.births > 0, "the run must have births to be a test");
    let end = l.records.last().expect("records").tick;
    for i in 0..count(&l) {
        let mut seen = Events::default();
        let done = replay(&input(&l, i, end), &mut seen).expect("replays");
        assert_eq!(done.root, l.records.last().expect("records").root);
        assert_eq!(done.world.state().tick, end);
        assert_eq!(
            seen.epochs,
            [EpochStart {
                tick: 0,
                epoch_id: 0
            }]
        );
    }
}

#[test]
fn a_full_replay_reports_the_same_births_and_perturbations_as_the_live_run() {
    let l = live(TAU_DEFAULT, 4, &wal());
    let mut seen = Events::default();
    replay(&input(&l, 0, 12), &mut seen).expect("replays");
    assert_eq!(seen.births, l.events.births);
    assert_eq!(seen.perturbations, l.events.perturbations);
    assert_eq!(seen.perturbations.len(), 3);
}

#[test]
fn replay_stops_at_to_tick() {
    let l = live(TAU_DEFAULT, 4, &[]);
    let done = replay(&input(&l, 0, 7), &mut ()).expect("replays");
    assert_eq!(done.world.state().tick, 6);
    assert_eq!(done.root, l.records[2].root);
}

#[test]
fn a_small_tau_replays_exactly_and_the_default_would_give_another_chain() {
    let small = live(TAU_SMALL, 4, &[]);
    let default = live(TAU_DEFAULT, 4, &[]);
    // The test is only meaningful if the threshold changes the run.
    assert_ne!(
        small.records.last().expect("r").root,
        default.records.last().expect("r").root
    );
    let end = small.records.last().expect("r").tick;
    for i in 0..count(&small) {
        let done = replay(&input(&small, i, end), &mut ()).expect("replays");
        assert_eq!(done.root, small.records.last().expect("r").root);
    }
    // The same chain checked by a world that has the default threshold diverges.
    let mut world = World::from_state(
        driftline_core::WorldState::restore(&small.checkpoints[1], 1 << 30, 16, 400).expect("ok"),
        &rules(TAU_DEFAULT),
    );
    let err = verify_chain(
        &mut world,
        &small.epoch,
        small.records[0].root,
        &small.records[1..],
        &[],
        &mut (),
    )
    .expect_err("another tau gives another chain");
    assert!(matches!(err, ReplayError::Diverged(_)), "{err}");
}

#[test]
fn from_state_continues_exactly_where_the_saved_world_would() {
    let r = rules(TAU_SMALL);
    let mut original = World::new(11, &r, TILES, ORGANISMS).expect("fits");
    original.step(MACRO);
    let state =
        driftline_core::WorldState::restore(&original.state().checkpoint(), 1 << 30, 16, 400)
            .expect("restores");
    let mut restored = World::from_state(state, &r);
    assert_eq!(restored.hash(), original.hash());
    original.step(2 * MACRO);
    restored.step(2 * MACRO);
    assert_eq!(restored.hash(), original.hash());
    assert_eq!(
        restored.state().genotypes.species_count(),
        original.state().genotypes.species_count()
    );
}

#[test]
fn set_rules_changes_the_threshold_only_for_genotypes_interned_afterwards() {
    // At the largest tau every child joins its parent's species.
    let mut w = World::new(11, &rules(131_072), TILES, ORGANISMS).expect("fits");
    let founders = w.state().genotypes.species_count();
    w.step(2 * MACRO);
    assert!(w.state().genotypes.len() > 4, "children were born");
    assert_eq!(w.state().genotypes.species_count(), founders);
    w.set_rules(&rules(0));
    let before = w.state().genotypes.len();
    w.step(2 * MACRO);
    assert!(w.state().genotypes.len() > before, "children were born");
    assert!(w.state().genotypes.species_count() > founders);
    // The species that existed were not reassigned.
    assert!(
        w.state()
            .genotypes
            .iter()
            .take(idx(before))
            .all(|(_, g)| g.species.0 < founders)
    );
}

#[test]
fn replay_rejects_rules_that_do_not_match_the_epoch() {
    let l = live(TAU_DEFAULT, 1, &[]);
    let other = rules_text(TAU_SMALL);
    let mut i = input(&l, 0, 3);
    i.rules = other.as_bytes();
    assert!(matches!(
        replay(&i, &mut ()),
        Err(ReplayError::RulesMismatch)
    ));
    assert!(matches!(
        epoch_rules(&l.epoch, b"nope"),
        Err(ReplayError::RulesMismatch)
    ));
    // Right hash, but not rules.
    let junk = Epoch {
        rules_toml_hash: rules_hash(b"x = 1"),
        ..l.epoch.clone()
    };
    assert!(matches!(
        epoch_rules(&junk, b"x = 1"),
        Err(ReplayError::RulesInvalid(_))
    ));
    let bad_utf8 = Epoch {
        rules_toml_hash: rules_hash(&[0xff]),
        ..l.epoch.clone()
    };
    assert!(matches!(
        epoch_rules(&bad_utf8, &[0xff]),
        Err(ReplayError::RulesInvalid(_))
    ));
}

#[test]
fn a_tampered_wal_record_is_reported_at_its_tile_and_tick() {
    let mut l = live(TAU_DEFAULT, 3, &wal());
    l.wal[0].amount = Fx::from_raw(701);
    let err = replay(&input(&l, 0, 6), &mut ()).expect_err("diverges");
    assert!(
        matches!(
            err,
            ReplayError::Diverged(Divergence::Tile { tick: 2, tile: 1 })
        ),
        "{err}"
    );
}

#[test]
fn a_dropped_wal_record_is_a_sequence_gap() {
    let mut l = live(TAU_DEFAULT, 3, &wal());
    l.wal.remove(1);
    assert!(matches!(
        replay(&input(&l, 0, 6), &mut ()),
        Err(ReplayError::WalSequence {
            expected: 1,
            found: 2
        })
    ));
    assert!(check_wal(&wal()).is_ok());
}

#[test]
fn a_tampered_chain_entry_is_reported_as_what_it_is() {
    let l = live(TAU_DEFAULT, 3, &wal());
    let run = |l: &Live| replay(&input(l, 0, 6), &mut ()).expect_err("diverges");

    let mut t = live(TAU_DEFAULT, 3, &wal());
    t.records[1].tile_hashes[1][0] ^= 1;
    assert!(matches!(
        run(&t),
        ReplayError::Diverged(Divergence::Tile { tick: 4, tile: 1 })
    ));

    let mut t = live(TAU_DEFAULT, 3, &wal());
    t.records[1].global_hash[0] ^= 1;
    assert!(matches!(
        run(&t),
        ReplayError::Diverged(Divergence::Global { tick: 4 })
    ));

    let mut t = live(TAU_DEFAULT, 3, &wal());
    t.records[1].root[0] ^= 1;
    assert!(matches!(
        run(&t),
        ReplayError::Diverged(Divergence::Root { tick: 4 })
    ));

    let mut t = live(TAU_DEFAULT, 3, &wal());
    t.records[2].events_digest[0] ^= 1;
    assert!(matches!(
        run(&t),
        ReplayError::Diverged(Divergence::EventDigest { tick: 6 })
    ));

    let mut t = live(TAU_DEFAULT, 3, &wal());
    t.records[1].tile_hashes.pop();
    assert!(matches!(
        run(&t),
        ReplayError::Diverged(Divergence::Tile { tick: 4, tile: 1 })
    ));

    let mut t = live(TAU_DEFAULT, 3, &wal());
    t.records[1].tick = 5;
    assert!(matches!(
        run(&t),
        ReplayError::ChainTicks {
            expected: 4,
            found: 5
        }
    ));
    drop(l);
}

#[test]
fn a_checkpoint_that_does_not_match_the_log_is_refused() {
    let l = live(TAU_DEFAULT, 3, &wal());
    // Checkpoints of other worlds.
    let other = live(TAU_SMALL, 1, &[]);
    let seed12 = World::new(12, &rules(TAU_DEFAULT), TILES, ORGANISMS)
        .expect("fits")
        .state()
        .checkpoint();
    let mut i = input(&l, 0, 9);
    i.checkpoint = &other.checkpoints[1];
    assert!(matches!(
        replay(&i, &mut ()),
        Err(ReplayError::StartState { tick: 2 })
    ));
    let mut i = input(&l, 0, 9);
    i.checkpoint = &seed12;
    assert!(matches!(
        replay(&i, &mut ()),
        Err(ReplayError::StartState { tick: 0 })
    ));
    // A checkpoint with no record in the chain.
    let mut i = input(&l, 1, 9);
    let cut = l.records[1..].to_vec();
    i.chain = &cut;
    assert!(matches!(
        replay(&i, &mut ()),
        Err(ReplayError::StartState { tick: 2 })
    ));
    // Damaged bytes, and a checkpoint before the epoch.
    let mut i = input(&l, 0, 9);
    i.checkpoint = b"not a checkpoint";
    assert!(matches!(replay(&i, &mut ()), Err(ReplayError::Restore(_))));
    let mut i = input(&l, 2, 9);
    let late = Epoch {
        start_tick: 9,
        ..l.epoch.clone()
    };
    i.epoch = &late;
    assert!(matches!(
        replay(&i, &mut ()),
        Err(ReplayError::OutsideEpoch { tick: 4 })
    ));
}

#[test]
fn replay_reports_a_logged_perturbation_it_cannot_apply() {
    let mut l = live(TAU_DEFAULT, 2, &[]);
    l.wal = vec![perturbation(0, 2, 7, 1)];
    let err = replay(&input(&l, 0, 4), &mut ()).expect_err("no such tile");
    assert!(matches!(err, ReplayError::Perturbation(_)), "{err}");
}

#[test]
fn errors_name_what_went_wrong() {
    let e = ReplayError::Diverged(Divergence::Tile { tick: 6, tile: 1 });
    assert!(e.to_string().contains("tile 1"));
    assert!(ReplayError::RulesMismatch.to_string().contains("rules"));
    assert!(
        std::error::Error::source(&ReplayError::Restore(driftline_core::CanonError::Magic))
            .is_some()
    );
    assert!(std::error::Error::source(&e).is_none());
}

#[test]
fn every_replay_error_displays_its_details() {
    let errors = [
        ReplayError::RulesInvalid("bad".into()),
        ReplayError::StartState { tick: 4 },
        ReplayError::OutsideEpoch { tick: 5 },
        ReplayError::WalSequence {
            expected: 1,
            found: 3,
        },
        ReplayError::ChainTicks {
            expected: 6,
            found: 8,
        },
        ReplayError::Diverged(Divergence::Global { tick: 7 }),
        ReplayError::Diverged(Divergence::Root { tick: 8 }),
        ReplayError::Diverged(Divergence::EventDigest { tick: 9 }),
        ReplayError::Perturbation(driftline_core::PerturbationError::PoolOverflow),
    ];
    for (error, needle) in errors.iter().zip([
        "bad", "tick 4", "tick 5", "seq 1", "found 8", "tick 7", "tick 8", "tick 9", "overflow",
    ]) {
        assert!(error.to_string().contains(needle), "{error}");
    }
    assert!(std::error::Error::source(&errors[8]).is_some());
}
