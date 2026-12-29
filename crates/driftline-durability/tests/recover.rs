//! Crash recovery: a run that is dropped at any point resumes with a matching chain, and
//! anything that does not match is an error.

mod common;

use std::path::Path;

use common::{Events, TAU_DEFAULT, TAU_SMALL, cfg, clean, create, request, rules_text};
use driftline_core::canon::Reader;
use driftline_core::replay::{Divergence, ReplayError};
use driftline_core::{EpochStart, HashRecord};
use driftline_durability::log::{LogFile, scan};
use driftline_durability::store::Store;
use driftline_durability::{Config, DurableError, Request, recover, replay_dir};

const END: u64 = 12;

fn rewrite_chain(dir: &Path, edit: impl FnOnce(&mut Vec<Vec<u8>>)) {
    let path = Store::new(dir).chain_path();
    let mut records = scan(&path).expect("reads").records;
    edit(&mut records);
    std::fs::remove_file(&path).expect("removes");
    let mut log = LogFile::open(&path, 0).expect("opens");
    for record in &records {
        log.append(record).expect("appends");
    }
}

fn plan() -> [Request; 2] {
    [request(3, 1, 400), request(9, 0, 250)]
}

/// Kills the run after `k` ticks (by dropping it: everything it wrote is already on disk),
/// recovers, runs to `END` and returns the final state hash and chained root.
fn kill_and_resume(tau: i64, k: u64) -> ([u8; 32], [u8; 32]) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut d = create(dir.path(), tau, 2);
    for p in plan() {
        d.submit(p).expect("submits");
    }
    d.run(k, &mut ()).expect("runs");
    drop(d);
    let (mut d, found) = recover(dir.path(), cfg(2), &mut ()).expect("recovers");
    assert_eq!(found.tick, k / 2 * 2, "resumes at the last boundary");
    d.run(END - d.tick(), &mut ()).expect("runs on");
    (d.world().hash(), d.root())
}

#[test]
fn a_killed_run_resumes_with_the_chain_of_an_uninterrupted_one_at_every_point() {
    for tau in [TAU_DEFAULT, TAU_SMALL] {
        let dir = tempfile::tempdir().expect("temp dir");
        let expected = clean(dir.path(), tau, END, &plan(), None);
        for k in 0..=END {
            assert_eq!(
                kill_and_resume(tau, k),
                expected,
                "tau {tau}, killed at tick {k}"
            );
        }
    }
}

#[test]
fn small_tau_changes_the_chain_so_the_tau_cases_prove_something() {
    let (a, b) = (
        tempfile::tempdir().expect("temp dir"),
        tempfile::tempdir().expect("temp dir"),
    );
    assert_ne!(
        clean(a.path(), TAU_SMALL, END, &[], None).1,
        clean(b.path(), TAU_DEFAULT, END, &[], None).1
    );
}

/// The script with a rules change: 4 ticks, a queued change, then `END` ticks in all.
fn changing(dir: &Path, from: i64, to: i64, kill_at: Option<u64>) -> ([u8; 32], [u8; 32]) {
    let mut d = create(dir, from, 100);
    d.submit(request(5, 1, 300)).expect("submits");
    d.run(4, &mut ()).expect("runs");
    d.queue_rules(rules_text(to).into_bytes()).expect("queues");
    let Some(k) = kill_at else {
        d.run(END - 4, &mut ()).expect("runs");
        return (d.world().hash(), d.root());
    };
    d.run(k - 4, &mut ()).expect("runs");
    drop(d);
    let (mut d, _) = recover(dir, cfg(100), &mut ()).expect("recovers");
    d.run(END - d.tick(), &mut ()).expect("runs on");
    (d.world().hash(), d.root())
}

#[test]
fn a_kill_after_a_rules_change_resumes_in_the_new_epoch_with_the_same_chain() {
    for (from, to) in [(TAU_SMALL, TAU_DEFAULT), (TAU_DEFAULT, TAU_SMALL)] {
        let expected = changing(
            tempfile::tempdir().expect("temp dir").path(),
            from,
            to,
            None,
        );
        // The change applies at tick 6. Kill before it (the queued change is lost with the
        // process, so the resumed run has none), right at it, and after it.
        for k in [7, 8, 9, 11] {
            let dir = tempfile::tempdir().expect("temp dir");
            assert_eq!(
                changing(dir.path(), from, to, Some(k)),
                expected,
                "{from}->{to} at {k}"
            );
        }
    }
}

#[test]
fn recovery_replays_across_epochs_from_the_first_checkpoint() {
    // Checkpoints only at tick 0 and at the epoch start, so a recovery from tick 0 must
    // cross the boundary and run the second epoch with its own rules.
    let dir = tempfile::tempdir().expect("temp dir");
    let expected = changing(dir.path(), TAU_SMALL, TAU_DEFAULT, None);
    let store = Store::new(dir.path());
    std::fs::remove_file(
        dir.path()
            .join("checkpoints")
            .join(format!("{:020}.ckpt", 6)),
    )
    .expect("removes");
    assert_eq!(store.checkpoint_ticks().expect("lists"), [0]);
    let mut events = Events::default();
    let (mut d, found) = recover(dir.path(), cfg(100), &mut events).expect("recovers");
    assert_eq!((found.from_checkpoint, found.tick), (0, END));
    assert_eq!(
        events.epochs,
        [
            EpochStart {
                tick: 0,
                epoch_id: 0
            },
            EpochStart {
                tick: 6,
                epoch_id: 1
            }
        ]
    );
    assert_eq!(events.perturbations.len(), 1);
    assert_eq!(d.epoch().epoch_id, 1);
    assert_eq!((d.world().hash(), d.root()), expected);
    d.run(2, &mut ()).expect("runs on");
}

#[test]
fn recovery_from_the_epoch_start_checkpoint_matches_too() {
    let dir = tempfile::tempdir().expect("temp dir");
    let expected = changing(dir.path(), TAU_SMALL, TAU_DEFAULT, None);
    let (d, found) = recover(dir.path(), cfg(100), &mut ()).expect("recovers");
    assert_eq!(found.from_checkpoint, 6);
    assert_eq!((d.world().hash(), d.root()), expected);
}

#[test]
fn a_logged_perturbation_that_had_not_taken_effect_is_applied_after_recovery() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut d = create(dir.path(), TAU_DEFAULT, 2);
    d.submit(request(9, 1, 777)).expect("submits");
    d.run(3, &mut ()).expect("runs");
    drop(d);
    let (mut d, _) = recover(dir.path(), cfg(2), &mut ()).expect("recovers");
    assert_eq!(d.pending().len(), 1);
    let mut events = Events::default();
    d.run(8, &mut events).expect("runs on");
    assert_eq!(events.perturbations.len(), 1);
    assert_eq!(events.perturbations[0].tick, 9);
    // A new submission continues the sequence.
    let p = d.submit(request(20, 0, 1)).expect("submits");
    assert_eq!(p.seq, 1);
}

#[test]
fn a_corrupt_newest_checkpoint_falls_back_to_an_older_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    let expected = clean(dir.path(), TAU_SMALL, END, &plan(), None);
    let path = |tick: u64| {
        dir.path()
            .join("checkpoints")
            .join(format!("{tick:020}.ckpt"))
    };
    // A checkpoint every second Macro Tick: 0, 4, 8, 12.
    let mut bytes = std::fs::read(path(12)).expect("reads");
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xff;
    std::fs::write(path(12), bytes).expect("writes");
    std::fs::write(path(10), b"").expect("writes");
    std::fs::remove_file(path(8)).expect("removes");
    let (d, found) = recover(dir.path(), cfg(2), &mut ()).expect("recovers");
    assert_eq!((found.skipped_checkpoints, found.from_checkpoint), (2, 4));
    assert_eq!((d.world().hash(), d.root()), expected);
}

#[test]
fn a_leftover_temporary_file_and_a_checkpoint_the_chain_never_named_are_ignored() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut d = create(dir.path(), TAU_SMALL, 1);
    d.run(6, &mut ()).expect("runs");
    drop(d);
    // A crash between the temporary write and the rename.
    let ckpts = dir.path().join("checkpoints");
    std::fs::write(ckpts.join(format!("{:020}.ckpt.tmp", 8)), b"half").expect("writes");
    // A crash between the rename and the chain record: the checkpoint of tick 8 exists,
    // the record of tick 8 does not.
    let other = tempfile::tempdir().expect("temp dir");
    let mut ahead = create(other.path(), TAU_SMALL, 1);
    ahead.run(8, &mut ()).expect("runs");
    std::fs::copy(
        other
            .path()
            .join("checkpoints")
            .join(format!("{:020}.ckpt", 8)),
        ckpts.join(format!("{:020}.ckpt", 8)),
    )
    .expect("copies");
    let (mut d, found) = recover(dir.path(), cfg(1), &mut ()).expect("recovers");
    assert_eq!((found.tick, found.from_checkpoint), (6, 6));
    d.run(END - 6, &mut ()).expect("runs on");
    let expected = clean(
        tempfile::tempdir().expect("temp dir").path(),
        TAU_SMALL,
        END,
        &[],
        None,
    );
    assert_eq!((d.world().hash(), d.root()), expected);
}

#[test]
fn a_torn_chain_log_tail_is_cut_and_the_run_resumes_from_the_previous_boundary() {
    let dir = tempfile::tempdir().expect("temp dir");
    let expected = clean(dir.path(), TAU_SMALL, END, &[], None);
    let path = Store::new(dir.path()).chain_path();
    let size = std::fs::metadata(&path).expect("stat").len();
    for cut in [1, 20, 100] {
        let work = tempfile::tempdir().expect("temp dir");
        clean(work.path(), TAU_SMALL, END, &[], None);
        let log = Store::new(work.path()).chain_path();
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&log)
            .expect("opens");
        file.set_len(size - cut).expect("cuts");
        drop(file);
        let (mut d, found) = recover(work.path(), cfg(2), &mut ()).expect("recovers");
        assert!(found.torn_chain, "cut {cut}");
        assert_eq!(found.tick, END - 2);
        d.run(2, &mut ()).expect("runs on");
        assert_eq!((d.world().hash(), d.root()), expected);
    }
}

#[test]
fn a_torn_perturbation_log_tail_is_cut_and_that_perturbation_was_never_acknowledged() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut d = create(dir.path(), TAU_SMALL, 2);
    d.submit(request(9, 0, 5)).expect("submits");
    d.submit(request(10, 0, 5)).expect("submits");
    d.run(2, &mut ()).expect("runs");
    drop(d);
    let wal = Store::new(dir.path()).wal_path();
    let size = std::fs::metadata(&wal).expect("stat").len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&wal)
        .expect("opens")
        .set_len(size - 1)
        .expect("cuts");
    let (d, found) = recover(dir.path(), cfg(2), &mut ()).expect("recovers");
    assert!(found.torn_wal && !found.torn_chain);
    assert_eq!(d.pending().len(), 1);
}

fn finished_run(dir: &Path, every: u64) {
    let mut d = create(dir, TAU_SMALL, every);
    d.submit(request(3, 1, 400)).expect("submits");
    d.run(8, &mut ()).expect("runs");
}

#[test]
fn a_chain_entry_that_does_not_match_the_replay_is_a_hard_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    finished_run(dir.path(), 100);
    // The checkpoint of tick 0 is the only one, so the whole chain is replayed. Alter a
    // tile hash, with a valid checksum, in the record of tick 4.
    rewrite_chain(dir.path(), |records| {
        let mut record = HashRecord::decode(&mut Reader::new(&records[2][1..])).expect("hash");
        assert_eq!(record.tick, 4);
        record.tile_hashes[1][0] ^= 1;
        records[2].truncate(1);
        record.encode(&mut records[2]);
    });
    let err = recover(dir.path(), cfg(100), &mut ()).expect_err("mismatch");
    assert!(
        matches!(
            err,
            DurableError::Replay(ReplayError::Diverged(Divergence::Tile { tick: 4, tile: 1 }))
        ),
        "{err}"
    );
    assert!(err.to_string().contains("tile 1"));
    assert!(std::error::Error::source(&err).is_some());
}

#[test]
fn an_altered_perturbation_log_is_a_hard_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    finished_run(dir.path(), 100);
    let wal = Store::new(dir.path()).wal_path();
    let mut records = scan(&wal).expect("reads").records;
    // The amount is the last four bytes of the payload.
    let last = records[0].len() - 1;
    records[0][last] ^= 1;
    std::fs::remove_file(&wal).expect("removes");
    let mut log = LogFile::open(&wal, 0).expect("opens");
    log.append(&records[0]).expect("appends");
    let err = recover(dir.path(), cfg(100), &mut ()).expect_err("mismatch");
    assert!(
        matches!(err, DurableError::Replay(ReplayError::Diverged(_))),
        "{err}"
    );
}

#[test]
fn missing_or_altered_stored_rules_are_a_hard_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    finished_run(dir.path(), 2);
    let rules = std::fs::read_dir(dir.path().join("rules"))
        .expect("lists")
        .next()
        .expect("one file")
        .expect("entry")
        .path();
    let original = std::fs::read(&rules).expect("reads");

    std::fs::write(&rules, rules_text(TAU_DEFAULT)).expect("writes");
    let err = recover(dir.path(), cfg(2), &mut ()).expect_err("altered");
    assert!(
        matches!(err, DurableError::Replay(ReplayError::RulesMismatch)),
        "{err}"
    );

    std::fs::remove_file(&rules).expect("removes");
    let err = recover(dir.path(), cfg(2), &mut ()).expect_err("missing");
    assert!(
        matches!(err, DurableError::RulesMissing { epoch_id: 0 }),
        "{err}"
    );

    std::fs::write(&rules, original).expect("restores");
    recover(dir.path(), cfg(2), &mut ()).expect("recovers again");
}

#[test]
fn a_directory_without_a_usable_run_is_an_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert!(matches!(
        recover(dir.path(), cfg(2), &mut ()),
        Err(DurableError::Uninitialised)
    ));

    finished_run(dir.path(), 2);
    for tick in (0..=8).step_by(4) {
        std::fs::remove_file(
            dir.path()
                .join("checkpoints")
                .join(format!("{tick:020}.ckpt")),
        )
        .expect("removes");
    }
    assert!(matches!(
        recover(dir.path(), cfg(2), &mut ()),
        Err(DurableError::NoCheckpoint)
    ));
}

#[test]
fn a_chain_log_that_is_not_epochs_and_hash_records_in_order_is_an_error() {
    let broken = |edit: fn(&mut Vec<Vec<u8>>)| {
        let dir = tempfile::tempdir().expect("temp dir");
        finished_run(dir.path(), 2);
        rewrite_chain(dir.path(), edit);
        recover(dir.path(), cfg(2), &mut ())
    };
    // A hash record first.
    assert!(matches!(
        broken(|r| {
            r.remove(0);
        }),
        Err(DurableError::Chain(_))
    ));
    // A gap between hash records.
    assert!(matches!(
        broken(|r| {
            r.remove(2);
        }),
        Err(DurableError::Chain(_))
    ));
    // A second epoch that starts nowhere.
    assert!(matches!(
        broken(|r| {
            let first = r[0].clone();
            r.push(first);
        }),
        Err(DurableError::Chain(_))
    ));
    // Junk: an unknown tag, and bytes after a record.
    assert!(matches!(
        broken(|r| r[1][0] = 9),
        Err(DurableError::Chain(_))
    ));
    assert!(matches!(
        broken(|r| r[1].push(0)),
        Err(DurableError::Chain(_))
    ));
    // Corruption before the tail.
    let dir = tempfile::tempdir().expect("temp dir");
    finished_run(dir.path(), 2);
    let path = Store::new(dir.path()).chain_path();
    let mut bytes = std::fs::read(&path).expect("reads");
    bytes[6] ^= 1;
    std::fs::write(&path, bytes).expect("writes");
    assert!(matches!(
        recover(dir.path(), cfg(2), &mut ()),
        Err(DurableError::Log(_))
    ));
}

#[test]
fn recovery_reports_what_it_found() {
    let dir = tempfile::tempdir().expect("temp dir");
    finished_run(dir.path(), 2);
    let (d, found) = recover(dir.path(), cfg(2), &mut ()).expect("recovers");
    assert_eq!(
        (
            found.torn_wal,
            found.torn_chain,
            found.skipped_checkpoints,
            found.from_checkpoint,
            found.tick
        ),
        (false, false, 0, 8, 8)
    );
    assert_eq!(d.tick(), 8);
}

#[test]
fn recovery_says_when_the_engine_build_is_not_the_epochs() {
    let dir = tempfile::tempdir().expect("temp dir");
    finished_run(dir.path(), 2);
    let (_, found) = recover(dir.path(), cfg(2), &mut ()).expect("recovers");
    assert!(!found.engine_changed);
    let rebuilt = Config {
        engine_git_sha: "other-sha".into(),
        ..cfg(2)
    };
    let (mut d, found) = recover(dir.path(), rebuilt.clone(), &mut ()).expect("recovers");
    assert!(found.engine_changed);
    assert_eq!(d.epoch().engine_git_sha, "test-sha");
    // A new epoch is stamped with the new build, so there is nothing left to report.
    d.queue_rules(rules_text(TAU_SMALL).into_bytes())
        .expect("queues");
    d.run(2, &mut ()).expect("runs");
    drop(d);
    let (_, found) = recover(dir.path(), rebuilt, &mut ()).expect("recovers");
    assert!(!found.engine_changed);
}

#[test]
fn replay_dir_verifies_every_epoch_without_changing_the_files() {
    let dir = tempfile::tempdir().expect("temp dir");
    changing(dir.path(), TAU_SMALL, TAU_DEFAULT, None);
    let chain = Store::new(dir.path()).chain_path();
    // A torn tail is reported by `recover`, which cuts it; `replay_dir` leaves it alone.
    let size = std::fs::metadata(&chain).expect("stat").len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&chain)
        .expect("opens")
        .set_len(size - 1)
        .expect("cuts");
    let mut events = Events::default();
    let done = replay_dir(dir.path(), &cfg(100), None, &mut events).expect("verifies");
    assert_eq!((done.tick, done.epochs, done.macro_ticks), (END - 2, 2, 5));
    assert_eq!(
        events.epochs,
        [
            EpochStart {
                tick: 0,
                epoch_id: 0
            },
            EpochStart {
                tick: 6,
                epoch_id: 1
            }
        ]
    );
    assert_eq!(std::fs::metadata(&chain).expect("stat").len(), size - 1);
    // Up to a tick inside the first epoch, only that epoch is replayed.
    let done = replay_dir(dir.path(), &cfg(100), Some(5), &mut ()).expect("verifies");
    assert_eq!((done.tick, done.epochs, done.macro_ticks), (4, 1, 2));
}

#[test]
fn replay_dir_reports_a_tampered_log_and_an_unusable_start_checkpoint() {
    let dir = tempfile::tempdir().expect("temp dir");
    finished_run(dir.path(), 100);
    rewrite_chain(dir.path(), |records| {
        let mut record = HashRecord::decode(&mut Reader::new(&records[3][1..])).expect("hash");
        record.events_digest[0] ^= 1;
        records[3].truncate(1);
        record.encode(&mut records[3]);
    });
    let err = replay_dir(dir.path(), &cfg(100), None, &mut ()).expect_err("mismatch");
    assert!(
        matches!(
            err,
            DurableError::Replay(ReplayError::Diverged(Divergence::EventDigest { tick: 6 }))
        ),
        "{err}"
    );
    let checkpoint = dir
        .path()
        .join("checkpoints")
        .join(format!("{:020}.ckpt", 0));
    std::fs::write(&checkpoint, b"junk").expect("writes");
    assert!(matches!(
        replay_dir(dir.path(), &cfg(100), None, &mut ()),
        Err(DurableError::Replay(ReplayError::Restore(_)))
    ));
    std::fs::remove_file(&checkpoint).expect("removes");
    assert!(matches!(
        replay_dir(dir.path(), &cfg(100), None, &mut ()),
        Err(DurableError::NoCheckpoint)
    ));
    // A directory in its place exists but cannot be read as a file.
    std::fs::create_dir(&checkpoint).expect("creates");
    assert!(matches!(
        replay_dir(dir.path(), &cfg(100), None, &mut ()),
        Err(DurableError::Io { .. })
    ));
    let empty = tempfile::tempdir().expect("temp dir");
    assert!(matches!(
        replay_dir(empty.path(), &cfg(100), None, &mut ()),
        Err(DurableError::Uninitialised)
    ));
}
