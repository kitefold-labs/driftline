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
    ExperimentServiceClient, GetHealthMatrixRequest, GetStateHashRequest, ObservationServiceClient,
    QueuePerturbationRequest, StreamTileDeltasRequest, WorldControlServiceClient,
};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

use super::*;

const RULES: &str = include_str!("../../bench/rules.toml");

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
        let bound = connectrpc::Server::bind("127.0.0.1:0").await.expect("bind");
        let addr = bound.local_addr().expect("address");
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let done = tokio::spawn(serve_on(bound, initial, interval, step, async {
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
    let experiment =
        ExperimentServiceClient::new(HttpClient::plaintext(), server.config(Protocol::GrpcWeb));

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
    let err = experiment
        .get_health_matrix(GetHealthMatrixRequest::default())
        .await
        .expect_err("get_health_matrix");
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
    let err = tokio::task::spawn_blocking(move || run(world(1), addr))
        .await
        .expect("join")
        .expect_err("the port is in use");
    assert!(
        err.starts_with(&format!("cannot listen on {addr}")),
        "{err}"
    );
}
