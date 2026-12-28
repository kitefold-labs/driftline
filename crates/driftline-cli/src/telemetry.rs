//! The telemetry host of `serve`: the births and tape rows of the tick thread, kept on a
//! thread of their own (design doc sections 4.6 and 5.1).
//!
//! The tick thread takes no lock and never waits for telemetry. Each tick it feeds a fresh
//! [`TapeRecorder`] from the birth hook, calls `finish()` at the end of the tick, and hands
//! the tick's rows, owned copies of the hook records (with the genome of each new genotype)
//! and, on a census tick, the census rows to the telemetry thread through a bounded
//! channel with `try_send`. If the channel is full, or the thread has stopped, or a tape
//! call fails on either side, the thread that sees it sets `telemetry_lost`, sending stops
//! and every reader gets `unavailable`. The world keeps ticking. A partial tape is never
//! used, because a shadow on a partial tape gives a wrong comparison.
//!
//! The telemetry thread owns the [`DemographicTape`] (appended with `record`), the
//! [`Telemetry`] (genotype tree seeded from the founders, census and event log), and builds
//! two kinds of immutable snapshot:
//!
//! - the tape rows and the tick they cover, published through a `watch` (the same pattern
//!   as the `{tick, hash}` snapshot), which `RunShadowControl` reads;
//! - the sealed SQL store, built on demand when a request finds it older than
//!   `store_interval_ticks`, which `QueryPhylogenySql` queries.
//!
//! `GetGenomeByHash` asks this thread, which owns the only genome store: the tree.
//!
//! This recorder is the telemetry source for the health matrix of a later issue as well:
//! it reads the same tape and tree.
//!
//! shortcut: a tape snapshot is a full copy made at a fixed publish interval, switch to
//! chunked `Arc` segments when snapshot cost shows on long runs.
//! shortcut: the store is a full rebuild per interval, and building it stalls the thread
//! that drains the channel, so switch to an incremental store when rebuild time shows on
//! long runs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use driftline_core::{BirthRecord, Genome, GenotypeId, NewGenotype, SpeciesId, World};
use driftline_telemetry::{
    CensusRow, DemographicTape, GenotypeTree, QueryLimits, TapeError, TapeRecorder, TapeRow,
    Telemetry, TelemetryConfig, TelemetryStore, census,
};
use tokio::sync::{oneshot, watch};

/// How long the telemetry thread waits for a batch before it looks for requests again.
const POLL: Duration = Duration::from_millis(10);

/// Sizes and intervals of the telemetry host. All are placeholders until a deployment
/// measures them.
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    /// Batches the channel holds, one per tick: at 20 ticks/s the default is about 50 s of
    /// stall before telemetry is lost.
    pub(crate) channel_capacity: usize,
    /// Ticks between published tape snapshots.
    pub(crate) publish_interval: u64,
    /// A store older than this many ticks is rebuilt by the next query.
    pub(crate) store_interval_ticks: u64,
    /// Requests the telemetry thread may have waiting.
    pub(crate) request_capacity: usize,
    /// Limits of the sealed SQL store.
    pub(crate) limits: QueryLimits,
    /// Census and retention settings, and the tree's.
    pub(crate) config: TelemetryConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            channel_capacity: 1_024,
            publish_interval: 20,
            store_interval_ticks: 200,
            request_capacity: 64,
            limits: QueryLimits::default(),
            config: TelemetryConfig::default(),
        }
    }
}

/// One birth, copied out of the hook's borrow.
#[derive(Debug, Clone)]
pub(crate) struct OwnedBirth {
    tile: u16,
    parent: GenotypeId,
    parent_b: Option<GenotypeId>,
    child: GenotypeId,
    is_new: bool,
    born: Option<([u8; 32], Genome, SpeciesId)>,
    founded: Option<SpeciesId>,
}

impl OwnedBirth {
    fn of(record: &BirthRecord<'_>) -> Self {
        Self {
            tile: record.tile,
            parent: record.parent,
            parent_b: record.parent_b,
            child: record.child,
            is_new: record.is_new,
            born: record.born.map(|b| (*b.hash, b.genome.clone(), b.species)),
            founded: record.founded,
        }
    }

    fn fold(&self, tick: u64, tree: &mut GenotypeTree) {
        tree.on_birth(
            tick,
            &BirthRecord {
                tile: self.tile,
                parent: self.parent,
                parent_b: self.parent_b,
                child: self.child,
                is_new: self.is_new,
                born: self
                    .born
                    .as_ref()
                    .map(|(hash, genome, species)| NewGenotype {
                        hash,
                        genome,
                        species: *species,
                    }),
                founded: self.founded,
            },
        );
    }
}

/// What the tick thread hands over for one tick.
#[derive(Debug)]
pub(crate) struct Batch {
    pub(crate) tick: u64,
    /// The world's state hash after the tick.
    pub(crate) hash: [u8; 32],
    /// The tick's tape rows, from its recorder's `finish()`.
    pub(crate) rows: Vec<TapeRow>,
    pub(crate) births: Vec<OwnedBirth>,
    /// The census rows, on a census tick.
    pub(crate) census: Option<Vec<CensusRow>>,
}

impl Batch {
    /// A batch of `rows` for `tick` with no births and no census, for tests.
    #[cfg(test)]
    pub(crate) fn for_test(tick: u64, rows: Vec<TapeRow>) -> Self {
        Self {
            tick,
            hash: [7; 32],
            rows,
            births: Vec::new(),
            census: None,
        }
    }
}

/// An immutable copy of the tape and the tick it covers.
#[derive(Debug)]
pub(crate) struct TapeSnapshot {
    pub(crate) tick: u64,
    /// The live world's state hash at `tick`.
    pub(crate) hash: [u8; 32],
    pub(crate) rows: Vec<TapeRow>,
    /// Genotypes in the tree, which keeps every genotype of a run in which nothing dies.
    pub(crate) genotypes: u32,
}

/// Telemetry is not available: it was lost, or its thread is full or gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unavailable(pub(crate) &'static str);

/// A request to the telemetry thread, which owns the data.
enum Request {
    Genome {
        hash: [u8; 32],
        reply: oneshot::Sender<Option<Genome>>,
    },
    Store {
        reply: oneshot::Sender<Result<Arc<Mutex<TelemetryStore>>, String>>,
    },
}

/// The tick thread's end: sends batches without ever waiting.
pub(crate) struct Feed {
    sender: SyncSender<Batch>,
    lost: Arc<AtomicBool>,
    config: TelemetryConfig,
}

/// A channel for batches and the flag that says telemetry was lost.
pub(crate) fn pipe(
    capacity: usize,
    config: TelemetryConfig,
) -> (Feed, Receiver<Batch>, Arc<AtomicBool>) {
    let (sender, receiver) = mpsc::sync_channel(capacity);
    let lost = Arc::new(AtomicBool::new(false));
    let feed = Feed {
        sender,
        lost: Arc::clone(&lost),
        config,
    };
    (feed, receiver, lost)
}

impl Feed {
    /// Whether telemetry was lost.
    pub(crate) fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Gives up on telemetry: nothing more is sent, and readers get `unavailable`.
    pub(crate) fn mark_lost(&self) {
        self.lost.store(true, Ordering::SeqCst);
    }

    /// Hands over `batch`. A full channel or a stopped thread loses telemetry.
    pub(crate) fn send(&self, batch: Batch) {
        if self.lost() {
            return;
        }
        match self.sender.try_send(batch) {
            Ok(()) => {}
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => self.mark_lost(),
        }
    }

    /// Runs one tick of `world` and hands the telemetry thread what happened in it.
    /// Returns the state hash after the tick. Never waits on telemetry.
    pub(crate) fn tick(&self, world: &mut World) -> [u8; 32] {
        if self.lost() {
            world.step(1);
            return world.hash();
        }
        let mut recorder = TapeRecorder::new();
        let mut births = Vec::new();
        world.step_observed(1, &mut |tick, record| {
            recorder.observe(tick, record);
            births.push(OwnedBirth::of(record));
        });
        let hash = world.hash();
        let tick = world.state().tick;
        match recorder.finish() {
            Ok(tape) => {
                let census = self
                    .config
                    .samples_at(tick)
                    .then(|| census::sample(tick, &world.state().tiles));
                self.send(Batch {
                    tick,
                    hash,
                    rows: tape.rows().to_vec(),
                    births,
                    census,
                });
            }
            Err(_) => self.mark_lost(),
        }
        hash
    }
}

/// The handlers' end: reads published snapshots and asks the thread for the rest.
#[derive(Clone)]
pub(crate) struct Handle {
    tape: watch::Receiver<Arc<TapeSnapshot>>,
    requests: SyncSender<Request>,
    lost: Arc<AtomicBool>,
}

impl Handle {
    fn check(&self) -> Result<(), Unavailable> {
        if self.lost.load(Ordering::SeqCst) {
            Err(Unavailable(
                "telemetry was lost: the server could not keep up",
            ))
        } else {
            Ok(())
        }
    }

    fn ask(&self, request: Request) -> Result<(), Unavailable> {
        self.check()?;
        self.requests
            .try_send(request)
            .map_err(|_| Unavailable("telemetry is busy or stopped"))
    }

    /// The latest published tape.
    pub(crate) fn tape(&self) -> Result<Arc<TapeSnapshot>, Unavailable> {
        self.check()?;
        Ok(Arc::clone(&self.tape.borrow()))
    }

    /// The genome with this hash, if the tree holds it.
    pub(crate) async fn genome(&self, hash: [u8; 32]) -> Result<Option<Genome>, Unavailable> {
        let (reply, answer) = oneshot::channel();
        self.ask(Request::Genome { hash, reply })?;
        answer
            .await
            .map_err(|_| Unavailable("telemetry stopped before it answered"))
    }

    /// The sealed store, rebuilt first if it is older than the interval. The error is the
    /// store's own.
    pub(crate) async fn store(
        &self,
    ) -> Result<Result<Arc<Mutex<TelemetryStore>>, String>, Unavailable> {
        let (reply, answer) = oneshot::channel();
        self.ask(Request::Store { reply })?;
        answer
            .await
            .map_err(|_| Unavailable("telemetry stopped before it answered"))
    }
}

/// What the telemetry thread owns.
struct State {
    tape: DemographicTape,
    telemetry: Telemetry,
    settings: Settings,
    tick: u64,
    hash: [u8; 32],
    published: u64,
    store: Option<(u64, Arc<Mutex<TelemetryStore>>)>,
}

impl State {
    /// Appends one tick's rows to the tape and folds its births and census.
    ///
    /// # Errors
    /// [`TapeError`] if the rows do not come after what the tape holds.
    fn fold(&mut self, batch: Batch) -> Result<(), TapeError> {
        for row in &batch.rows {
            self.tape.record(row.tick, row.tile, row.tier, row.counts)?;
        }
        for birth in &batch.births {
            birth.fold(batch.tick, self.telemetry.tree_mut());
        }
        if let Some(rows) = batch.census {
            self.telemetry.fold_census(batch.tick, rows);
        }
        self.tick = batch.tick;
        self.hash = batch.hash;
        Ok(())
    }

    fn snapshot(&self) -> TapeSnapshot {
        TapeSnapshot {
            tick: self.tick,
            hash: self.hash,
            rows: self.tape.rows().to_vec(),
            genotypes: u32::try_from(self.telemetry.tree().nodes().count()).unwrap_or(u32::MAX),
        }
    }

    fn answer(&mut self, request: Request) {
        // A caller that gave up has dropped its end; there is nobody to tell.
        match request {
            Request::Genome { hash, reply } => {
                let _ = reply.send(self.telemetry.tree().genome_by_hash(&hash).cloned());
            }
            Request::Store { reply } => {
                let _ = reply.send(self.store());
            }
        }
    }

    fn store(&mut self) -> Result<Arc<Mutex<TelemetryStore>>, String> {
        if let Some((at, store)) = &self.store
            && self.tick.saturating_sub(*at) < self.settings.store_interval_ticks
        {
            return Ok(Arc::clone(store));
        }
        let built = TelemetryStore::build(&self.telemetry, self.settings.limits.clone())
            .map_err(|e| e.to_string())?;
        let store = Arc::new(Mutex::new(built));
        self.store = Some((self.tick, Arc::clone(&store)));
        Ok(store)
    }
}

/// Starts the telemetry thread for `telemetry`, which was seeded from the world at `tick`
/// with state hash `hash`. Returns the tick thread's feed and the handlers' handle.
///
/// # Errors
/// If the thread cannot be started.
pub(crate) fn start(
    telemetry: Telemetry,
    (tick, hash): (u64, [u8; 32]),
    settings: Settings,
) -> std::io::Result<(Feed, Handle)> {
    let (feed, batches, lost) = pipe(settings.channel_capacity, settings.config.clone());
    let (request_tx, requests) = mpsc::sync_channel(settings.request_capacity);
    let (publish, tape) = watch::channel(Arc::new(TapeSnapshot {
        tick,
        hash,
        rows: Vec::new(),
        genotypes: 0,
    }));
    let mut state = State {
        tape: DemographicTape::new(),
        telemetry,
        settings,
        tick,
        hash,
        published: tick,
        store: None,
    };
    publish.send_replace(Arc::new(state.snapshot()));
    let flag = Arc::clone(&lost);
    std::thread::Builder::new()
        .name("telemetry".into())
        .spawn(move || {
            // Dropped when the thread ends, however it ends: later requests find the
            // channel closed and answer unavailable.
            let _requests = &requests;
            loop {
                while let Ok(request) = requests.try_recv() {
                    state.answer(request);
                }
                match batches.recv_timeout(POLL) {
                    Ok(batch) if !flag.load(Ordering::SeqCst) => {
                        let tick = batch.tick;
                        if state.fold(batch).is_err() {
                            flag.store(true, Ordering::SeqCst);
                        } else if tick - state.published >= state.settings.publish_interval {
                            state.published = tick;
                            publish.send_replace(Arc::new(state.snapshot()));
                        }
                    }
                    Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })?;
    Ok((
        feed,
        Handle {
            tape,
            requests: request_tx,
            lost,
        },
    ))
}

#[cfg(test)]
mod tests;
