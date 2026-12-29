//! The Connect implementation of `Backend` against an in-process stub of `serve` on a free
//! port: each method, an error status, and `unavailable` with and without `retry-after`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use connectrpc::{
    ConnectError, ErrorCode, RequestContext, Response, Router, Server, ServiceRequest,
    ServiceResult, ServiceStream,
};
use driftline_mcp::{Backend, ConnectBackend};
use driftline_proto::v1::{
    ExperimentService, ExperimentServiceExt, GetGenomeByHashRequest, GetGenomeByHashResponse,
    GetHealthMatrixRequest, GetHealthMatrixResponse, GetOrganismRequest, GetOrganismResponse,
    GetStateHashRequest, GetStateHashResponse, HealthProvenance, HealthVerdict, ObservationService,
    ObservationServiceExt, QueryPhylogenySqlRequest, QueryPhylogenySqlResponse,
    RunHeadlessSweepRequest, RunHeadlessSweepResponse, RunShadowControlRequest,
    RunShadowControlResponse, SqlRow, StreamMacroSummaryRequest, StreamMacroSummaryResponse,
    StreamTileDeltasRequest, StreamTileDeltasResponse,
};

/// A stub that answers from its arguments, and counts health calls.
struct Stub {
    health_calls: AtomicUsize,
}

macro_rules! unused {
    ($method:ident, $request:ty, $response:ty) => {
        async fn $method(
            &self,
            _ctx: RequestContext,
            _request: ServiceRequest<'_, $request>,
        ) -> ServiceResult<$response> {
            Err(ConnectError::unimplemented("not used"))
        }
    };
    (stream $method:ident, $request:ty, $response:ty) => {
        async fn $method(
            &self,
            _ctx: RequestContext,
            _request: ServiceRequest<'_, $request>,
        ) -> ServiceResult<ServiceStream<$response>> {
            Err(ConnectError::unimplemented("not used"))
        }
    };
}

#[allow(refining_impl_trait, clippy::unused_async_trait_impl)]
impl ObservationService for Stub {
    unused!(stream stream_tile_deltas, StreamTileDeltasRequest, StreamTileDeltasResponse);
    unused!(stream stream_macro_summary, StreamMacroSummaryRequest, StreamMacroSummaryResponse);
    unused!(get_organism, GetOrganismRequest, GetOrganismResponse);

    async fn get_genome_by_hash(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, GetGenomeByHashRequest>,
    ) -> ServiceResult<GetGenomeByHashResponse> {
        if request.hash.iter().all(|b| *b == 0) {
            return Err(ConnectError::not_found("no genome has that hash"));
        }
        Response::ok(GetGenomeByHashResponse {
            genome: request.hash.to_vec(),
            ..Default::default()
        })
    }

    async fn get_state_hash(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetStateHashRequest>,
    ) -> ServiceResult<GetStateHashResponse> {
        Response::ok(GetStateHashResponse {
            tick: u64::MAX,
            hash: vec![7; 32],
            ..Default::default()
        })
    }
}

#[allow(refining_impl_trait, clippy::unused_async_trait_impl)]
impl ExperimentService for Stub {
    unused!(
        run_headless_sweep,
        RunHeadlessSweepRequest,
        RunHeadlessSweepResponse
    );

    async fn run_shadow_control(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, RunShadowControlRequest>,
    ) -> ServiceResult<RunShadowControlResponse> {
        Response::ok(RunShadowControlResponse {
            matches: true,
            tick: request.ticks,
            live_genotypes: u32::try_from(request.seed).unwrap_or(u32::MAX),
            ..Default::default()
        })
    }

    async fn query_phylogeny_sql(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, QueryPhylogenySqlRequest>,
    ) -> ServiceResult<QueryPhylogenySqlResponse> {
        match request.sql {
            "timeout" => Err(ConnectError::deadline_exceeded(
                "the query ran past its time limit",
            )),
            "write" => Err(ConnectError::permission_denied(
                "only a SELECT statement is allowed",
            )),
            sql => Response::ok(QueryPhylogenySqlResponse {
                columns: vec!["sql".into()],
                rows: vec![SqlRow {
                    cells: vec![sql.to_owned()],
                    ..Default::default()
                }],
                ..Default::default()
            }),
        }
    }

    /// First call: running (with the hint). Second: unavailable without it. Then: done.
    async fn get_health_matrix(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, GetHealthMatrixRequest>,
    ) -> ServiceResult<GetHealthMatrixResponse> {
        match self.health_calls.fetch_add(1, Ordering::SeqCst) {
            0 => {
                let mut headers = http::HeaderMap::new();
                headers.insert(
                    http::header::RETRY_AFTER,
                    http::HeaderValue::from_static("5"),
                );
                Err(ConnectError::unavailable("the health benchmark is running")
                    .with_headers(headers))
            }
            1 => Err(ConnectError::unavailable("telemetry was lost")),
            _ => Response::ok(GetHealthMatrixResponse {
                provenance: HealthProvenance::HEALTH_PROVENANCE_NON_PROTOCOL.into(),
                adaptive_verdict: HealthVerdict::HEALTH_VERDICT_NOT_SCORED.into(),
                non_plateau_verdict: HealthVerdict::HEALTH_VERDICT_NOT_SCORED.into(),
                ticks: 100,
                matrix_json: "{}".into(),
                ..Default::default()
            }),
        }
    }
}

/// Serves the stub on a free port and returns a backend for it.
async fn backend() -> ConnectBackend {
    let stub = Arc::new(Stub {
        health_calls: AtomicUsize::new(0),
    });
    let bound = Server::bind("127.0.0.1:0").await.expect("bind");
    let addr = bound.local_addr().expect("address");
    let router = ObservationServiceExt::register(stub.clone(), Router::new());
    let router = ExperimentServiceExt::register(stub, router);
    tokio::spawn(bound.serve(router));
    ConnectBackend::new(format!("http://{addr}").parse().expect("URI"))
}

#[tokio::test]
async fn each_method_calls_its_rpc() {
    let backend = backend().await;
    let state = backend.get_state_hash().await.expect("state hash");
    assert_eq!((state.tick, state.hash), (u64::MAX, vec![7; 32]));

    let genome = backend
        .get_genome_by_hash(vec![9; 32])
        .await
        .expect("genome");
    assert_eq!(genome.genome, vec![9; 32]);

    let shadow = backend
        .run_shadow_control(RunShadowControlRequest {
            seed: 5,
            ticks: 40,
            ..Default::default()
        })
        .await
        .expect("shadow");
    assert!(shadow.matches);
    assert_eq!((shadow.tick, shadow.live_genotypes), (40, 5));

    let sql = backend
        .query_phylogeny_sql("select 1;  ".into())
        .await
        .expect("sql");
    assert_eq!(sql.columns, ["sql"]);
    assert_eq!(sql.rows[0].cells, ["select 1;  "], "forwarded unchanged");
}

#[tokio::test]
async fn an_error_status_keeps_its_code_and_message() {
    let backend = backend().await;
    let err = backend
        .get_genome_by_hash(vec![0; 32])
        .await
        .expect_err("unknown");
    assert_eq!(err.code, ErrorCode::NotFound);
    assert_eq!(err.message, "no genome has that hash");
    assert_eq!(err.retry_after, None);
    assert_eq!(err.to_string(), "not_found: no genome has that hash");

    let err = backend
        .query_phylogeny_sql("timeout".into())
        .await
        .expect_err("timeout");
    assert_eq!(err.code, ErrorCode::DeadlineExceeded);
    let err = backend
        .query_phylogeny_sql("write".into())
        .await
        .expect_err("rejected");
    assert_eq!(err.code, ErrorCode::PermissionDenied);
}

#[tokio::test]
async fn unavailable_carries_the_retry_after_header_only_when_the_server_sent_it() {
    let backend = backend().await;
    let running = backend.get_health_matrix().await.expect_err("running");
    assert_eq!(running.code, ErrorCode::Unavailable);
    assert_eq!(running.retry_after.as_deref(), Some("5"));
    let lost = backend.get_health_matrix().await.expect_err("lost");
    assert_eq!(lost.code, ErrorCode::Unavailable);
    assert_eq!(lost.retry_after, None);
    let done = backend.get_health_matrix().await.expect("complete");
    assert_eq!(done.ticks, 100);
    assert_eq!(done.matrix_json, "{}");
    assert_eq!(
        done.provenance.as_known(),
        Some(HealthProvenance::HEALTH_PROVENANCE_NON_PROTOCOL)
    );
}

#[tokio::test]
async fn an_endpoint_nobody_listens_on_is_an_error() {
    // Bind to get a free port, then close it.
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.local_addr().expect("address").port()
    };
    let backend = ConnectBackend::new(format!("http://127.0.0.1:{port}").parse().expect("URI"));
    let err = backend.get_state_hash().await.expect_err("nothing listens");
    assert!(!err.message.is_empty(), "{err}");
    assert_eq!(err.retry_after, None);
}
