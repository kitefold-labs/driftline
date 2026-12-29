//! The server answers over Connect and gRPC, publishes the tick thread's snapshots, and
//! never lets a slow client hold a tick back.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use connectrpc::client::{ClientConfig, HttpClient};
use connectrpc::{ErrorCode, Protocol};
use connectrpc_health::HealthClient;
use connectrpc_health::wire::{HealthCheckRequest, ServingStatus};
use driftline_core::World;
use driftline_core::rules::Rules;
use driftline_proto::v1::{
    ExperimentServiceClient, GetGenomeByHashRequest, GetHealthMatrixRequest, GetStateHashRequest,
    ObservationServiceClient, QueryPhylogenySqlRequest, QueuePerturbationRequest,
    RunShadowControlRequest, StreamTileDeltasRequest, WorldControlServiceClient,
};
use driftline_proto::v1::{HealthProvenance, HealthVerdict};
use driftline_telemetry::metrics::{HealthMatrix, Provenance, RunParams, Verdict};
use driftline_telemetry::{Counts, QueryLimits, TapeRow, Tier};

use crate::telemetry::tests::{SHAPE, rules as busy_rules, world as busy_world};
use crate::telemetry::{Batch, Feed, Settings};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

use super::*;

const RULES: &str = include_str!("../../bench/rules.toml");

fn rules() -> Rules {
    RULES.parse().expect("the benchmark rules parse")
}

/// A small world: the rules allow far more organisms than it holds.
fn world(seed: u64) -> World {
    let rules: Rules = RULES.parse().expect("the benchmark rules parse");
    World::new(seed, &rules, 1, 50).expect("a small world")
}

/// A running server on a free port, stopped by dropping `stop`.
struct Server {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    done: tokio::task::JoinHandle<Result<(), String>>,
}

impl Server {
    async fn start(
        interval: Duration,
        initial: Snapshot,
        step: impl FnMut() -> Snapshot + Send + 'static,
    ) -> Self {
        Self::start_hosted(interval, initial, step, None).await
    }

    async fn start_hosted(
        interval: Duration,
        initial: Snapshot,
        step: impl FnMut() -> Snapshot + Send + 'static,
        host: Option<Host>,
    ) -> Self {
        let bound = connectrpc::Server::bind("127.0.0.1:0").await.expect("bind");
        let addr = bound.local_addr().expect("address");
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let done = tokio::spawn(serve_on(bound, initial, interval, step, host, async {
            let _ = stop_rx.await;
        }));
        Self {
            addr,
            stop: Some(stop_tx),
            done,
        }
    }

    /// A server whose world is a real one, ticking every 5 ms.
    async fn world(seed: u64) -> Self {
        let mut world = world(seed);
        let initial = Snapshot::of(&world);
        Self::start(Duration::from_millis(5), initial, move || {
            world.step(1);
            Snapshot::of(&world)
        })
        .await
    }

    /// A server whose ticks only count: `ticks` is the number of ticks so far.
    async fn counting(interval: Duration) -> (Self, Arc<AtomicU64>) {
        let ticks = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&ticks);
        let initial = Snapshot {
            tick: 0,
            hash: [0; 32],
        };
        let server = Self::start(interval, initial, move || {
            let tick = counter.fetch_add(1, Ordering::SeqCst) + 1;
            Snapshot {
                tick,
                hash: [0; 32],
            }
        })
        .await;
        (server, ticks)
    }

    /// gRPC needs HTTP/2 for its trailers; the other protocols use the default client.
    fn http(protocol: Protocol) -> HttpClient {
        match protocol {
            Protocol::Grpc => HttpClient::plaintext_http2_only(),
            _ => HttpClient::plaintext(),
        }
    }

    fn config(&self, protocol: Protocol) -> ClientConfig {
        ClientConfig::new(format!("http://{}", self.addr).parse().expect("URI"))
            .with_protocol(protocol)
    }

    async fn stop(mut self) -> Result<(), String> {
        drop(self.stop.take());
        self.done.await.expect("the server task")
    }
}

async fn health(server: &Server, protocol: Protocol, service: &str) -> Option<ServingStatus> {
    let client = HealthClient::new(Server::http(protocol), server.config(protocol));
    let request = HealthCheckRequest {
        service: service.to_owned(),
    };
    let response = client.check(request).await.expect("health check");
    response.view().status.as_known()
}

#[tokio::test]
async fn health_is_serving_for_the_server_and_each_service_over_connect_and_grpc() {
    let (server, _) = Server::counting(Duration::from_millis(5)).await;
    for protocol in [Protocol::Connect, Protocol::Grpc, Protocol::GrpcWeb] {
        for service in [
            "",
            "driftline.v1.ObservationService",
            "driftline.v1.WorldControlService",
            "driftline.v1.ExperimentService",
        ] {
            assert_eq!(
                health(&server, protocol, service).await,
                Some(ServingStatus::SERVING),
                "{protocol:?} {service:?}"
            );
        }
    }
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn health_of_an_unknown_service_is_not_found() {
    let (server, _) = Server::counting(Duration::from_millis(5)).await;
    let client = HealthClient::new(HttpClient::plaintext(), server.config(Protocol::Connect));
    let request = HealthCheckRequest {
        service: "driftline.v1.NoSuchService".to_owned(),
    };
    let err = client.check(request).await.expect_err("an unknown service");
    assert_eq!(err.code, ErrorCode::NotFound);
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn get_state_hash_returns_the_hash_a_headless_run_reaches_at_that_tick() {
    let server = Server::world(7).await;
    let client =
        ObservationServiceClient::new(HttpClient::plaintext(), server.config(Protocol::Connect));
    // Tick 0 is the world as built; later ticks come from the tick thread.
    let mut seen = Vec::new();
    for _ in 0..40 {
        let response = client
            .get_state_hash(GetStateHashRequest::default())
            .await
            .expect("hash");
        let view = response.view();
        seen.push((view.tick, view.hash.to_vec()));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    server.stop().await.expect("a clean stop");

    assert!(
        seen.last().expect("a response").0 > 0,
        "the tick thread ran"
    );
    assert!(
        seen.windows(2).all(|pair| pair[0].0 <= pair[1].0),
        "ticks never go back"
    );
    for (tick, hash) in seen {
        let mut reference = world(7);
        reference.step(tick);
        assert_eq!(hash, reference.hash().to_vec(), "state hash at tick {tick}");
    }
}

#[tokio::test]
async fn methods_that_are_not_built_yet_answer_unimplemented() {
    let (server, _) = Server::counting(Duration::from_millis(5)).await;
    let observation =
        ObservationServiceClient::new(HttpClient::plaintext(), server.config(Protocol::Connect));
    let control =
        WorldControlServiceClient::new(Server::http(Protocol::Grpc), server.config(Protocol::Grpc));

    let err = control
        .queue_perturbation(QueuePerturbationRequest::default())
        .await
        .expect_err("queue_perturbation");
    assert_eq!(err.code, ErrorCode::Unimplemented);
    let mut stream = observation
        .stream_tile_deltas(StreamTileDeltasRequest::default())
        .await
        .expect("the stream opens");
    let err = stream
        .message()
        .await
        .map(|_| ())
        .expect_err("stream_tile_deltas");
    assert_eq!(err.code, ErrorCode::Unimplemented);
    server.stop().await.expect("a clean stop");
}

/// A client that sends requests and never reads a byte back, and a reader of the
/// snapshots that never looks, do not slow the tick thread.
#[tokio::test]
async fn a_client_that_never_reads_does_not_delay_ticks() {
    let interval = Duration::from_millis(10);
    let (server, ticks) = Server::counting(interval).await;

    // Pipelines requests for as long as the socket takes them, and reads nothing.
    let mut stalled = TcpStream::connect(server.addr).await.expect("connect");
    let request = b"POST /driftline.v1.ObservationService/GetStateHash HTTP/1.1\r\n\
                    host: x\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}";
    // Also a request that promises a body it never sends.
    let mut stuck = TcpStream::connect(server.addr).await.expect("connect");
    stuck
        .write_all(b"POST /driftline.v1.ObservationService/GetStateHash HTTP/1.1\r\nhost: x\r\ncontent-length: 1000000\r\n\r\n{")
        .await
        .expect("send");
    let sender = tokio::spawn(async move {
        for _ in 0..20_000 {
            if stalled.write_all(request).await.is_err() {
                break;
            }
        }
        stalled
    });

    let start = Instant::now();
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    let elapsed = start.elapsed();
    let done = ticks.load(Ordering::SeqCst);
    // At 10 ms a tick, a second holds about 100. A generous floor: a loaded runner may
    // be slow, but a tick that waited on a client would be stuck near 0.
    let expected = u64::try_from(elapsed.as_millis() / interval.as_millis()).expect("small");
    assert!(
        done * 3 >= expected,
        "{done} ticks in {elapsed:?}, expected about {expected}"
    );

    sender.abort();
    server.stop().await.expect("a clean stop");
}

#[test]
fn publish_keeps_only_the_latest_snapshot_and_never_waits_for_a_reader() {
    let snap = |tick| Snapshot {
        tick,
        hash: [1; 32],
    };
    let (tx, rx) = watch::channel(snap(0));
    // The reader never looks while 10,000 snapshots go by.
    for tick in 1..=10_000 {
        assert!(publish(&tx, snap(tick)));
    }
    assert_eq!(*rx.borrow(), snap(10_000));
    drop(rx);
    assert!(
        !publish(&tx, snap(10_001)),
        "no reader left: the tick thread must stop"
    );
}

#[test]
fn tick_loop_publishes_each_step_and_stops_when_the_last_reader_is_gone() {
    let (tx, rx) = watch::channel(Snapshot {
        tick: 0,
        hash: [0; 32],
    });
    let mut tick = 0;
    let mut rx_slot = Some(rx);
    tick_loop(&tx, Duration::from_millis(1), || {
        tick += 1;
        if tick == 3 {
            // The server has gone: drop the only reader mid-run.
            rx_slot = None;
        }
        Snapshot {
            tick,
            hash: [0; 32],
        }
    });
    assert_eq!(tick, 3);
    assert!(rx_slot.is_none());
}

#[test]
fn tick_loop_does_not_catch_up_after_a_stall() {
    let interval = Duration::from_millis(20);
    let snap = |tick| Snapshot {
        tick,
        hash: [0; 32],
    };
    let (tx, rx) = watch::channel(snap(0));
    let mut rx_slot = Some(rx);
    let mut tick = 0;
    let mut stall_end = Instant::now();
    tick_loop(&tx, interval, || {
        tick += 1;
        if tick == 1 {
            // Ten intervals pass during this tick.
            std::thread::sleep(interval * 10);
            stall_end = Instant::now();
        }
        if tick == 5 {
            rx_slot = None;
        }
        snap(tick)
    });
    // Tick 2 is late and runs at once; ticks 3, 4 and 5 each wait an interval.
    let elapsed = stall_end.elapsed();
    assert!(elapsed >= interval * 3, "4 ticks in {elapsed:?}");
    assert!(rx_slot.is_none());
}

#[tokio::test]
async fn a_tick_thread_that_panics_stops_the_server_with_an_error() {
    let mut ticks = 0;
    let initial = Snapshot {
        tick: 0,
        hash: [0; 32],
    };
    let server = Server::start(Duration::from_millis(1), initial, move || {
        ticks += 1;
        assert!(ticks < 3, "the world broke");
        Snapshot {
            tick: ticks,
            hash: [0; 32],
        }
    })
    .await;
    let result = server.done.await.expect("the server task");
    assert_eq!(result, Err("the tick thread stopped".into()));
}

#[tokio::test]
async fn run_reports_an_address_that_is_already_taken() {
    let taken = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = taken.local_addr().expect("address");
    let err = tokio::task::spawn_blocking(move || {
        run(world(1), &rules(), (1, 50), addr, RunParams::protocol())
    })
    .await
    .expect("join")
    .expect_err("the port is in use");
    assert!(
        err.starts_with(&format!("cannot listen on {addr}")),
        "{err}"
    );
}

const HOSTED_SEED: u64 = 7;

fn hosted_settings() -> Settings {
    Settings {
        publish_interval: 1,
        store_interval_ticks: 0,
        ..Settings::default()
    }
}

impl Server {
    /// A server with telemetry whose world really ticks every 5 ms.
    async fn ticking(settings: Settings) -> Self {
        let mut world = busy_world(HOSTED_SEED);
        let initial = Snapshot::of(&world);
        let (feed, host) = hosted(&world, settings);
        Self::start_hosted(
            Duration::from_millis(5),
            initial,
            move || {
                let hash = feed.tick(&mut world);
                Snapshot {
                    tick: world.state().tick,
                    hash,
                }
            },
            Some(host),
        )
        .await
    }

    /// A server with telemetry whose ticks only count, and the feed to hand it tapes.
    async fn fed(settings: Settings) -> (Self, Feed, Arc<AtomicU64>) {
        let world = busy_world(HOSTED_SEED);
        let (feed, host) = hosted(&world, settings);
        let ticks = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&ticks);
        let initial = Snapshot::of(&world);
        let server = Self::start_hosted(
            Duration::from_millis(5),
            initial,
            move || {
                let tick = counter.fetch_add(1, Ordering::SeqCst) + 1;
                Snapshot {
                    tick,
                    hash: [0; 32],
                }
            },
            Some(host),
        )
        .await;
        (server, feed, ticks)
    }
}

fn hosted(world: &World, settings: Settings) -> (Feed, Host) {
    let seeded = Telemetry::new(world, settings.config.clone());
    let initial = Snapshot::of(world);
    let (feed, handle) =
        telemetry::start(seeded, (initial.tick, initial.hash), settings).expect("thread");
    let host = Host {
        handle,
        rules: busy_rules(),
        seed: HOSTED_SEED,
        shape: SHAPE,
        health: health::HealthJob::new(busy_rules(), SHAPE, RunParams::protocol()),
    };
    (feed, host)
}

fn experiment(server: &Server) -> ExperimentServiceClient<HttpClient> {
    ExperimentServiceClient::new(HttpClient::plaintext(), server.config(Protocol::Connect))
}

fn row(tick: u64, tile: u16, counts: Counts) -> TapeRow {
    TapeRow {
        tick,
        tile,
        tier: Tier::Micro,
        counts,
    }
}

fn counts(births: u32, deaths: u32) -> Counts {
    Counts {
        asexual_births: births,
        deaths,
        ..Counts::default()
    }
}

/// Hands the telemetry thread one tick's rows and waits until it has published them.
async fn publish_rows(feed: &Feed, server: &Server, tick: u64, rows: Vec<TapeRow>) {
    feed.send(Batch::for_test(tick, rows));
    let client = experiment(server);
    for _ in 0..4_000 {
        let request = RunShadowControlRequest {
            seed: HOSTED_SEED,
            ..Default::default()
        };
        match client.run_shadow_control(request).await {
            Ok(response) if response.view().tick >= tick => return,
            Err(e) if e.code != ErrorCode::Unavailable => return,
            _ => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    }
    panic!("the rows of tick {tick} were never published");
}

#[tokio::test]
async fn a_shadow_of_the_served_run_matches_and_has_a_hash_of_its_own() {
    let server = Server::ticking(hosted_settings()).await;
    let client = experiment(&server);
    let request = || RunShadowControlRequest {
        seed: HOSTED_SEED,
        ..Default::default()
    };
    // Wait for a tape with births.
    let mut tick = 0;
    for _ in 0..4_000 {
        let response = client.run_shadow_control(request()).await.expect("matches");
        tick = response.view().tick;
        if tick >= 6 {
            let view = response.view();
            assert!(view.matches);
            assert_eq!(view.first_mismatch, "");
            assert_eq!((view.live_hash.len(), view.shadow_hash.len()), (32, 32));
            assert_ne!(view.live_hash, view.shadow_hash);
            assert!(view.live_genotypes >= 4 && view.shadow_genotypes >= 4);
            // The live hash is the one a headless run reaches at that tick.
            let mut reference = busy_world(HOSTED_SEED);
            reference.step(tick);
            assert_eq!(view.live_hash, reference.hash().as_slice());
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(tick >= 6, "the world never reached tick 6");
    // An earlier tick covers a prefix of the tape and has no live hash or count to report.
    let earlier = RunShadowControlRequest {
        ticks: 3,
        ..request()
    };
    let response = client.run_shadow_control(earlier).await.expect("matches");
    assert_eq!(response.view().tick, 3);
    assert_eq!(response.view().live_hash.len(), 0);
    assert_eq!(response.view().live_genotypes, 0);
    assert!(response.view().shadow_genotypes >= 4);
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn a_shadow_call_with_the_wrong_seed_or_a_future_tick_is_refused() {
    let (server, _feed, _) = Server::fed(hosted_settings()).await;
    let client = experiment(&server);
    let wrong_seed = RunShadowControlRequest {
        seed: HOSTED_SEED + 1,
        ..Default::default()
    };
    let err = client.run_shadow_control(wrong_seed).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    let future = RunShadowControlRequest {
        seed: HOSTED_SEED,
        ticks: 1_000,
        ..Default::default()
    };
    let err = client.run_shadow_control(future).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn a_tape_column_the_shadow_cannot_apply_is_an_error_status() {
    let (server, feed, _) = Server::fed(hosted_settings()).await;
    let unsupported = Counts {
        migrations_in: 1,
        ..Counts::default()
    };
    publish_rows(&feed, &server, 1, vec![row(1, 0, unsupported)]).await;
    let request = RunShadowControlRequest {
        seed: HOSTED_SEED,
        ..Default::default()
    };
    let err = experiment(&server)
        .run_shadow_control(request)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::FailedPrecondition);
    assert!(
        err.message
            .as_deref()
            .unwrap_or("")
            .contains("migrations_in")
    );
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn a_tape_the_world_cannot_take_is_an_error_status_not_a_hang() {
    let (server, feed, _) = Server::fed(hosted_settings()).await;
    // More deaths than the tile has organisms.
    publish_rows(&feed, &server, 1, vec![row(1, 0, counts(0, 10_000))]).await;
    let request = RunShadowControlRequest {
        seed: HOSTED_SEED,
        ..Default::default()
    };
    let err = experiment(&server)
        .run_shadow_control(request)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Internal);
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn lost_telemetry_is_unavailable_for_every_telemetry_method() {
    let (server, feed, _) = Server::fed(hosted_settings()).await;
    feed.mark_lost();
    let client = experiment(&server);
    let observation =
        ObservationServiceClient::new(HttpClient::plaintext(), server.config(Protocol::Connect));
    let shadow = RunShadowControlRequest {
        seed: HOSTED_SEED,
        ..Default::default()
    };
    let err = client.run_shadow_control(shadow).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Unavailable);
    let sql = QueryPhylogenySqlRequest {
        sql: "SELECT 1".into(),
        ..Default::default()
    };
    let err = client.query_phylogeny_sql(sql).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Unavailable);
    let genome = GetGenomeByHashRequest {
        hash: vec![0; 32],
        ..Default::default()
    };
    let err = observation.get_genome_by_hash(genome).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Unavailable);
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn a_server_without_telemetry_answers_unavailable() {
    let (server, _) = Server::counting(Duration::from_millis(5)).await;
    let sql = QueryPhylogenySqlRequest::default();
    let err = experiment(&server)
        .query_phylogeny_sql(sql)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Unavailable);
    let err = experiment(&server)
        .get_health_matrix(GetHealthMatrixRequest::default())
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Unavailable);
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn a_shadow_runs_off_the_tick_thread() {
    let (server, feed, ticks) = Server::fed(hosted_settings()).await;
    // A long hand-built tape: 3,000 ticks of 30 births and 30 deaths on one tile.
    let busy: Vec<TapeRow> = (1..=3_000).map(|t| row(t, 0, counts(30, 30))).collect();
    feed.send(Batch::for_test(3_000, busy));
    let client = experiment(&server);
    let request = || RunShadowControlRequest {
        seed: HOSTED_SEED,
        ..Default::default()
    };
    for _ in 0..4_000 {
        if client
            .run_shadow_control(request())
            .await
            .is_ok_and(|r| r.view().tick == 3_000)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Ticks run while the shadow works: count them across a call.
    let before = ticks.load(Ordering::SeqCst);
    let started = Instant::now();
    let response = client.run_shadow_control(request()).await.expect("matches");
    let took = started.elapsed();
    assert_eq!(response.view().tick, 3_000);
    let during = ticks.load(Ordering::SeqCst) - before;
    // At 5 ms a tick, a call of `took` should see about took/5ms ticks; a stalled tick
    // thread would see none.
    let expected = u64::try_from(took.as_millis() / 5).expect("small");
    assert!(
        during * 3 >= expected,
        "{during} ticks in a {took:?} shadow call, expected about {expected}"
    );
    server.stop().await.expect("a clean stop");
}

/// Runs `text` on the server and returns the rows as strings.
async fn sql(
    client: &ExperimentServiceClient<HttpClient>,
    text: &str,
) -> Result<Vec<Vec<String>>, ConnectError> {
    let request = QueryPhylogenySqlRequest {
        sql: text.into(),
        ..Default::default()
    };
    let response = client.query_phylogeny_sql(request).await?;
    let view = response.view();
    Ok(view
        .rows
        .iter()
        .map(|r| r.cells.iter().map(ToString::to_string).collect())
        .collect())
}

#[tokio::test]
async fn sql_queries_succeed_and_each_refusal_has_its_own_code() {
    let mut settings = hosted_settings();
    settings.limits = QueryLimits {
        max_rows: 3,
        timeout: Duration::from_millis(300),
        ..QueryLimits::default()
    };
    let (server, _feed, ticks) = Server::fed(settings).await;
    let client = experiment(&server);

    let rows = sql(&client, "SELECT count(*) FROM genotypes")
        .await
        .unwrap();
    assert_eq!(rows, [["4"]]);
    let response = client
        .query_phylogeny_sql(QueryPhylogenySqlRequest {
            sql: "SELECT genotype, species FROM genotypes ORDER BY genotype LIMIT 2".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(response.view().columns.len(), 2);

    let code = |e: ConnectError| e.code;
    assert_eq!(
        code(sql(&client, "DELETE FROM genotypes").await.unwrap_err()),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(sql(&client, "SELECT * FROM genotypes").await.unwrap_err()),
        ErrorCode::ResourceExhausted
    );
    assert_eq!(
        code(
            sql(&client, "SELECT nope FROM genotypes")
                .await
                .unwrap_err()
        ),
        ErrorCode::InvalidArgument
    );

    // A query that runs out of time is cut off, and the world goes on ticking meanwhile.
    let before = ticks.load(Ordering::SeqCst);
    let slow =
        "SELECT count(*) FROM range(3000000) a, range(3000000) b WHERE (a.range + b.range) % 7 = 1";
    assert_eq!(
        code(sql(&client, slow).await.unwrap_err()),
        ErrorCode::DeadlineExceeded
    );
    assert!(
        ticks.load(Ordering::SeqCst) >= before + 10,
        "ticks stalled during a query"
    );
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn a_poisoned_store_is_an_internal_error_not_a_bad_query() {
    let world = busy_world(HOSTED_SEED);
    let initial = Snapshot::of(&world);
    // The interval keeps the store that is poisoned below in use.
    let settings = Settings {
        store_interval_ticks: 1_000,
        ..hosted_settings()
    };
    let (_feed, host) = hosted(&world, settings);
    let handle = host.handle.clone();
    let interval = Duration::from_millis(5);
    let server = Server::start_hosted(interval, initial, move || initial, Some(host)).await;

    let store = handle
        .store()
        .await
        .expect("telemetry is up")
        .expect("a store");
    let poisoner = std::thread::spawn(move || {
        let _held = store.lock().expect("not poisoned yet");
        panic!("poison the store");
    });
    assert!(poisoner.join().is_err());
    let err = sql(&experiment(&server), "SELECT 1").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Internal);
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn a_genome_by_hash_equals_the_core_table_for_founders_and_born_genotypes() {
    let server = Server::ticking(hosted_settings()).await;
    let observation =
        ObservationServiceClient::new(HttpClient::plaintext(), server.config(Protocol::Connect));
    let tick = loop {
        let response = observation
            .get_state_hash(GetStateHashRequest::default())
            .await
            .expect("hash");
        if response.view().tick >= 8 {
            break response.view().tick;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let mut reference = busy_world(HOSTED_SEED);
    reference.step(tick);
    let table = &reference.state().genotypes;
    assert!(table.len() > 4, "the run must create genotypes");
    for (id, genotype) in table.iter() {
        let mut found = None;
        for _ in 0..4_000 {
            let request = GetGenomeByHashRequest {
                hash: genotype.hash.to_vec(),
                ..Default::default()
            };
            match observation.get_genome_by_hash(request).await {
                Ok(response) => {
                    found = Some(response.view().genome.to_vec());
                    break;
                }
                // The telemetry thread may not have folded the tick yet.
                Err(e) if e.code == ErrorCode::NotFound => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(e) => panic!("{e:?}"),
            }
        }
        assert_eq!(found, Some(genotype.genome.encode()), "genotype {id:?}");
    }
    let unknown = GetGenomeByHashRequest {
        hash: vec![9; 32],
        ..Default::default()
    };
    let err = observation.get_genome_by_hash(unknown).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    let short = GetGenomeByHashRequest {
        hash: vec![9; 5],
        ..Default::default()
    };
    let err = observation.get_genome_by_hash(short).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    server.stop().await.expect("a clean stop");
}

/// A server with a real telemetry host whose health job is `job`, and its tick counter.
async fn with_health(job: Arc<health::HealthJob>) -> (Server, Feed, Arc<AtomicU64>) {
    let world = busy_world(HOSTED_SEED);
    let (feed, mut host) = hosted(&world, hosted_settings());
    host.health = job;
    let ticks = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&ticks);
    let initial = Snapshot::of(&world);
    let server = Server::start_hosted(
        Duration::from_millis(5),
        initial,
        move || {
            let tick = counter.fetch_add(1, Ordering::SeqCst) + 1;
            Snapshot {
                tick,
                hash: [0; 32],
            }
        },
        Some(host),
    )
    .await;
    (server, feed, ticks)
}

#[tokio::test]
async fn a_running_benchmark_answers_unavailable_with_a_retry_hint_and_ticks_continue() {
    let job = health::HealthJob::stuck(busy_rules(), SHAPE, RunParams::protocol());
    let (server, _feed, ticks) = with_health(job).await;
    let client = experiment(&server);
    let before = ticks.load(Ordering::SeqCst);
    for _ in 0..2 {
        let err = client
            .get_health_matrix(GetHealthMatrixRequest::default())
            .await
            .expect_err("still running");
        assert_eq!(err.code, ErrorCode::Unavailable);
        assert_eq!(
            err.response_headers()
                .get("retry-after")
                .map(http::HeaderValue::as_bytes),
            Some(&b"5"[..])
        );
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(ticks.load(Ordering::SeqCst) >= before + 5, "ticks stalled");
    server.stop().await.expect("a clean stop");
}

#[tokio::test]
async fn a_benchmark_that_cannot_build_its_world_is_a_cached_typed_error() {
    // 5,000 founders on a tile whose rules allow 400.
    let job = health::HealthJob::new(busy_rules(), (1, 5_000), RunParams::protocol());
    let (server, _feed, _ticks) = with_health(job).await;
    let client = experiment(&server);
    let mut first = None;
    for _ in 0..1_000 {
        match client
            .get_health_matrix(GetHealthMatrixRequest::default())
            .await
        {
            Err(e) if e.code == ErrorCode::Unavailable => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            other => {
                first = Some(other.map(|_| ()).expect_err("a failure"));
                break;
            }
        }
    }
    let first = first.expect("the failure arrives");
    assert_eq!(first.code, ErrorCode::FailedPrecondition);
    // Cached: the same error again, not a second run.
    let again = client
        .get_health_matrix(GetHealthMatrixRequest::default())
        .await
        .expect_err("cached");
    assert_eq!(again.code, ErrorCode::FailedPrecondition);
    assert_eq!(again.message, first.message);
    server.stop().await.expect("a clean stop");
}

#[test]
fn the_response_carries_provenance_verdicts_and_the_matrix() {
    let matrix = |provenance, adaptive_verdict, non_plateau_verdict| HealthMatrix {
        provenance,
        ticks: 7,
        seed_count: 3,
        adaptive: Vec::new(),
        adaptive_verdict,
        non_plateau: Vec::new(),
        non_plateau_verdict,
        not_computed: Vec::new(),
        seeds: Vec::new(),
    };
    let scored = health::response(&matrix(Provenance::Protocol, Verdict::Pass, Verdict::Fail));
    assert_eq!(
        scored.provenance,
        HealthProvenance::HEALTH_PROVENANCE_PROTOCOL
    );
    assert_eq!(scored.adaptive_verdict, HealthVerdict::HEALTH_VERDICT_PASS);
    assert_eq!(
        scored.non_plateau_verdict,
        HealthVerdict::HEALTH_VERDICT_FAIL
    );
    assert_eq!((scored.ticks, scored.seed_count), (7, 3));
    assert!(scored.matrix_json.contains("\"provenance\": \"protocol\""));
    let tiny = Provenance::NonProtocol {
        ticks: 7,
        seed_count: 3,
    };
    for (verdict, expected) in [
        (
            Verdict::NotAvailable,
            HealthVerdict::HEALTH_VERDICT_NOT_AVAILABLE,
        ),
        (
            Verdict::NotComputed,
            HealthVerdict::HEALTH_VERDICT_NOT_COMPUTED,
        ),
        (Verdict::NotScored, HealthVerdict::HEALTH_VERDICT_NOT_SCORED),
    ] {
        let r = health::response(&matrix(tiny, verdict, verdict));
        assert_eq!(
            r.provenance,
            HealthProvenance::HEALTH_PROVENANCE_NON_PROTOCOL
        );
        assert_eq!(r.adaptive_verdict, expected);
    }
}

/// A tiny benchmark through the handler: the first call starts it, ticks continue while it
/// runs, the matrix arrives marked non-protocol and not scored, and later calls return the
/// same cached matrix.
#[cfg(feature = "test-protocol")]
#[tokio::test]
async fn a_polled_tiny_benchmark_is_a_cached_non_protocol_matrix() {
    let job = health::HealthJob::new(busy_rules(), SHAPE, RunParams::overridden(1_500, 3));
    let (server, _feed, ticks) = with_health(job).await;
    let client = experiment(&server);
    let first = client
        .get_health_matrix(GetHealthMatrixRequest::default())
        .await
        .expect_err("the first call starts the job");
    assert_eq!(first.code, ErrorCode::Unavailable);
    assert_eq!(
        first
            .response_headers()
            .get("retry-after")
            .map(http::HeaderValue::as_bytes),
        Some(&b"5"[..])
    );
    // The tick thread keeps ticking while the job runs.
    let started = ticks.load(Ordering::SeqCst);
    let mut json = None;
    // Up to five minutes: coverage builds run the benchmark many times slower.
    for _ in 0..15_000 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        match client
            .get_health_matrix(GetHealthMatrixRequest::default())
            .await
        {
            Ok(response) => {
                let view = response.view();
                assert_eq!(
                    view.provenance,
                    HealthProvenance::HEALTH_PROVENANCE_NON_PROTOCOL
                );
                assert_eq!(
                    view.adaptive_verdict,
                    HealthVerdict::HEALTH_VERDICT_NOT_SCORED
                );
                assert_eq!(
                    view.non_plateau_verdict,
                    HealthVerdict::HEALTH_VERDICT_NOT_SCORED
                );
                assert_eq!((view.ticks, view.seed_count), (1_500, 3));
                json = Some(view.matrix_json.to_owned());
                break;
            }
            Err(e) => assert_eq!(e.code, ErrorCode::Unavailable, "{e:?}"),
        }
    }
    let json = json.expect("the matrix arrives");
    assert!(
        ticks.load(Ordering::SeqCst) >= started + 5,
        "ticks stalled during the run"
    );
    for _ in 0..2 {
        let again = client
            .get_health_matrix(GetHealthMatrixRequest::default())
            .await
            .expect("cached");
        assert_eq!(again.view().matrix_json, json.as_str());
    }
    server.stop().await.expect("a clean stop");
}
