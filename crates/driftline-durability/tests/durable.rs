//! A durable run: what it writes, when, and what it refuses.

mod common;

use common::{Events, MACRO, SHAPE, TAU_DEFAULT, TAU_SMALL, cfg, create, request, rules_text};
use driftline_core::canon::Reader;
use driftline_core::micro::Element;
use driftline_core::{
    Epoch, EpochStart, HashRecord, MACRO_TICK, Perturbation, PerturbationError, rules_hash,
};
use driftline_durability::log::scan;
use driftline_durability::store::Store;
use driftline_durability::{CHECKPOINT_EVERY, Config, Durable, DurableError, Wal, recover};

fn records(dir: &std::path::Path) -> Vec<Vec<u8>> {
    scan(&Store::new(dir).chain_path()).expect("reads").records
}

#[test]
fn the_defaults_are_the_documented_ones() {
    let c = Config::new("sha");
    assert_eq!((c.macro_tick, c.checkpoint_every), (MACRO_TICK, 6));
    assert_eq!(CHECKPOINT_EVERY, 6);
}

#[test]
fn a_checkpoint_is_written_at_the_start_and_every_n_macro_ticks() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut d = create(dir.path(), TAU_DEFAULT, 3);
    d.run(14, &mut ()).expect("runs");
    let store = Store::new(dir.path());
    assert_eq!(store.checkpoint_ticks().expect("lists"), [0, 6, 12]);

    // The default interval of 6, with a Macro Tick of 1 so that the run stays short.
    let dir = tempfile::tempdir().expect("temp dir");
    let config = Config {
        macro_tick: 1,
        ..Config::new("sha")
    };
    let mut d = Durable::create(
        dir.path(),
        rules_text(TAU_DEFAULT).as_bytes(),
        SHAPE,
        config,
        &mut (),
    )
    .expect("creates");
    d.run(13, &mut ()).expect("runs");
    assert_eq!(
        Store::new(dir.path()).checkpoint_ticks().expect("lists"),
        [0, 6, 12]
    );
}

#[test]
fn the_chain_log_has_the_epoch_and_one_hash_record_per_macro_tick() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut d = create(dir.path(), TAU_SMALL, 3);
    d.run(7, &mut ()).expect("runs");
    assert_eq!(d.tick(), 7);
    let all = records(dir.path());
    assert_eq!(all.len(), 1 + 3, "the epoch and the boundaries 2, 4 and 6");
    assert_eq!(all[0][0], 0);
    let epoch = Epoch::decode(&mut Reader::new(&all[0][1..])).expect("epoch");
    assert_eq!(
        (
            epoch.epoch_id,
            epoch.start_tick,
            epoch.macro_tick,
            epoch.engine_git_sha.as_str()
        ),
        (0, 0, MACRO, "test-sha")
    );
    let mut ticks = Vec::new();
    for payload in &all[1..] {
        assert_eq!(payload[0], 1);
        ticks.push(
            HashRecord::decode(&mut Reader::new(&payload[1..]))
                .expect("hash")
                .tick,
        );
    }
    assert_eq!(ticks, [2, 4, 6]);
    // The rules are stored under their hash, before the start checkpoint needs them.
    let stored = Store::new(dir.path())
        .read_rules(&epoch.rules_toml_hash)
        .expect("reads")
        .expect("stored");
    assert_eq!(rules_hash(&stored), epoch.rules_toml_hash);
    assert_eq!(stored, rules_text(TAU_SMALL).as_bytes());
    assert_eq!(d.epoch(), &epoch);
    assert_eq!(d.dir(), dir.path());
}

#[test]
fn a_perturbation_is_on_disk_before_it_is_scheduled_and_applied_in_its_tick() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut events = Events::default();
    let mut d = Durable::create(
        dir.path(),
        rules_text(TAU_DEFAULT).as_bytes(),
        SHAPE,
        cfg(100),
        &mut events,
    )
    .expect("creates");
    let p = d.submit(request(5, 1, 100)).expect("submits");
    assert_eq!((p.seq, p.apply_tick), (0, 5));
    assert_eq!(d.pending(), [p]);
    let logged = scan(&Store::new(dir.path()).wal_path()).expect("reads");
    assert_eq!(
        logged.records.len(),
        1,
        "flushed by the time submit returned"
    );
    d.run(4, &mut events).expect("runs");
    assert_eq!(events.perturbations, []);
    d.run(2, &mut events).expect("runs");
    assert_eq!(events.perturbations.len(), 1);
    assert_eq!(events.perturbations[0].tick, 5);
    assert_eq!(d.pending(), []);
    assert_eq!(
        events.epochs,
        [EpochStart {
            tick: 0,
            epoch_id: 0
        }]
    );
}

#[test]
fn a_bad_perturbation_is_refused_and_not_logged() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut d = create(dir.path(), TAU_DEFAULT, 100);
    d.run(3, &mut ()).expect("runs");
    let refused = |d: &mut Durable, r| match d.submit(r) {
        Err(DurableError::Perturbation(e)) => e,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!(
        refused(&mut d, request(3, 0, 1)),
        PerturbationError::NotInFuture {
            apply_tick: 3,
            tick: 3
        }
    );
    assert_eq!(
        refused(&mut d, request(1, 0, 1)),
        PerturbationError::NotInFuture {
            apply_tick: 1,
            tick: 3
        }
    );
    let mut unknown = request(9, 0, 1);
    unknown.kind = 7;
    assert_eq!(
        refused(&mut d, unknown),
        PerturbationError::UnsupportedKind(7)
    );
    assert_eq!(
        refused(&mut d, request(9, 9, 1)),
        PerturbationError::TileOutOfRange { tile: 9 }
    );
    let mut off = request(9, 0, 1);
    off.x = 128;
    assert_eq!(
        refused(&mut d, off),
        PerturbationError::CellOutOfRange { x: 128, y: 2 }
    );
    assert_eq!(
        refused(&mut d, request(9, 0, -1)),
        PerturbationError::NegativeAmount
    );
    assert_eq!(
        refused(&mut d, request(9, 0, i32::MAX)),
        PerturbationError::PoolOverflow
    );
    assert!(
        DurableError::Perturbation(PerturbationError::PoolOverflow)
            .to_string()
            .contains("overflow")
    );
    assert_eq!(d.pending(), []);
    assert_eq!(
        scan(&Store::new(dir.path()).wal_path())
            .expect("reads")
            .records
            .len(),
        0
    );
    // Perturbations land in order, whatever order they were submitted in.
    d.submit(request(9, 1, 5)).expect("submits");
    d.submit(request(6, 0, 5)).expect("submits");
    let ticks: Vec<u64> = d.pending().iter().map(|p| p.apply_tick).collect();
    assert_eq!(ticks, [6, 9]);
}

#[test]
fn a_rules_change_waits_for_the_boundary_and_starts_a_new_epoch() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut events = Events::default();
    let mut d = Durable::create(
        dir.path(),
        rules_text(TAU_DEFAULT).as_bytes(),
        SHAPE,
        cfg(100),
        &mut events,
    )
    .expect("creates");
    d.run(3, &mut events).expect("runs");
    let new_rules = rules_text(TAU_SMALL);
    assert!(matches!(
        d.queue_rules(b"nonsense".to_vec()),
        Err(DurableError::Rules(_))
    ));
    d.queue_rules(new_rules.clone().into_bytes())
        .expect("queues");
    // Mid-window: nothing changes yet.
    assert_eq!(d.epoch().epoch_id, 0);
    d.run(0, &mut events).expect("runs");
    assert_eq!(d.epoch().epoch_id, 0);
    d.run(1, &mut events).expect("runs");
    assert_eq!(
        (d.tick(), d.epoch().epoch_id, d.epoch().start_tick),
        (4, 1, 4)
    );
    assert_eq!(d.epoch().rules_toml_hash, rules_hash(new_rules.as_bytes()));
    assert_eq!(d.epoch().initial_state_hash, d.world().hash());
    assert_eq!(d.root(), d.epoch().initial_state_hash);
    assert_eq!(
        events.epochs,
        [
            EpochStart {
                tick: 0,
                epoch_id: 0
            },
            EpochStart {
                tick: 4,
                epoch_id: 1
            }
        ]
    );
    // The boundary got its checkpoint although the interval is far off, and the new rules
    // are stored.
    let store = Store::new(dir.path());
    assert_eq!(store.checkpoint_ticks().expect("lists"), [0, 4]);
    assert!(
        store
            .read_rules(&d.epoch().rules_toml_hash)
            .expect("reads")
            .is_some()
    );
    // The old epoch's last record is in the log, then the new epoch's.
    let all = records(dir.path());
    let tags: Vec<u8> = all.iter().map(|p| p[0]).collect();
    assert_eq!(tags, [0, 1, 1, 0]);
}

#[test]
fn a_run_can_only_be_created_once_per_directory_and_with_sane_settings() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(create(dir.path(), TAU_DEFAULT, 2));
    let again = Durable::create(
        dir.path(),
        rules_text(TAU_DEFAULT).as_bytes(),
        SHAPE,
        cfg(2),
        &mut (),
    );
    assert!(matches!(again, Err(DurableError::AlreadyInitialised)));

    let other = tempfile::tempdir().expect("temp dir");
    let zero = Config {
        macro_tick: 0,
        ..cfg(2)
    };
    assert!(matches!(
        Durable::create(other.path(), rules_text(1).as_bytes(), SHAPE, zero, &mut ()),
        Err(DurableError::Config(_))
    ));
    let zero = Config {
        checkpoint_every: 0,
        ..cfg(2)
    };
    assert!(matches!(
        Durable::create(other.path(), rules_text(1).as_bytes(), SHAPE, zero, &mut ()),
        Err(DurableError::Config(_))
    ));
    assert!(matches!(
        Durable::create(other.path(), b"junk", SHAPE, cfg(2), &mut ()),
        Err(DurableError::Rules(_))
    ));
    let mut shape = SHAPE;
    shape.organisms = 401;
    assert!(matches!(
        Durable::create(
            other.path(),
            rules_text(1).as_bytes(),
            shape,
            cfg(2),
            &mut ()
        ),
        Err(DurableError::World(_))
    ));
    let blocked = other.path().join("file");
    std::fs::write(&blocked, b"x").expect("writes");
    assert!(matches!(
        Durable::create(
            &blocked.join("inside"),
            rules_text(1).as_bytes(),
            SHAPE,
            cfg(2),
            &mut ()
        ),
        Err(DurableError::Io { .. })
    ));
}

#[test]
fn a_perturbation_that_overflows_with_the_pending_ones_is_refused_and_not_logged() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut d = create(dir.path(), TAU_DEFAULT, 100);
    // Each fits the pool alone; together they overflow it, whatever their ticks.
    let first = d.submit(request(2, 0, 1 << 30)).expect("fits");
    // The last amount fits with the pending one but not with what the pool already holds.
    for (tick, amount) in [(1, 1 << 30), (2, 1 << 30), (3, (1 << 30) - 1)] {
        assert!(matches!(
            d.submit(request(tick, 0, amount)),
            Err(DurableError::Perturbation(PerturbationError::PoolOverflow))
        ));
    }
    assert_eq!(d.pending(), [first]);
    let logged = scan(&Store::new(dir.path()).wal_path()).expect("reads");
    assert_eq!(logged.records.len(), 1);
    // Other tiles, cells and elements have pools of their own.
    d.submit(request(2, 1, 1 << 30)).expect("another tile");
    let mut other = request(2, 0, 1 << 30);
    other.x += 1;
    d.submit(other).expect("another cell");
    let mut other = request(2, 0, 1 << 30);
    other.element = Element::Nitrogen;
    d.submit(other).expect("another element");
    d.run(4, &mut ()).expect("runs past them");
}

#[test]
fn a_perturbation_that_cannot_be_applied_poisons_the_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut d = create(dir.path(), TAU_DEFAULT, 100);
    let p = d.submit(request(2, 0, 1 << 30)).expect("fits");
    drop(d);
    // `submit` refuses a second one that overflows with the first, so write it to the log
    // directly.
    let (mut wal, ..) = Wal::open(&Store::new(dir.path()).wal_path()).expect("opens");
    wal.append(&Perturbation { seq: 1, ..p }).expect("appends");
    drop(wal);
    let (mut d, _) = recover(dir.path(), cfg(100), &mut ()).expect("recovers");
    let err = d.run(2, &mut ()).expect_err("overflows");
    assert!(matches!(
        err,
        DurableError::Perturbation(PerturbationError::PoolOverflow)
    ));
    assert!(matches!(d.run(1, &mut ()), Err(DurableError::Poisoned)));
    assert!(matches!(
        d.submit(request(9, 0, 1)),
        Err(DurableError::Poisoned)
    ));
    assert!(matches!(
        d.queue_rules(rules_text(1).into_bytes()),
        Err(DurableError::Poisoned)
    ));
    assert!(DurableError::Poisoned.to_string().contains("unusable"));
}

#[test]
fn errors_display_and_chain() {
    let e = DurableError::Io {
        what: "cannot write",
        source: std::io::Error::other("disk"),
    };
    assert!(e.to_string().contains("cannot write: disk"));
    assert!(std::error::Error::source(&e).is_some());
    for e in [
        DurableError::NoCheckpoint,
        DurableError::AlreadyInitialised,
        DurableError::Uninitialised,
        DurableError::RulesMissing { epoch_id: 2 },
        DurableError::Chain("x".into()),
        DurableError::Config("y".into()),
    ] {
        assert_ne!(e.to_string(), "");
        assert!(std::error::Error::source(&e).is_none());
    }
}
