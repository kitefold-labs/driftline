//! Crash recovery (design doc section 4.5).
//!
//! `recover` takes the newest checkpoint that restores and is not newer than the last hash
//! record, replays forward through every record, verifying each against the chain, and
//! returns a [`Durable`] at the last Macro Tick boundary the chain log has. The ticks after
//! it, up to wherever the process died, are run again by the caller, with the logged
//! perturbations that had not yet taken effect. A mismatch anywhere is a hard error.

use std::path::Path;

use driftline_core::replay::{Limits, ReplayInput, replay, verify_chain};
use driftline_core::{
    Epoch, EpochStart, EventDigest, HashRecord, Observer, Perturbation, WorldState,
};

use crate::durable::{Config, Durable, DurableError, Entry, io_err, limits, stored_rules};
use crate::log::{LogFile, scan};
use crate::store::Store;
use crate::wal::Wal;

/// What a recovery found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recovery {
    /// A torn tail was cut from the perturbation log.
    pub torn_wal: bool,
    /// A torn tail was cut from the chain log.
    pub torn_chain: bool,
    /// Newer checkpoints that could not be restored and were passed over.
    pub skipped_checkpoints: u32,
    /// The tick of the checkpoint the replay started from.
    pub from_checkpoint: u64,
    /// The tick the run resumes at.
    pub tick: u64,
    /// The engine build in the epoch's stamp is not `cfg.engine_git_sha`. The epoch goes on
    /// under its old stamp, so the caller should warn.
    pub engine_changed: bool,
}

/// One epoch and its hash records.
struct EpochLog {
    epoch: Epoch,
    records: Vec<HashRecord>,
}

impl EpochLog {
    /// The tick of the last Macro Tick boundary this epoch has.
    fn last_tick(&self) -> u64 {
        self.records
            .last()
            .map_or(self.epoch.start_tick, |r| r.tick)
    }
}

/// Splits the chain log into epochs, checking that it is well formed.
fn parse_chain(records: &[Vec<u8>]) -> Result<Vec<EpochLog>, DurableError> {
    let chain = |what: &str| DurableError::Chain(what.to_owned());
    let mut epochs: Vec<EpochLog> = Vec::new();
    for payload in records {
        match Entry::from_bytes(payload).map_err(|e| DurableError::Chain(e.to_string()))? {
            Entry::Epoch(epoch) => {
                let expected = epochs.last().map(|l| (l.epoch.epoch_id + 1, l.last_tick()));
                if expected.unwrap_or((0, 0)) != (epoch.epoch_id, epoch.start_tick) {
                    return Err(chain("an epoch record is out of order"));
                }
                epochs.push(EpochLog {
                    epoch,
                    records: Vec::new(),
                });
            }
            Entry::Hash(record) => {
                let last = epochs
                    .last_mut()
                    .ok_or_else(|| chain("it starts with a hash record"))?;
                if last.last_tick().checked_add(last.epoch.macro_tick) != Some(record.tick) {
                    return Err(chain("hash records are not a Macro Tick apart"));
                }
                last.records.push(record);
            }
        }
    }
    if epochs.is_empty() {
        return Err(DurableError::Uninitialised);
    }
    Ok(epochs)
}

/// The newest checkpoint that restores and is not past `resume`, with its tick and how
/// many newer ones were passed over.
fn newest_checkpoint(
    store: &Store,
    resume: u64,
    limits: &Limits,
) -> Result<(u64, Vec<u8>, u32), DurableError> {
    let mut ticks = store
        .checkpoint_ticks()
        .map_err(io_err("cannot list the checkpoints"))?;
    ticks.retain(|t| *t <= resume);
    let mut skipped = 0;
    while let Some(tick) = ticks.pop() {
        let usable = store.read_checkpoint(tick).ok().filter(|bytes| {
            WorldState::restore(bytes, limits.max_bytes, limits.max_tiles, limits.capacity)
                .is_ok_and(|state| state.tick == tick)
        });
        if let Some(bytes) = usable {
            return Ok((tick, bytes, skipped));
        }
        skipped += 1;
    }
    Err(DurableError::NoCheckpoint)
}

/// Resumes the run in `dir`. Only `cfg.checkpoint_every`, the engine build and the limits
/// are used from `cfg`; the Macro Tick length comes from the data.
///
/// `observer` gets every event of the replayed part again, including each epoch start, so
/// a caller that already saw those events before the crash passes `&mut ()`.
///
/// # Errors
/// [`DurableError::Uninitialised`] if `dir` holds no run, [`DurableError::NoCheckpoint`] if
/// no checkpoint restores, [`DurableError::RulesMissing`] or a [`DurableError::Replay`]
/// with `RulesMismatch` for stored rules that are gone or altered, and
/// [`DurableError::Replay`] with `Diverged` for any state, root or event that disagrees
/// with the chain. None of these is recoverable by retrying.
///
/// # Panics
/// If a restored tile has pending births, which a checkpoint never has.
pub fn recover(
    dir: &Path,
    cfg: Config,
    observer: &mut impl Observer,
) -> Result<(Durable, Recovery), DurableError> {
    let store = Store::new(dir);
    let found = scan(&store.chain_path()).map_err(DurableError::Log)?;
    let epochs = parse_chain(&found.records)?;
    let (wal, entries, torn_wal) = Wal::open(&store.wal_path()).map_err(DurableError::Wal)?;

    let first_rules = stored_rules(&store, &epochs[0].epoch)?.1;
    let limits = limits(&cfg, &first_rules)?;
    let last = epochs.last().expect("there is an epoch");
    let resume = last.last_tick();

    let (from_checkpoint, checkpoint, skipped) = newest_checkpoint(&store, resume, &limits)?;

    // Replay the epoch the checkpoint is in, then every later one from its start.
    let at = epochs
        .iter()
        .rposition(|l| l.epoch.start_tick <= from_checkpoint)
        .ok_or(DurableError::NoCheckpoint)?;
    let (rules_bytes, _) = stored_rules(&store, &epochs[at].epoch)?;
    let replayed = replay(
        &ReplayInput {
            checkpoint: &checkpoint,
            epoch: &epochs[at].epoch,
            rules: &rules_bytes,
            wal: &entries,
            chain: &epochs[at].records,
            to_tick: u64::MAX,
            limits,
        },
        observer,
    )
    .map_err(DurableError::Replay)?;
    let (mut world, mut root) = (replayed.world, replayed.root);
    for log in &epochs[at + 1..] {
        let (_, rules) = stored_rules(&store, &log.epoch)?;
        world.set_rules(&rules);
        if world.hash() != log.epoch.initial_state_hash {
            return Err(DurableError::Replay(
                driftline_core::replay::ReplayError::StartState {
                    tick: log.epoch.start_tick,
                },
            ));
        }
        observer.epoch(EpochStart {
            tick: log.epoch.start_tick,
            epoch_id: log.epoch.epoch_id,
        });
        root = verify_chain(
            &mut world,
            &log.epoch,
            log.epoch.initial_state_hash,
            &log.records,
            &entries,
            observer,
        )
        .map_err(DurableError::Replay)?;
    }
    debug_assert_eq!(world.state().tick, resume);

    let mut pending: Vec<Perturbation> = entries
        .iter()
        .filter(|p| p.apply_tick > resume)
        .copied()
        .collect();
    pending.sort_unstable_by_key(Perturbation::key);
    let engine_changed = cfg.engine_git_sha != last.epoch.engine_git_sha;
    let chain = LogFile::open(&store.chain_path(), found.valid_len)
        .map_err(io_err("cannot open the chain log"))?;
    Ok((
        Durable {
            store,
            cfg,
            world,
            epoch: last.epoch.clone(),
            wal,
            chain,
            prev_root: root,
            pending,
            digest: EventDigest::new(),
            queued_rules: None,
            poisoned: false,
        },
        Recovery {
            torn_wal,
            torn_chain: found.torn,
            skipped_checkpoints: skipped,
            from_checkpoint,
            tick: resume,
            engine_changed,
        },
    ))
}

/// What [`replay_dir`] verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Replayed {
    /// The last tick checked.
    pub tick: u64,
    /// The chained root there.
    pub root: [u8; 32],
    /// Epochs replayed.
    pub epochs: u64,
    /// Macro Ticks checked against the chain.
    pub macro_ticks: u64,
}

/// Verifies the run in `dir` without changing it: each epoch is replayed from the
/// checkpoint at its start, under its own stored rules, and every Macro Tick up to
/// `to_tick` (all of them if `None`) is compared with the hash chain and the events
/// digest. `observer` gets every event, with one epoch start per epoch.
///
/// # Errors
/// As [`recover()`], except for an epoch's start checkpoint: [`DurableError::NoCheckpoint`]
/// if it is missing, [`DurableError::Io`] if it cannot be read, and
/// [`DurableError::Replay`] with `Restore` if it does not restore.
pub fn replay_dir(
    dir: &Path,
    cfg: &Config,
    to_tick: Option<u64>,
    observer: &mut impl Observer,
) -> Result<Replayed, DurableError> {
    let store = Store::new(dir);
    let found = scan(&store.chain_path()).map_err(DurableError::Log)?;
    let epochs = parse_chain(&found.records)?;
    let (wal, _) = Wal::read(&store.wal_path()).map_err(DurableError::Wal)?;
    let limits = limits(cfg, &stored_rules(&store, &epochs[0].epoch)?.1)?;
    let to_tick = to_tick.unwrap_or(u64::MAX);
    let mut done = Replayed {
        tick: 0,
        root: epochs[0].epoch.initial_state_hash,
        epochs: 0,
        macro_ticks: 0,
    };
    for log in epochs.iter().filter(|l| l.epoch.start_tick <= to_tick) {
        let (rules, _) = stored_rules(&store, &log.epoch)?;
        let checkpoint =
            store
                .read_checkpoint(log.epoch.start_tick)
                .map_err(|e| match e.kind() {
                    std::io::ErrorKind::NotFound => DurableError::NoCheckpoint,
                    _ => io_err("cannot read a checkpoint")(e),
                })?;
        let replayed = replay(
            &ReplayInput {
                checkpoint: &checkpoint,
                epoch: &log.epoch,
                rules: &rules,
                wal: &wal,
                chain: &log.records,
                to_tick,
                limits,
            },
            observer,
        )
        .map_err(DurableError::Replay)?;
        let ticks = replayed.world.state().tick - log.epoch.start_tick;
        done.macro_ticks += ticks / log.epoch.macro_tick;
        done.tick = replayed.world.state().tick;
        done.root = replayed.root;
        done.epochs += 1;
    }
    Ok(done)
}
