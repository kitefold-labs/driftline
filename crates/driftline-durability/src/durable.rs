//! `Durable`: runs a `World` so that it can be killed at any point and resumed with a
//! matching hash chain (design doc section 4.5).
//!
//! What is written, and in which order:
//!
//! - **A perturbation** is appended to the log and flushed before it is scheduled, so it
//!   cannot take effect unless it is on disk.
//! - **At each Macro Tick boundary** the checkpoint, when one is due, is renamed into place
//!   first, then the hash record that names the tick is appended and flushed. A boundary
//!   the chain log does not have is stepped again after a crash.
//! - **A rules change** is queued and applied only at a boundary: the new rules are stored,
//!   the checkpoint is written, the old epoch's last hash record is appended, and then the
//!   new epoch's record, which chains from the state hash at that tick.

use std::fmt;
use std::io;
use std::path::Path;

use driftline_core::canon::{CanonError, Reader};
use driftline_core::micro::Element;
use driftline_core::observe::Recording;
use driftline_core::replay::{Limits, ReplayError, epoch_rules};
use driftline_core::rules::Rules;
use driftline_core::{
    Epoch, EpochStart, EventDigest, HashRecord, MACRO_TICK, Observer, Perturbation,
    PerturbationError, PerturbationKind, World, WorldError,
};

use crate::log::{LogError, LogFile, scan};
use crate::store::Store;
use crate::wal::{Wal, WalError};

/// Default checkpoint interval, in Macro Ticks.
pub const CHECKPOINT_EVERY: u64 = 6;

/// How a [`Durable`] runs.
#[derive(Debug, Clone)]
pub struct Config {
    /// Macro Tick length in ticks. A new data directory stores it in its first epoch; an
    /// existing one keeps the length it has.
    pub macro_tick: u64,
    /// A checkpoint is written every this many Macro Ticks, and at each epoch start.
    pub checkpoint_every: u64,
    /// The engine build, stored in each new epoch's stamp.
    pub engine_git_sha: String,
    /// Most bytes a checkpoint may decompress to.
    pub max_bytes: u64,
    /// Most tiles a world may have.
    pub max_tiles: u32,
}

impl Config {
    /// The defaults: [`MACRO_TICK`], a checkpoint every [`CHECKPOINT_EVERY`] Macro Ticks,
    /// 1 GiB of decompressed state and 4096 tiles.
    #[must_use]
    pub fn new(engine_git_sha: &str) -> Self {
        Self {
            macro_tick: MACRO_TICK,
            checkpoint_every: CHECKPOINT_EVERY,
            engine_git_sha: engine_git_sha.to_owned(),
            max_bytes: 1 << 30,
            max_tiles: 4096,
        }
    }

    fn validate(&self) -> Result<(), DurableError> {
        if self.macro_tick == 0 || self.checkpoint_every == 0 {
            return Err(DurableError::Config(
                "the Macro Tick length and the checkpoint interval must be at least 1".into(),
            ));
        }
        Ok(())
    }
}

/// Why a durable run, a replay or a recovery failed.
#[derive(Debug)]
pub enum DurableError {
    /// A file operation failed.
    Io {
        /// What was being done.
        what: &'static str,
        /// The error.
        source: io::Error,
    },
    /// The chain log is corrupt before its tail.
    Log(LogError),
    /// The perturbation log is unusable.
    Wal(WalError),
    /// A perturbation was refused.
    Perturbation(PerturbationError),
    /// A replay disagreed with the logs.
    Replay(ReplayError),
    /// The rules are not valid.
    Rules(String),
    /// The rules of an epoch are not in the data directory.
    RulesMissing {
        /// The epoch.
        epoch_id: u64,
    },
    /// The world could not be built.
    World(WorldError),
    /// The chain log is not a well-formed sequence of epochs and hash records.
    Chain(String),
    /// No checkpoint is usable.
    NoCheckpoint,
    /// The directory already holds a run.
    AlreadyInitialised,
    /// The directory holds no run.
    Uninitialised,
    /// An earlier error left the run unusable; recover from the directory.
    Poisoned,
    /// A setting is out of range.
    Config(String),
}

impl fmt::Display for DurableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { what, source } => write!(f, "{what}: {source}"),
            Self::Log(e) => write!(f, "chain log: {e}"),
            Self::Wal(e) => write!(f, "{e}"),
            Self::Perturbation(e) => write!(f, "{e}"),
            Self::Replay(e) => write!(f, "{e}"),
            Self::Rules(e) => write!(f, "invalid rules: {e}"),
            Self::RulesMissing { epoch_id } => {
                write!(f, "the stored rules of epoch {epoch_id} are missing")
            }
            Self::World(e) => write!(f, "{e}"),
            Self::Chain(e) => write!(f, "chain log: {e}"),
            Self::NoCheckpoint => write!(f, "no usable checkpoint"),
            Self::AlreadyInitialised => write!(f, "the data directory already holds a run"),
            Self::Uninitialised => write!(f, "the data directory holds no run"),
            Self::Poisoned => write!(f, "an earlier error left the run unusable"),
            Self::Config(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for DurableError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Log(e) => Some(e),
            Self::Wal(e) => Some(e),
            Self::Perturbation(e) => Some(e),
            Self::Replay(e) => Some(e),
            Self::World(e) => Some(e),
            _ => None,
        }
    }
}

pub(crate) fn io_err(what: &'static str) -> impl FnOnce(io::Error) -> DurableError {
    move |source| DurableError::Io { what, source }
}

/// The world a new run builds: [`World::new`]'s arguments.
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    /// The seed.
    pub seed: u64,
    /// Tiles.
    pub tiles: u16,
    /// Founders per tile.
    pub organisms: u32,
}

/// A perturbation as a client asks for it, with the tick the server chose.
#[derive(Debug, Clone, Copy)]
pub struct Request {
    /// The tick it takes effect in; must be after the current tick.
    pub apply_tick: u64,
    /// The kind's wire number.
    pub kind: u32,
    /// The tile.
    pub tile: u16,
    /// Patch cell column.
    pub x: u32,
    /// Patch cell row.
    pub y: u32,
    /// The element added.
    pub element: Element,
    /// The amount, as raw `Fx` bits.
    pub amount: i32,
}

/// One record of the chain log.
pub(crate) enum Entry {
    Epoch(Epoch),
    Hash(HashRecord),
}

impl Entry {
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Self::Epoch(epoch) => {
                out.push(0);
                epoch.encode(&mut out);
            }
            Self::Hash(record) => {
                out.push(1);
                record.encode(&mut out);
            }
        }
        out
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, CanonError> {
        let mut r = Reader::new(bytes);
        let entry = match r.u8()? {
            0 => Self::Epoch(Epoch::decode(&mut r)?),
            1 => Self::Hash(HashRecord::decode(&mut r)?),
            _ => return Err(CanonError::Magic),
        };
        r.finish()?;
        Ok(entry)
    }
}

/// A world run so that it survives a kill.
#[derive(Debug)]
pub struct Durable {
    pub(crate) store: Store,
    pub(crate) cfg: Config,
    pub(crate) world: World,
    pub(crate) epoch: Epoch,
    pub(crate) wal: Wal,
    pub(crate) chain: LogFile,
    pub(crate) prev_root: [u8; 32],
    /// Perturbations that are logged and not yet applied, in `(apply_tick, tile, seq)` order.
    pub(crate) pending: Vec<Perturbation>,
    pub(crate) digest: EventDigest,
    pub(crate) queued_rules: Option<(Vec<u8>, Rules)>,
    pub(crate) poisoned: bool,
}

/// Tile capacity a world built under `rules` has, which a restore must be given again.
pub(crate) fn capacity_of(rules: &Rules) -> Result<u32, DurableError> {
    u32::try_from(rules.limits.max_organisms_per_tile)
        .map_err(|_| DurableError::Rules("limits.max_organisms_per_tile is too large".into()))
}

pub(crate) fn parse_rules(bytes: &[u8]) -> Result<Rules, DurableError> {
    std::str::from_utf8(bytes)
        .map_err(|e| DurableError::Rules(e.to_string()))?
        .parse()
        .map_err(|e: driftline_core::rules::RulesError| DurableError::Rules(e.to_string()))
}

impl Durable {
    /// Starts a run in `dir`: builds the world, stores the rules, writes the checkpoint of
    /// tick 0 and the first epoch's record. `observer` gets the epoch start.
    ///
    /// # Errors
    /// [`DurableError::AlreadyInitialised`] if `dir` already holds a run, and the other
    /// variants for bad rules, a world that cannot be built, or a failed write.
    pub fn create(
        dir: &Path,
        rules_bytes: &[u8],
        shape: Shape,
        cfg: Config,
        observer: &mut impl Observer,
    ) -> Result<Self, DurableError> {
        cfg.validate()?;
        let rules = parse_rules(rules_bytes)?;
        let store = Store::new(dir);
        std::fs::create_dir_all(dir).map_err(io_err("cannot create the data directory"))?;
        // A log with only a torn record is what a crash during `create` leaves; start over.
        let held = |path: &Path| scan(path).map(|s| !s.records.is_empty());
        if held(&store.chain_path()).map_err(DurableError::Log)?
            || held(&store.wal_path()).map_err(DurableError::Log)?
        {
            return Err(DurableError::AlreadyInitialised);
        }
        let world = World::new(shape.seed, &rules, shape.tiles, shape.organisms)
            .map_err(DurableError::World)?;
        let epoch = Epoch::new(
            0,
            &cfg.engine_git_sha,
            rules_bytes,
            world.state(),
            cfg.macro_tick,
        );
        store
            .write_rules(rules_bytes)
            .map_err(io_err("cannot store the rules"))?;
        store
            .write_checkpoint(0, &world.state().checkpoint())
            .map_err(io_err("cannot write the checkpoint"))?;
        let mut chain =
            LogFile::open(&store.chain_path(), 0).map_err(io_err("cannot open the chain log"))?;
        chain
            .append(&Entry::Epoch(epoch.clone()).to_bytes())
            .map_err(io_err("cannot write the chain log"))?;
        let (wal, _, _) = Wal::open(&store.wal_path()).map_err(DurableError::Wal)?;
        observer.epoch(EpochStart {
            tick: 0,
            epoch_id: 0,
        });
        Ok(Self {
            prev_root: epoch.initial_state_hash,
            store,
            cfg,
            world,
            epoch,
            wal,
            chain,
            pending: Vec::new(),
            digest: EventDigest::new(),
            queued_rules: None,
            poisoned: false,
        })
    }

    /// The world, between ticks.
    #[must_use]
    pub fn world(&self) -> &World {
        &self.world
    }

    /// The tick the world is at.
    #[must_use]
    pub fn tick(&self) -> u64 {
        self.world.state().tick
    }

    /// The chained root of the last Macro Tick; the epoch's initial state hash before the
    /// first one.
    #[must_use]
    pub fn root(&self) -> [u8; 32] {
        self.prev_root
    }

    /// The current epoch.
    #[must_use]
    pub fn epoch(&self) -> &Epoch {
        &self.epoch
    }

    /// The data directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        self.store.dir()
    }

    /// Perturbations that are logged and not yet applied.
    #[must_use]
    pub fn pending(&self) -> &[Perturbation] {
        &self.pending
    }

    fn live(&self) -> Result<(), DurableError> {
        if self.poisoned {
            Err(DurableError::Poisoned)
        } else {
            Ok(())
        }
    }

    /// Logs a perturbation and schedules it. The log entry is flushed to disk before the
    /// perturbation can be applied.
    ///
    /// # Errors
    /// [`DurableError::Perturbation`] if the kind is unknown, the apply tick is not after
    /// the current tick, or the target does not exist or would overflow once every pending
    /// amount for that cell is added; nothing is logged then. [`DurableError::Wal`] if the
    /// log cannot be written; the run is then [`DurableError::Poisoned`].
    pub fn submit(&mut self, request: Request) -> Result<Perturbation, DurableError> {
        self.live()?;
        let tick = self.tick();
        if request.apply_tick <= tick {
            return Err(DurableError::Perturbation(PerturbationError::NotInFuture {
                apply_tick: request.apply_tick,
                tick,
            }));
        }
        let p = Perturbation {
            seq: self.wal.next_seq(),
            apply_tick: request.apply_tick,
            kind: PerturbationKind::from_number(request.kind)
                .map_err(DurableError::Perturbation)?,
            tile: request.tile,
            x: request.x,
            y: request.y,
            element: request.element,
            amount: driftline_core::Fx::from_raw(request.amount),
        };
        let tiles = &self.world.state().tiles;
        p.check_target(u32::try_from(tiles.len()).unwrap_or(u32::MAX))
            .map_err(DurableError::Perturbation)?;
        let tile = tiles
            .get(driftline_core::index::idx(u32::from(p.tile)))
            .ok_or(DurableError::Perturbation(
                PerturbationError::TileOutOfRange { tile: p.tile },
            ))?;
        // Each pending amount for this cell will be added too, so they must all fit together.
        let queued = self
            .pending
            .iter()
            .filter(|q| (q.tile, q.x, q.y, q.element) == (p.tile, p.x, p.y, p.element))
            .try_fold(p.amount, |sum, q| sum.checked_add(q.amount))
            .ok_or(DurableError::Perturbation(PerturbationError::PoolOverflow))?;
        Perturbation {
            amount: queued,
            ..p
        }
        .check_fits(tile)
        .map_err(DurableError::Perturbation)?;
        if let Err(e) = self.wal.append(&p) {
            // A failed write can leave half a record at the end of the log, and a later
            // record after it would make that corruption instead of a torn tail.
            self.poisoned = true;
            return Err(DurableError::Wal(e));
        }
        let at = self.pending.partition_point(|q| q.key() < p.key());
        self.pending.insert(at, p);
        Ok(p)
    }

    /// Queues a rules change. It takes effect at the next Macro Tick boundary, where it
    /// starts a new epoch. A second call before then replaces the first. A change queued
    /// and not yet applied is lost if the process dies.
    ///
    /// # Errors
    /// [`DurableError::Rules`] if the bytes are not valid rules.
    pub fn queue_rules(&mut self, rules_bytes: Vec<u8>) -> Result<(), DurableError> {
        self.live()?;
        let rules = parse_rules(&rules_bytes)?;
        self.queued_rules = Some((rules_bytes, rules));
        Ok(())
    }

    /// Runs `ticks` ticks, writing a hash record at every Macro Tick boundary and a
    /// checkpoint where one is due. `observer` gets every birth and applied perturbation,
    /// and the start of each epoch that begins.
    ///
    /// # Errors
    /// A failed write, or a perturbation that cannot be applied. The run is then
    /// [`DurableError::Poisoned`]; recover it from the directory.
    pub fn run(&mut self, ticks: u64, observer: &mut impl Observer) -> Result<(), DurableError> {
        self.live()?;
        let mut left = ticks;
        while left > 0 {
            let tick = self.tick();
            let macro_tick = self.epoch.macro_tick;
            let n = left.min(macro_tick - tick % macro_tick);
            let end = tick + n;
            let window = self.pending.partition_point(|p| p.apply_tick <= end);
            let stepped = self.world.step_with(
                n,
                &self.pending[..window],
                &mut Recording {
                    digest: &mut self.digest,
                    inner: &mut *observer,
                },
            );
            if let Err(e) = stepped {
                self.poisoned = true;
                return Err(DurableError::Perturbation(e));
            }
            self.pending.drain(..window);
            left -= n;
            if end.is_multiple_of(macro_tick) {
                self.boundary(observer)
                    .inspect_err(|_| self.poisoned = true)?;
            }
        }
        Ok(())
    }

    /// Everything that happens at a Macro Tick boundary; see the module docs.
    fn boundary(&mut self, observer: &mut impl Observer) -> Result<(), DurableError> {
        let state = self.world.state();
        let tick = state.tick;
        let record = HashRecord::new(state, &self.prev_root, &mut self.digest);
        let change = self.queued_rules.take();
        if let Some((bytes, _)) = &change {
            self.store
                .write_rules(bytes)
                .map_err(io_err("cannot store the rules"))?;
        }
        let due = (tick / self.epoch.macro_tick).is_multiple_of(self.cfg.checkpoint_every);
        if due || change.is_some() {
            self.store
                .write_checkpoint(tick, &state.checkpoint())
                .map_err(io_err("cannot write the checkpoint"))?;
        }
        self.chain
            .append(&Entry::Hash(record.clone()).to_bytes())
            .map_err(io_err("cannot write the chain log"))?;
        self.prev_root = record.root;
        if let Some((bytes, rules)) = change {
            self.world.set_rules(&rules);
            let epoch = Epoch::new(
                self.epoch.epoch_id + 1,
                &self.cfg.engine_git_sha,
                &bytes,
                self.world.state(),
                self.epoch.macro_tick,
            );
            self.chain
                .append(&Entry::Epoch(epoch.clone()).to_bytes())
                .map_err(io_err("cannot write the chain log"))?;
            self.prev_root = epoch.initial_state_hash;
            observer.epoch(EpochStart {
                tick,
                epoch_id: epoch.epoch_id,
            });
            self.epoch = epoch;
        }
        Ok(())
    }
}

/// Limits for restoring the checkpoints of a run whose first epoch has `rules`.
pub(crate) fn limits(cfg: &Config, rules: &Rules) -> Result<Limits, DurableError> {
    Ok(Limits {
        max_bytes: cfg.max_bytes,
        max_tiles: cfg.max_tiles,
        capacity: capacity_of(rules)?,
    })
}

/// The stored rules of `epoch`, checked against its hash.
pub(crate) fn stored_rules(store: &Store, epoch: &Epoch) -> Result<(Vec<u8>, Rules), DurableError> {
    let bytes = store
        .read_rules(&epoch.rules_toml_hash)
        .map_err(io_err("cannot read the stored rules"))?
        .ok_or(DurableError::RulesMissing {
            epoch_id: epoch.epoch_id,
        })?;
    let rules = epoch_rules(epoch, &bytes).map_err(DurableError::Replay)?;
    Ok((bytes, rules))
}
