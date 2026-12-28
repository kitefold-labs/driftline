//! The Resources and Tools against an in-memory fake of `serve`: what each one calls, what
//! it returns, and how each failure looks to an agent.

mod common;

use std::future::pending;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::{Fake, complete_matrix, unavailable_with_retry};
use connectrpc::ErrorCode;
use driftline_mcp::{BackendError, DriftlineServer, Limits};
use driftline_proto::v1::{HealthProvenance, HealthVerdict};
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ErrorData, JsonObject, ReadResourceRequestParams,
    ResourceContents,
};
use rmcp::{ServerHandler, ServiceExt};
use serde_json::{Value, json};

const GENOME_HASH: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

fn server() -> (DriftlineServer<Fake>, Fake) {
    let fake = Fake::default();
    (DriftlineServer::new(fake.clone(), Limits::default()), fake)
}

fn args(value: &Value) -> Option<JsonObject> {
    value.as_object().cloned()
}

/// The JSON a resource read returns.
async fn read(server: &DriftlineServer<Fake>, uri: &str) -> Result<Value, ErrorData> {
    let result = server.read(uri, pending()).await?;
    let [ResourceContents::TextResourceContents { text, uri: got, .. }] = &result.contents[..]
    else {
        panic!("one text body expected: {result:?}");
    };
    assert_eq!(got, uri);
    Ok(serde_json::from_str(text).expect("the body is JSON"))
}

/// A tool's result: whether it is an error, and its text.
async fn call(server: &DriftlineServer<Fake>, name: &str, arguments: Value) -> (bool, String) {
    let result = server
        .call(name, args(&arguments), pending())
        .await
        .expect("a tool result");
    text_of(&result)
}

fn text_of(result: &CallToolResult) -> (bool, String) {
    let [block] = &result.content[..] else {
        panic!("one block expected: {result:?}");
    };
    let text = block.as_text().expect("text").text.clone();
    (result.is_error == Some(true), text)
}

fn not_found() -> rmcp::model::ErrorCode {
    ErrorData::resource_not_found("", None).code
}

#[tokio::test]
async fn an_agent_can_connect_and_list_resources_templates_and_tools() {
    let (server, _) = server();
    let (server_io, client_io) = tokio::io::duplex(65536);
    let serving = tokio::spawn(async move {
        let running = server.serve(server_io).await.expect("initialize");
        running.waiting().await.expect("waiting");
    });
    let client = ().serve(client_io).await.expect("the client initializes");
    let info = client.peer_info().expect("the server's info");
    assert_eq!(
        info.server_info.as_ref().expect("server info").name,
        "driftline-mcp"
    );

    let resources = client.list_resources(None).await.expect("resources");
    let mut uris = resources
        .resources
        .iter()
        .map(|r| r.uri.as_str())
        .collect::<Vec<_>>();
    uris.sort_unstable();
    assert_eq!(
        uris,
        [
            "driftline://world/default/epoch",
            "driftline://world/default/health"
        ],
        "the ledger and atmosphere are not listed"
    );
    let templates = client
        .list_resource_templates(None)
        .await
        .expect("templates");
    assert_eq!(templates.resource_templates.len(), 1);
    assert_eq!(
        templates.resource_templates[0].uri_template,
        "driftline://genome/{blake3_hash}"
    );
    let tools = client.list_tools(None).await.expect("tools");
    let mut names = tools
        .tools
        .iter()
        .map(|t| t.name.to_string())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(
        names,
        [
            "query_phylogeny_sql",
            "run_headless_benchmark",
            "run_shadow_control"
        ]
    );
    for tool in &tools.tools {
        assert_eq!(
            tool.input_schema.get("type"),
            Some(&json!("object")),
            "{}",
            tool.name
        );
    }

    // The same session reads a resource and calls a tool.
    let read = client
        .read_resource(ReadResourceRequestParams::new(
            "driftline://world/default/epoch",
        ))
        .await
        .expect("read");
    assert_eq!(read.contents.len(), 1);
    let called = client
        .call_tool(
            CallToolRequestParams::new("query_phylogeny_sql").with_arguments(
                args(&json!({"world_id": "default", "sql": "select 1"})).expect("object"),
            ),
        )
        .await
        .expect("call");
    assert_eq!(called.is_error, Some(false));
    let unknown = client
        .call_tool(CallToolRequestParams::new("fork_sandbox"))
        .await;
    assert!(unknown.is_err(), "an unlisted tool is a protocol error");

    client.cancel().await.expect("client stops");
    serving.await.expect("the server stops with the client");
}

#[tokio::test]
async fn server_info_names_the_crate() {
    let (server, _) = server();
    let info = server.get_info();
    assert_eq!(info.server_info.name, "driftline-mcp");
    assert!(info.capabilities.resources.is_some() && info.capabilities.tools.is_some());
}

#[tokio::test]
async fn the_epoch_resource_is_a_fresh_state_hash_call_per_read() {
    let (server, _) = server();
    let first = read(&server, "driftline://world/default/epoch")
        .await
        .expect("read");
    let second = read(&server, "driftline://world/default/epoch")
        .await
        .expect("read");
    assert_eq!(first["tick"], json!("11"), "a decimal string");
    assert_eq!(second["tick"], json!("12"), "no caching: the tick advanced");
    assert_eq!(first["world_id"], json!("default"));
    assert_eq!(first["state_hash"], json!("ab".repeat(32)));
    assert_eq!(first["epoch"], Value::Null);
    assert!(
        first["note"]
            .as_str()
            .expect("note")
            .contains("epoch details are not served")
    );
}

#[tokio::test]
async fn an_unknown_world_or_resource_is_not_found() {
    let (server, _) = server();
    for uri in [
        "driftline://world/other/epoch",
        "driftline://world/default/ledger",
        "driftline://world/default/atmosphere",
        "driftline://world/default",
        "driftline://elsewhere/epoch",
    ] {
        let err = read(&server, uri).await.expect_err(uri);
        assert_eq!(err.code, not_found(), "{uri}");
    }
    let err = read(&server, "driftline://world/other/epoch")
        .await
        .expect_err("world");
    assert!(
        err.message.contains("`default`"),
        "names the valid id: {}",
        err.message
    );
}

#[tokio::test]
async fn a_complete_health_read_embeds_the_matrix_unchanged_and_takes_the_rest_from_typed_fields() {
    let (server, fake) = server();
    let body = read(&server, "driftline://world/default/health")
        .await
        .expect("read");
    assert_eq!(body["status"], json!("complete"));
    // The matrix equals the parsed matrix_json, with the integers above 2^53 exact numbers.
    let expected: Value = serde_json::from_str(&complete_matrix().matrix_json).expect("json");
    assert_eq!(body["matrix"], expected);
    assert_eq!(body["matrix"]["big"].as_u64(), Some(9_007_199_254_740_993));
    assert_eq!(body["matrix"]["max"].as_u64(), Some(u64::MAX));
    // The matrix's own `provenance` is a string; the typed field decides.
    assert_eq!(body["provenance"], json!("NonProtocol"));
    assert_eq!(body["adaptive_verdict"], json!("NotScored"));
    assert_eq!(body["non_plateau_verdict"], json!("NotScored"));
    assert_eq!(
        body["ticks"],
        json!("100"),
        "the response's own 64-bit field is a string"
    );
    assert_eq!(fake.get(|s| s.health_calls), 1);

    // An object `provenance` inside the matrix changes nothing outside it.
    fake.with(|s| {
        let health = s.health.as_mut().expect("ok");
        health.provenance = HealthProvenance::HEALTH_PROVENANCE_PROTOCOL.into();
        health.adaptive_verdict = HealthVerdict::HEALTH_VERDICT_FAIL.into();
        health.non_plateau_verdict = HealthVerdict::HEALTH_VERDICT_PASS.into();
        health.matrix_json = r#"{"provenance":{"ticks":100000,"seed_count":20}}"#.into();
    });
    let body = read(&server, "driftline://world/default/health")
        .await
        .expect("read");
    assert_eq!(body["provenance"], json!("Protocol"));
    assert_eq!(body["adaptive_verdict"], json!("Fail"));
    assert_eq!(body["non_plateau_verdict"], json!("Pass"));
    assert_eq!(body["matrix"]["provenance"]["seed_count"], json!(20));
}

#[tokio::test]
async fn a_running_benchmark_reads_as_running_with_the_hint_as_received() {
    let (server, fake) = server();
    fake.with(|s| s.health = Err(unavailable_with_retry("7")));
    let body = read(&server, "driftline://world/default/health")
        .await
        .expect("not an error");
    assert_eq!(body["status"], json!("running"));
    assert_eq!(
        body["retry_after_seconds"],
        json!("7"),
        "passed on, not hard-coded"
    );
}

#[tokio::test]
async fn health_failures_are_errors_for_that_read_only() {
    let (server, fake) = server();
    let broken = [
        // `unavailable` without the hint is an unreachable or lost server, not a running job.
        Err(BackendError::new(
            ErrorCode::Unavailable,
            "connection refused",
        )),
        Err(BackendError::new(
            ErrorCode::Internal,
            "the benchmark failed",
        )),
        Ok({
            let mut r = complete_matrix();
            r.matrix_json = "{not json".into();
            r
        }),
        Ok({
            let mut r = complete_matrix();
            r.provenance = HealthProvenance::HEALTH_PROVENANCE_UNSPECIFIED.into();
            r
        }),
        Ok({
            let mut r = complete_matrix();
            r.adaptive_verdict = HealthVerdict::HEALTH_VERDICT_UNSPECIFIED.into();
            r
        }),
        Ok({
            let mut r = complete_matrix();
            r.non_plateau_verdict = HealthVerdict::HEALTH_VERDICT_UNSPECIFIED.into();
            r
        }),
    ];
    for health in broken {
        fake.with(|s| s.health = health.clone());
        let err = read(&server, "driftline://world/default/health")
            .await
            .expect_err("an error");
        assert_eq!(
            err.code,
            ErrorData::internal_error("", None).code,
            "{health:?}"
        );
        // The other resources keep working.
        read(&server, "driftline://world/default/epoch")
            .await
            .expect("epoch still reads");
    }
    fake.with(|s| {
        s.health = Ok({
            let mut r = complete_matrix();
            r.matrix_json = "{not json".into();
            r
        });
    });
    let err = read(&server, "driftline://world/default/health")
        .await
        .expect_err("invalid");
    assert!(err.message.contains("not valid JSON"), "{}", err.message);
}

#[tokio::test]
async fn a_genome_read_checks_the_hash_then_calls_once() {
    let (server, fake) = server();
    let uri = format!("driftline://genome/{GENOME_HASH}");
    let body = read(&server, &uri).await.expect("read");
    assert_eq!(body["blake3_hash"], json!(GENOME_HASH));
    assert_eq!(body["genome"], json!("deadbeef"));
    let asked = fake.get(|s| s.hashes.clone());
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].len(), 32);
    assert_eq!(asked[0][0], 0x00);
    assert_eq!(asked[0][31], 0xff);

    // Upper case is the same hash, and is answered in lower case.
    let upper = format!("driftline://genome/{}", GENOME_HASH.to_uppercase());
    let body = read(&server, &upper).await.expect("read");
    assert_eq!(body["blake3_hash"], json!(GENOME_HASH));
    assert_eq!(fake.get(|s| s.hashes[1].clone()), asked[0]);
}

#[tokio::test]
async fn a_bad_hash_is_refused_before_any_call() {
    let (server, fake) = server();
    for bad in [
        "",
        "abc",
        &"g".repeat(64),
        &"a".repeat(63),
        &"a".repeat(65),
        &"é".repeat(32),
    ] {
        let err = read(&server, &format!("driftline://genome/{bad}"))
            .await
            .expect_err(bad);
        assert_eq!(err.code, ErrorData::invalid_params("", None).code, "{bad}");
    }
    assert!(fake.get(|s| s.hashes.is_empty()), "no call was made");
}

#[tokio::test]
async fn an_unknown_genome_is_not_found_and_other_failures_are_errors() {
    let (server, fake) = server();
    let uri = format!("driftline://genome/{GENOME_HASH}");
    fake.with(|s| {
        s.genome = Err(BackendError::new(
            ErrorCode::NotFound,
            "no genome has that hash",
        ));
    });
    let err = read(&server, &uri).await.expect_err("unknown");
    assert_eq!(err.code, not_found());
    assert!(err.message.contains("no genome has that hash"));
    fake.with(|s| {
        s.genome = Err(BackendError::new(
            ErrorCode::Unavailable,
            "telemetry was lost",
        ));
    });
    let err = read(&server, &uri).await.expect_err("lost");
    assert_eq!(err.code, ErrorData::internal_error("", None).code);
    assert!(
        err.message.contains("unavailable: telemetry was lost"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn query_phylogeny_sql_forwards_the_sql_unchanged() {
    let (server, fake) = server();
    let sql = "  SELECT hash, n FROM genotypes;  -- as typed\n";
    let (is_error, text) = call(
        &server,
        "query_phylogeny_sql",
        json!({"world_id": "default", "sql": sql}),
    )
    .await;
    assert!(!is_error, "{text}");
    assert_eq!(fake.get(|s| s.sqls.clone()), [sql]);
    let body: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(
        body,
        json!({"columns": ["hash", "n"], "rows": [["ab", "5"]]})
    );
}

#[tokio::test]
async fn run_shadow_control_passes_the_request_fields() {
    let (server, fake) = server();
    let (is_error, text) = call(
        &server,
        "run_shadow_control",
        json!({"world_id": "default", "seed": 5, "ticks": 40}),
    )
    .await;
    assert!(!is_error, "{text}");
    let body: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(body["matches"], json!(true));
    assert_eq!(body["tick"], json!("7"));
    assert_eq!(body["live_hash"], json!("01".repeat(32)));
    assert_eq!(body["shadow_hash"], json!("02".repeat(32)));
    assert_eq!(body["live_genotypes"], json!(3));
    assert_eq!(body["shadow_genotypes"], json!(4));
    // A 64-bit seed as a decimal string is as good as a number, and `ticks` defaults to 0.
    let (is_error, _) = call(
        &server,
        "run_shadow_control",
        json!({"world_id": "default", "seed": "18446744073709551615"}),
    )
    .await;
    assert!(!is_error);
    let sent = fake.get(|s| s.shadow_requests.clone());
    assert_eq!((sent[0].seed, sent[0].ticks), (5, 40));
    assert_eq!((sent[1].seed, sent[1].ticks), (u64::MAX, 0));
}

#[tokio::test]
async fn bad_tool_arguments_are_tool_errors_and_make_no_call() {
    let (server, fake) = server();
    let cases = [
        ("query_phylogeny_sql", json!({"world_id": "default"})),
        (
            "query_phylogeny_sql",
            json!({"world_id": "default", "sql": "select 1", "limit": 5}),
        ),
        (
            "query_phylogeny_sql",
            json!({"world_id": "other", "sql": "select 1"}),
        ),
        ("run_shadow_control", json!({"world_id": "default"})),
        (
            "run_shadow_control",
            json!({"world_id": "default", "seed": "x"}),
        ),
        (
            "run_shadow_control",
            json!({"world_id": "default", "seed": -1}),
        ),
        (
            "run_shadow_control",
            json!({"world_id": "other", "seed": 1}),
        ),
        (
            "run_shadow_control",
            json!({"world_id": "default", "seed": 1, "extra": true}),
        ),
    ];
    for (name, arguments) in cases {
        let (is_error, text) = call(&server, name, arguments.clone()).await;
        assert!(is_error, "{name} {arguments}: {text}");
    }
    let (_, text) = call(
        &server,
        "query_phylogeny_sql",
        json!({"world_id": "other", "sql": "select 1"}),
    )
    .await;
    assert!(text.contains("`default`"), "names the valid id: {text}");
    // No arguments at all is a tool error too.
    let result = server
        .call("run_shadow_control", None, pending())
        .await
        .expect("result");
    assert_eq!(result.is_error, Some(true));
    assert!(fake.get(|s| s.sqls.is_empty() && s.shadow_requests.is_empty()));
}

#[tokio::test]
async fn an_unknown_tool_is_a_protocol_error() {
    let (server, _) = server();
    for name in ["fork_sandbox", "queue_perturbation", "propose_rule_pr", ""] {
        let err = server.call(name, None, pending()).await.expect_err(name);
        assert_eq!(err.code, ErrorData::invalid_params("", None).code);
    }
}

#[tokio::test]
async fn the_benchmark_tool_polls_once_per_call_and_never_waits() {
    let (server, fake) = server();
    fake.with(|s| s.health = Err(unavailable_with_retry("5")));
    let (is_error, text) = call(&server, "run_headless_benchmark", json!({})).await;
    assert!(!is_error, "running is a normal result: {text}");
    let body: Value = serde_json::from_str(&text).expect("json");
    assert_eq!(body["status"], json!("running"));
    assert_eq!(body["retry_after_seconds"], json!("5"));
    assert_eq!(fake.get(|s| s.health_calls), 1, "one RPC per tool call");

    fake.with(|s| s.health = Ok(complete_matrix()));
    let (is_error, tool_text) = call(&server, "run_headless_benchmark", json!({})).await;
    assert!(!is_error);
    // The tool and the resource build the same body from the same response.
    let resource = server
        .read("driftline://world/default/health", pending())
        .await
        .expect("read");
    let ResourceContents::TextResourceContents {
        text: resource_text,
        ..
    } = &resource.contents[0]
    else {
        panic!("text expected");
    };
    assert_eq!(&tool_text, resource_text);
    // No arguments at all, or `null`, is fine too.
    let result = server
        .call("run_headless_benchmark", None, pending())
        .await
        .expect("result");
    assert_eq!(result.is_error, Some(false));
}

#[tokio::test]
async fn the_benchmark_tool_refuses_every_argument() {
    let (server, fake) = server();
    for arguments in [
        json!({"seed": 1}),
        json!({"ticks": 1000}),
        json!({"rules_diff_toml": "[a]"}),
        json!({"seed": 1, "ticks": 2, "rules_diff_toml": ""}),
        json!({"anything": 1}),
    ] {
        let (is_error, text) = call(&server, "run_headless_benchmark", arguments.clone()).await;
        assert!(is_error, "{arguments}: {text}");
    }
    let (_, text) = call(&server, "run_headless_benchmark", json!({"ticks": 1000})).await;
    assert!(text.contains("ticks not supported yet"), "{text}");
    let (_, text) = call(&server, "run_headless_benchmark", json!({"anything": 1})).await;
    assert!(text.contains("takes no arguments"), "{text}");
    assert_eq!(
        fake.get(|s| s.health_calls),
        0,
        "never silently run with ignored arguments"
    );
}

#[tokio::test]
async fn every_failed_rpc_behind_a_tool_is_a_tool_error_with_code_and_message() {
    let (server, fake) = server();
    let failures = [
        (
            ErrorCode::DeadlineExceeded,
            "the query ran past its time limit",
        ),
        (
            ErrorCode::PermissionDenied,
            "only a SELECT statement is allowed",
        ),
        (
            ErrorCode::ResourceExhausted,
            "the query returned more rows than the limit",
        ),
        (
            ErrorCode::FailedPrecondition,
            "the shadow differs from the live run: tick 4, tile 2",
        ),
        (ErrorCode::Unavailable, "telemetry was lost"),
        (
            ErrorCode::Unimplemented,
            "run_headless_sweep is not implemented yet",
        ),
        // No service returns this today; the path is tested with the fake only.
        (
            ErrorCode::FailedPrecondition,
            "ledger violation: carbon created from nothing",
        ),
        (
            ErrorCode::Unavailable,
            "transport error: connection refused",
        ),
    ];
    for (code, message) in failures {
        let error = BackendError::new(code, message);
        fake.with(|s| {
            s.sql = Err(error.clone());
            s.shadow = Err(error.clone());
            s.health = Err(error.clone());
        });
        for (name, arguments) in [
            (
                "query_phylogeny_sql",
                json!({"world_id": "default", "sql": "select 1"}),
            ),
            (
                "run_shadow_control",
                json!({"world_id": "default", "seed": 1}),
            ),
            ("run_headless_benchmark", json!({})),
        ] {
            let (is_error, text) = call(&server, name, arguments).await;
            assert!(is_error, "{name} {code:?}");
            assert_eq!(text, format!("{}: {message}", code.as_str()), "{name}");
        }
    }
}

#[tokio::test]
async fn an_unreachable_endpoint_is_an_error_and_calls_work_again_once_it_is_back() {
    let (server, fake) = server();
    fake.with(|s| {
        s.epoch = Err(BackendError::new(
            ErrorCode::Unavailable,
            "connection refused",
        ));
    });
    server.ping().await.expect_err("down");
    let err = read(&server, "driftline://world/default/epoch")
        .await
        .expect_err("down");
    assert!(err.message.contains("connection refused"));
    fake.with(|s| s.epoch = Ok(()));
    server.ping().await.expect("back");
    read(&server, "driftline://world/default/epoch")
        .await
        .expect("back");
}

fn limits() -> Limits {
    Limits {
        call: Duration::from_secs(60),
        shadow: Duration::from_secs(600),
    }
}

#[tokio::test(start_paused = true)]
async fn a_call_past_its_limit_is_reported_as_a_client_timeout_and_dropped() {
    let fake = Fake::default();
    fake.with(|s| s.hang = true);
    let server = DriftlineServer::new(fake.clone(), limits());
    let started = tokio::time::Instant::now();
    let (is_error, text) = call(
        &server,
        "query_phylogeny_sql",
        json!({"world_id": "default", "sql": "select 1"}),
    )
    .await;
    assert!(is_error);
    assert!(
        text.starts_with("client timeout: QueryPhylogenySql had no answer after 60 s"),
        "{text}"
    );
    assert_eq!(started.elapsed(), Duration::from_secs(60));
    assert!(fake.dropped.load(Ordering::SeqCst), "the RPC was dropped");

    // A shadow run has ten times longer.
    let started = tokio::time::Instant::now();
    let (is_error, text) = call(
        &server,
        "run_shadow_control",
        json!({"world_id": "default", "seed": 1}),
    )
    .await;
    assert!(is_error);
    assert!(
        text.starts_with("client timeout: RunShadowControl had no answer after 600 s"),
        "{text}"
    );
    assert_eq!(started.elapsed(), Duration::from_secs(600));

    // A resource read has the 60 s limit, as an error for that read.
    let started = tokio::time::Instant::now();
    let err = read(&server, "driftline://world/default/epoch")
        .await
        .expect_err("timeout");
    assert!(err.message.contains("client timeout"), "{}", err.message);
    assert_eq!(started.elapsed(), Duration::from_secs(60));
    let err = server.ping().await.expect_err("timeout");
    assert!(err.to_string().contains("GetStateHash"));
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_request_drops_the_rpc() {
    let fake = Fake::default();
    fake.with(|s| s.hang = true);
    let server = DriftlineServer::new(fake.clone(), limits());
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    let calling = tokio::spawn({
        let server = server.clone();
        async move {
            server
                .call("run_headless_benchmark", None, async {
                    let _ = cancelled.await;
                })
                .await
                .expect("a result")
        }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!fake.dropped.load(Ordering::SeqCst), "still running");
    cancel.send(()).expect("send");
    let (is_error, text) = text_of(&calling.await.expect("task"));
    assert!(is_error);
    assert!(text.starts_with("cancelled:"), "{text}");
    assert!(fake.dropped.load(Ordering::SeqCst), "the RPC was dropped");

    // A resource read is cancelled the same way.
    fake.dropped.store(false, Ordering::SeqCst);
    let err = server
        .read("driftline://world/default/epoch", std::future::ready(()))
        .await
        .expect_err("cancelled");
    assert!(err.message.contains("cancelled"), "{}", err.message);
}
