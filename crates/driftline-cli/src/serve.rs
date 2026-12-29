//! `driftline-cli serve`: hosts a seeded world and serves the three Driftline services
//! and the standard gRPC health service from one `ConnectRPC` port (design doc section 5.1).
//!
//! The rule that keeps a slow client from delaying a tick: the tick thread owns the
//! `World` and has no lock, `.await` or blocking send in common with the network tasks.
//! After each tick it overwrites the latest `{tick, hash}` in a `tokio::sync::watch`
//! channel, which never waits for a reader. Network tasks read only that snapshot and
//! never touch the `World`. A stream added later must read from a bounded
//! `tokio::sync::broadcast` channel, where a lagging receiver loses messages instead of
//! making the sender wait.

mod health;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use connectrpc::{ConnectError, RequestContext, Response, Router, ServiceRequest};
use connectrpc::{Server, ServiceResult, ServiceStream, server::BoundServer};
use driftline_core::World;
use driftline_core::rules::Rules;
use driftline_proto::v1::{
    CreateCheckpointRequest, CreateCheckpointResponse, EXPERIMENT_SERVICE_SERVICE_NAME,
    ExperimentService, ExperimentServiceExt, ForkSandboxRequest, ForkSandboxResponse,
    GetGenomeByHashRequest, GetGenomeByHashResponse, GetHealthMatrixRequest,
    GetHealthMatrixResponse, GetOrganismRequest, GetOrganismResponse, GetStateHashRequest,
    GetStateHashResponse, OBSERVATION_SERVICE_SERVICE_NAME, ObservationService,
    ObservationServiceExt, QueryPhylogenySqlRequest, QueryPhylogenySqlResponse,
    QueuePerturbationRequest, QueuePerturbationResponse, RunHeadlessSweepRequest,
    RunHeadlessSweepResponse, RunShadowControlRequest, RunShadowControlResponse, SqlRow,
    StepTicksRequest, StepTicksResponse, StreamMacroSummaryRequest, StreamMacroSummaryResponse,
    StreamTileDeltasRequest, StreamTileDeltasResponse, WORLD_CONTROL_SERVICE_SERVICE_NAME,
    WorldControlService, WorldControlServiceExt,
};
use driftline_telemetry::metrics::RunParams;
use driftline_telemetry::{QueryError, Telemetry};
use tokio::sync::{oneshot, watch};

use crate::shadow::{CompareError, compare_runs};
use crate::telemetry::{self, Handle, Unavailable};

/// `--listen` when it is not given: loopback only, so a bare `serve` is not exposed.
pub(crate) const DEFAULT_LISTEN: &str = "127.0.0.1:8650";
/// The world's pace (design doc section 8: 10 to 30 ticks/s for the canonical world).
// shortcut: one fixed pace, and a tick slower than its interval runs the next one at once
// instead of skipping; add a `--tick-rate` option when a deployment needs another pace.
const TICKS_PER_SECOND: u32 = 20;

/// What the network tasks may see of the world: the last tick and its state hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Snapshot {
    tick: u64,
    hash: [u8; 32],
}

impl Snapshot {
    fn of(world: &World) -> Self {
        Self {
            tick: world.state().tick,
            hash: world.hash(),
        }
    }
}

/// Publishes `snapshot`, replacing any earlier one a reader has not looked at. Never
/// waits. Returns false once every reader is gone, which is the tick thread's cue to stop.
fn publish(latest: &watch::Sender<Snapshot>, snapshot: Snapshot) -> bool {
    latest.send(snapshot).is_ok()
}

/// Runs `step` once per `interval` and publishes what it returns, until nobody reads.
/// Runs on its own thread, so it must not touch the async runtime.
fn tick_loop(
    latest: &watch::Sender<Snapshot>,
    interval: Duration,
    mut step: impl FnMut() -> Snapshot,
) {
    let mut next = Instant::now();
    loop {
        // Never behind the clock, so a stall is not followed by a burst of missed ticks.
        next = (next + interval).max(Instant::now());
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        if !publish(latest, step()) {
            return;
        }
    }
}

/// What the telemetry-backed handlers need: the telemetry thread's handle, and the world's
/// seed, rules and shape, from which a shadow builds a world of its own.
pub(crate) struct Host {
    pub(crate) handle: Handle,
    pub(crate) rules: Rules,
    pub(crate) seed: u64,
    pub(crate) shape: (u16, u32),
    /// The health benchmark, started by the first `GetHealthMatrix` call.
    pub(crate) health: Arc<health::HealthJob>,
}

/// The handlers of all three services. Methods that later work will fill in answer
/// `unimplemented`.
struct Handlers {
    latest: watch::Receiver<Snapshot>,
    host: Option<Arc<Host>>,
}

fn unavailable(Unavailable(why): Unavailable) -> ConnectError {
    ConnectError::unavailable(why)
}

impl Handlers {
    /// The telemetry host, or `unavailable` for a server built without one.
    fn host(&self) -> Result<&Arc<Host>, ConnectError> {
        self.host
            .as_ref()
            .ok_or_else(|| ConnectError::unavailable("this server has no telemetry"))
    }
}

// The allows below: `refining_impl_trait` because the traits return `impl Encodable<R>`, and the
// handlers return the owned response `R` (the form the connectrpc docs show), and
// `unused_async_trait_impl` because the traits want a future even where nothing is awaited.

/// An RPC that is declared in the schema and not built yet.
macro_rules! not_built {
    ($method:ident, $request:ty, $response:ty) => {
        async fn $method(
            &self,
            _ctx: RequestContext,
            _request: ServiceRequest<'_, $request>,
        ) -> ServiceResult<$response> {
            Err(ConnectError::unimplemented(concat!(
                stringify!($method),
                " is not implemented yet"
            )))
        }
    };
    (stream $method:ident, $request:ty, $response:ty) => {
        async fn $method(
            &self,
            _ctx: RequestContext,
            _request: ServiceRequest<'_, $request>,
        ) -> ServiceResult<ServiceStream<$response>> {
            Err(ConnectError::unimplemented(concat!(
                stringify!($method),
                " is not implemented yet"
            )))
        }
    };
}

#[allow(refining_impl_trait, clippy::unused_async_trait_impl)]
impl ObservationService for Handlers {
    not_built!(stream stream_tile_deltas, StreamTileDeltasRequest, StreamTileDeltasResponse);
    not_built!(stream stream_macro_summary, StreamMacroSummaryRequest, StreamMacroSummaryResponse);
    not_built!(get_organism, GetOrganismRequest, GetOrganismResponse);

    /// The genome's canonical encoding, answered by the telemetry thread from the
    /// genotype tree. `not_found` for a hash the tree never held or has folded away.
    async fn get_genome_by_hash(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, GetGenomeByHashRequest>,
    ) -> ServiceResult<GetGenomeByHashResponse> {
        let hash: [u8; 32] = <[u8; 32]>::try_from(request.hash)
            .map_err(|_| ConnectError::invalid_argument("hash must be 32 bytes"))?;
        let host = self.host()?;
        let genome = host.handle.genome(hash).await.map_err(unavailable)?;
        let genome = genome.ok_or_else(|| ConnectError::not_found("no genome has that hash"))?;
        Response::ok(GetGenomeByHashResponse {
            genome: genome.encode(),
            ..Default::default()
        })
    }

    async fn get_state_hash(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetStateHashRequest>,
    ) -> ServiceResult<GetStateHashResponse> {
        // Copied out at once: a `Ref` held across an await would make the tick thread's
        // next publish wait for this task.
        let Snapshot { tick, hash } = *self.latest.borrow();
        Response::ok(GetStateHashResponse {
            tick,
            hash: hash.to_vec(),
            ..Default::default()
        })
    }
}

#[allow(refining_impl_trait, clippy::unused_async_trait_impl)]
impl WorldControlService for Handlers {
    not_built!(
        queue_perturbation,
        QueuePerturbationRequest,
        QueuePerturbationResponse
    );
    not_built!(
        create_checkpoint,
        CreateCheckpointRequest,
        CreateCheckpointResponse
    );
    not_built!(fork_sandbox, ForkSandboxRequest, ForkSandboxResponse);
    not_built!(step_ticks, StepTicksRequest, StepTicksResponse);
}

#[allow(refining_impl_trait, clippy::unused_async_trait_impl)]
impl ExperimentService for Handlers {
    not_built!(
        run_headless_sweep,
        RunHeadlessSweepRequest,
        RunHeadlessSweepResponse
    );

    /// Replays the latest published tape on a world of its own, with selection removed, on
    /// a worker thread, and compares the two tapes. A mismatch or a failure is an error
    /// status; a response means the shadow matched.
    async fn run_shadow_control(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, RunShadowControlRequest>,
    ) -> ServiceResult<RunShadowControlResponse> {
        let (seed, ticks) = (request.seed, request.ticks);
        let host = Arc::clone(self.host()?);
        if seed != host.seed {
            return Err(ConnectError::invalid_argument(format!(
                "this server hosts seed {}, not {seed}",
                host.seed
            )));
        }
        let snapshot = host.handle.tape().map_err(unavailable)?;
        if ticks > snapshot.tick {
            return Err(ConnectError::invalid_argument(format!(
                "ticks {ticks} is past the latest published tick {}",
                snapshot.tick
            )));
        }
        let to_tick = if ticks == 0 { snapshot.tick } else { ticks };
        let compared = tokio::task::spawn_blocking(move || {
            let end = snapshot.rows.partition_point(|r| r.tick <= to_tick);
            let (tiles, organisms) = host.shape;
            let rows = &snapshot.rows[..end];
            compare_runs(host.seed, &host.rules, tiles, organisms, rows, to_tick).map(|c| {
                // The live hash and genotype count are known only at the tick the snapshot covers.
                let latest = to_tick == snapshot.tick;
                let live = latest.then_some(snapshot.hash);
                (c, live, if latest { snapshot.genotypes } else { 0 })
            })
        })
        .await
        .map_err(|e| ConnectError::internal(format!("the shadow run stopped: {e}")))?;
        let (comparison, live, live_genotypes) = compared.map_err(|e| match e {
            CompareError::Shadow(e @ driftline_core::ShadowError::Unsupported(_)) => {
                ConnectError::failed_precondition(e.to_string())
            }
            e => ConnectError::internal(e.to_string()),
        })?;
        if let Some(mismatch) = comparison.mismatch {
            return Err(ConnectError::failed_precondition(format!(
                "the shadow differs from the live run: {mismatch}"
            )));
        }
        Response::ok(RunShadowControlResponse {
            matches: true,
            tick: to_tick,
            live_hash: live.map_or_else(Vec::new, |h| h.to_vec()),
            shadow_hash: comparison.outcome.hash.to_vec(),
            live_genotypes,
            shadow_genotypes: comparison.outcome.genotypes,
            ..Default::default()
        })
    }

    /// One read-only `SELECT` over the sealed store, on a blocking worker: never the tick
    /// thread or a network task. The store enforces the row, time and memory limits.
    async fn query_phylogeny_sql(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, QueryPhylogenySqlRequest>,
    ) -> ServiceResult<QueryPhylogenySqlResponse> {
        let sql = request.sql.to_owned();
        let host = self.host()?;
        let store = host
            .handle
            .store()
            .await
            .map_err(unavailable)?
            .map_err(|e| ConnectError::internal(format!("cannot build the store: {e}")))?;
        let result = tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| ConnectError::internal("the store is poisoned"))?;
            store.query(&sql).map_err(|e| match e {
                QueryError::NotReadOnly => ConnectError::permission_denied(e.to_string()),
                QueryError::RowLimit => ConnectError::resource_exhausted(e.to_string()),
                QueryError::Timeout => ConnectError::deadline_exceeded(e.to_string()),
                QueryError::Memory => ConnectError::internal(e.to_string()),
                // DuckDB rejected the client's SQL, such as an unknown column.
                QueryError::Db(_) => ConnectError::invalid_argument(e.to_string()),
            })
        })
        .await
        .map_err(|e| ConnectError::internal(format!("the query stopped: {e}")))??;
        Response::ok(QueryPhylogenySqlResponse {
            columns: result.columns,
            rows: result
                .rows
                .into_iter()
                .map(|cells| SqlRow {
                    cells,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
    }

    /// The cached health matrix, polled: the first call starts the benchmark on a worker
    /// thread of its own, and every call until it ends is `unavailable` with a `retry-after`
    /// header. The request chooses nothing. A failure is cached as a typed error. See the
    /// `health` module.
    async fn get_health_matrix(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetHealthMatrixRequest>,
    ) -> ServiceResult<GetHealthMatrixResponse> {
        let matrix = self.host()?.health.poll()?;
        Response::ok(health::response(&matrix))
    }
}

/// The router with the three services and `grpc.health.v1.Health`, which answers
/// `SERVING` for the whole server (`""`) and for each service.
fn router(latest: watch::Receiver<Snapshot>, host: Option<Arc<Host>>) -> Router {
    let handlers = Arc::new(Handlers { latest, host });
    let (router, _health) = connectrpc_health::install_static(
        Router::new(),
        [
            OBSERVATION_SERVICE_SERVICE_NAME,
            WORLD_CONTROL_SERVICE_SERVICE_NAME,
            EXPERIMENT_SERVICE_SERVICE_NAME,
        ],
    );
    let router = ObservationServiceExt::register(handlers.clone(), router);
    let router = WorldControlServiceExt::register(handlers.clone(), router);
    ExperimentServiceExt::register(handlers, router)
}

/// Serves on `bound` until `shutdown` completes, running `step` on a tick thread every
/// `interval`. Fails if the tick thread stops (a panic in `step`), so a world that has
/// stopped is never served as if it were alive.
async fn serve_on(
    bound: BoundServer,
    initial: Snapshot,
    interval: Duration,
    step: impl FnMut() -> Snapshot + Send + 'static,
    host: Option<Host>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), String> {
    let (latest_tx, latest_rx) = watch::channel(initial);
    let (stopped_tx, stopped_rx) = oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("tick".into())
        .spawn(move || {
            // Dropped when the thread ends, however it ends, which wakes `stopped_rx`.
            let _stopped = stopped_tx;
            tick_loop(&latest_tx, interval, step);
        })
        .map_err(|e| format!("cannot start the tick thread: {e}"))?;

    // Not a graceful shutdown: every call is a quick read, and a client that never
    // finishes its request must not keep the server from stopping.
    tokio::select! {
        served = bound.serve(router(latest_rx, host.map(Arc::new))) => served.map_err(|e| format!("the server failed: {e}")),
        () = shutdown => Ok(()),
        _ = stopped_rx => Err("the tick thread stopped".into()),
    }
}

/// Binds `listen`, prints `listening on <address>` and serves `world` until ctrl-c.
/// `rules` and `shape` (tiles, founders per tile) are what `world` was built from, which a
/// shadow control and the health benchmark need to build worlds of their own. `params` are the
/// health benchmark's, fixed for the server's life.
///
/// # Errors
/// If the address cannot be bound, the server fails, or the tick thread stops.
pub(crate) fn run(
    mut world: World,
    rules: &Rules,
    shape: (u16, u32),
    listen: SocketAddr,
    params: RunParams,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the async runtime: {e}"))?;
    runtime.block_on(async {
        let bound = Server::bind(listen)
            .await
            .map_err(|e| format!("cannot listen on {listen}: {e}"))?;
        let addr = bound.local_addr().map_err(|e| e.to_string())?;
        println!("listening on {addr}");
        let initial = Snapshot::of(&world);
        let seed = world.state().seed;
        let settings = telemetry::Settings::default();
        let seeded = Telemetry::new(&world, settings.config.clone());
        let (feed, handle) = telemetry::start(seeded, (initial.tick, initial.hash), settings)
            .map_err(|e| format!("cannot start the telemetry thread: {e}"))?;
        let host = Host {
            handle,
            rules: rules.clone(),
            seed,
            shape,
            health: health::HealthJob::new(rules.clone(), shape, params),
        };
        let step = move || {
            let hash = feed.tick(&mut world);
            Snapshot {
                tick: world.state().tick,
                hash,
            }
        };
        let interval = Duration::from_secs(1) / TICKS_PER_SECOND;
        serve_on(bound, initial, interval, step, Some(host), async {
            // If the signal handler cannot be installed this returns at once and the
            // server stops, which is better than a server that cannot be stopped.
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
    })
}

#[cfg(test)]
mod tests;
