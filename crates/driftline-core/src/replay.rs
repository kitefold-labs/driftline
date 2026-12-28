//! `DeterministicReplay` (design doc section 4.5): restores a checkpoint, steps with the
//! logged perturbations, and checks every Macro Tick against the hash chain and the events
//! digest. Pure: it works on byte slices and does no I/O.

use std::fmt;

use crate::canon::CanonError;
use crate::chain::{HashRecord, chain_root, rules_hash};
use crate::epoch::Epoch;
use crate::observe::{EpochStart, EventDigest, Observer, Recording};
use crate::perturbation::{Perturbation, PerturbationError};
use crate::rules::{Rules, RulesError};
use crate::world::{World, WorldState};

/// Bounds on what a checkpoint may make the restore allocate; see [`WorldState::restore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Most bytes a checkpoint may decompress to.
    pub max_bytes: u64,
    /// Most tiles a state may have.
    pub max_tiles: u32,
    /// Organism capacity of each tile; the one the saved world had.
    pub capacity: u32,
}

/// Where a replay first disagreed with the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Divergence {
    /// A tile hash differs.
    Tile {
        /// The Macro Tick.
        tick: u64,
        /// The first tile that differs.
        tile: u32,
    },
    /// The tiles match but the counters or the genotype table, which hold the species, do
    /// not.
    Global {
        /// The Macro Tick.
        tick: u64,
    },
    /// The state matches but the chained root does not.
    Root {
        /// The Macro Tick.
        tick: u64,
    },
    /// The events digest differs.
    EventDigest {
        /// The Macro Tick.
        tick: u64,
    },
}

/// Why a replay or a recovery failed.
#[derive(Debug)]
pub enum ReplayError {
    /// The rules bytes do not hash to the epoch's `rules_toml_hash`.
    RulesMismatch,
    /// The rules bytes are not valid rules.
    RulesInvalid(String),
    /// The checkpoint could not be restored.
    Restore(CanonError),
    /// The checkpoint's state is not the one the chain starts from: it is not the epoch's
    /// initial state, or it is not the state the log has for its tick.
    StartState {
        /// The checkpoint's tick.
        tick: u64,
    },
    /// The checkpoint is not inside the epoch.
    OutsideEpoch {
        /// The checkpoint's tick.
        tick: u64,
    },
    /// The perturbation log has a gap or a repeat.
    WalSequence {
        /// The `seq` that should be next.
        expected: u64,
        /// The `seq` found.
        found: u64,
    },
    /// The chain records do not follow each other a Macro Tick apart.
    ChainTicks {
        /// The tick that should be next.
        expected: u64,
        /// The tick found.
        found: u64,
    },
    /// The run disagreed with the log.
    Diverged(Divergence),
    /// A logged perturbation could not be applied.
    Perturbation(PerturbationError),
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RulesMismatch => write!(f, "the rules do not match the epoch's rules hash"),
            Self::RulesInvalid(e) => write!(f, "the epoch's rules are invalid: {e}"),
            Self::Restore(e) => write!(f, "cannot restore the checkpoint: {e}"),
            Self::StartState { tick } => {
                write!(f, "the checkpoint at tick {tick} does not match the log")
            }
            Self::OutsideEpoch { tick } => write!(f, "tick {tick} is outside the epoch"),
            Self::WalSequence { expected, found } => {
                write!(
                    f,
                    "perturbation log: expected seq {expected}, found {found}"
                )
            }
            Self::ChainTicks { expected, found } => {
                write!(f, "hash chain: expected tick {expected}, found {found}")
            }
            Self::Diverged(Divergence::Tile { tick, tile }) => {
                write!(f, "tile {tile} differs from the hash chain at tick {tick}")
            }
            Self::Diverged(Divergence::Global { tick }) => {
                write!(
                    f,
                    "genotype table or counters differ from the hash chain at tick {tick}"
                )
            }
            Self::Diverged(Divergence::Root { tick }) => {
                write!(f, "chained root differs from the hash chain at tick {tick}")
            }
            Self::Diverged(Divergence::EventDigest { tick }) => {
                write!(f, "events differ from the hash chain at tick {tick}")
            }
            Self::Perturbation(e) => write!(f, "cannot apply a logged perturbation: {e}"),
        }
    }
}

impl std::error::Error for ReplayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Restore(e) => Some(e),
            Self::Perturbation(e) => Some(e),
            _ => None,
        }
    }
}

/// Parses an epoch's rules after checking them against its `rules_toml_hash`.
///
/// # Errors
/// [`ReplayError::RulesMismatch`] or [`ReplayError::RulesInvalid`].
pub fn epoch_rules(epoch: &Epoch, bytes: &[u8]) -> Result<Rules, ReplayError> {
    if rules_hash(bytes) != epoch.rules_toml_hash {
        return Err(ReplayError::RulesMismatch);
    }
    std::str::from_utf8(bytes)
        .map_err(|e| ReplayError::RulesInvalid(e.to_string()))?
        .parse()
        .map_err(|e: RulesError| ReplayError::RulesInvalid(e.to_string()))
}

/// Checks that the log's `seq` values count up from 0 without a gap.
///
/// # Errors
/// [`ReplayError::WalSequence`] at the first entry that breaks the count.
pub fn check_wal(wal: &[Perturbation]) -> Result<(), ReplayError> {
    for (expected, p) in (0_u64..).zip(wal) {
        if p.seq != expected {
            return Err(ReplayError::WalSequence {
                expected,
                found: p.seq,
            });
        }
    }
    Ok(())
}

/// Steps `world`, which is at a Macro Tick boundary of `epoch` with the chained root
/// `prev_root`, through `records`, and compares each Macro Tick with its record. `wal` is
/// the whole perturbation log: the entries that fall in the range are applied. Every
/// event goes to `observer` as well as into the digest. Returns the last root.
///
/// # Errors
/// [`ReplayError::ChainTicks`] if the records are not consecutive Macro Ticks,
/// [`ReplayError::Perturbation`] if a logged perturbation cannot be applied, and
/// [`ReplayError::Diverged`] at the first tile, root or events digest that differs.
///
/// # Panics
/// As [`World::step_with`] does.
pub fn verify_chain(
    world: &mut World,
    epoch: &Epoch,
    mut prev_root: [u8; 32],
    records: &[HashRecord],
    wal: &[Perturbation],
    observer: &mut impl Observer,
) -> Result<[u8; 32], ReplayError> {
    let Some(last) = records.last() else {
        return Ok(prev_root);
    };
    let from = world.state().tick;
    let mut due: Vec<Perturbation> = wal
        .iter()
        .filter(|p| p.apply_tick > from && p.apply_tick <= last.tick)
        .copied()
        .collect();
    due.sort_unstable_by_key(Perturbation::key);
    let mut digest = EventDigest::new();
    for record in records {
        let tick = world.state().tick;
        let expected = tick + epoch.macro_tick;
        if record.tick != expected {
            return Err(ReplayError::ChainTicks {
                expected,
                found: record.tick,
            });
        }
        let window = due.partition_point(|p| p.apply_tick <= record.tick);
        world
            .step_with(
                epoch.macro_tick,
                &due[..window],
                &mut Recording {
                    digest: &mut digest,
                    inner: observer,
                },
            )
            .map_err(ReplayError::Perturbation)?;
        due.drain(..window);
        compare(world.state(), &prev_root, &mut digest, record)?;
        prev_root = record.root;
    }
    Ok(prev_root)
}

/// Compares the state at a Macro Tick with its record: tiles, then the rest of the state,
/// then the root, then the events.
fn compare(
    state: &WorldState,
    prev_root: &[u8; 32],
    digest: &mut EventDigest,
    record: &HashRecord,
) -> Result<(), ReplayError> {
    let tick = state.tick;
    let tiles = state.tile_hashes();
    if let Some(tile) = first_difference(&tiles, &record.tile_hashes) {
        return Err(ReplayError::Diverged(Divergence::Tile { tick, tile }));
    }
    let global = state.global_hash();
    if global != record.global_hash {
        return Err(ReplayError::Diverged(Divergence::Global { tick }));
    }
    if chain_root(prev_root, tick, &global, &tiles) != record.root {
        return Err(ReplayError::Diverged(Divergence::Root { tick }));
    }
    if digest.take() != record.events_digest {
        return Err(ReplayError::Diverged(Divergence::EventDigest { tick }));
    }
    Ok(())
}

/// The index of the first element where the slices differ, or where the shorter ends.
fn first_difference(a: &[[u8; 32]], b: &[[u8; 32]]) -> Option<u32> {
    if a == b {
        return None;
    }
    let at = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    Some(u32::try_from(at).unwrap_or(u32::MAX))
}

/// Everything a replay reads.
#[derive(Debug, Clone, Copy)]
pub struct ReplayInput<'a> {
    /// A checkpoint at a Macro Tick boundary inside the epoch.
    pub checkpoint: &'a [u8],
    /// The epoch's stamp.
    pub epoch: &'a Epoch,
    /// The epoch's raw rules bytes.
    pub rules: &'a [u8],
    /// The whole perturbation log, in `seq` order.
    pub wal: &'a [Perturbation],
    /// The epoch's hash records, from its first Macro Tick on.
    pub chain: &'a [HashRecord],
    /// Replay up to the last record at or before this tick.
    pub to_tick: u64,
    /// Bounds for the restore.
    pub limits: Limits,
}

/// What a finished replay leaves.
#[derive(Debug)]
pub struct Replayed {
    /// The world at the last tick checked.
    pub world: World,
    /// The chained root there.
    pub root: [u8; 32],
}

/// Restores the checkpoint, checks it against the log, and replays forward to
/// `input.to_tick`, comparing each Macro Tick as [`verify_chain`] does. The observer gets
/// the epoch start once, with the epoch's `start_tick`, then every birth and perturbation.
///
/// # Errors
/// Any [`ReplayError`]: rules that do not match, a checkpoint that does not restore or
/// does not match the log, a perturbation log with a gap, and the first divergence.
pub fn replay(
    input: &ReplayInput<'_>,
    observer: &mut impl Observer,
) -> Result<Replayed, ReplayError> {
    let ReplayInput {
        checkpoint,
        epoch,
        rules,
        wal,
        chain,
        to_tick,
        limits,
    } = *input;
    let rules = epoch_rules(epoch, rules)?;
    check_wal(wal)?;
    let state = WorldState::restore(
        checkpoint,
        limits.max_bytes,
        limits.max_tiles,
        limits.capacity,
    )
    .map_err(ReplayError::Restore)?;
    let tick = state.tick;
    if tick < epoch.start_tick {
        return Err(ReplayError::OutsideEpoch { tick });
    }
    let prev_root = if tick == epoch.start_tick {
        if state.state_hash() != epoch.initial_state_hash {
            return Err(ReplayError::StartState { tick });
        }
        epoch.initial_state_hash
    } else {
        let anchor = chain
            .iter()
            .find(|r| r.tick == tick)
            .ok_or(ReplayError::StartState { tick })?;
        if state.tile_hashes() != anchor.tile_hashes || state.global_hash() != anchor.global_hash {
            return Err(ReplayError::StartState { tick });
        }
        anchor.root
    };
    let mut world = World::from_state(state, &rules);
    observer.epoch(EpochStart {
        tick: epoch.start_tick,
        epoch_id: epoch.epoch_id,
    });
    let records: Vec<HashRecord> = chain
        .iter()
        .filter(|r| r.tick > tick && r.tick <= to_tick)
        .cloned()
        .collect();
    let root = verify_chain(&mut world, epoch, prev_root, &records, wal, observer)?;
    Ok(Replayed { world, root })
}
