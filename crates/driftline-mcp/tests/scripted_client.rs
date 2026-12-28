//! The milestone's agent exit criterion, end to end: a scripted MCP client talks to the real
//! `driftline-mcp` binary, which talks to a real `driftline-cli serve`.
//!
//! It needs a `driftline-cli` built with `--features test-protocol`, whose path comes in
//! `DRIFTLINE_CLI_TEST_PROTOCOL_BIN`, so it is ignored in a plain `cargo test`. Run it with
//! `ci/mcp-e2e.sh`, which builds that binary into its own target directory.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, ReadResourceRequestParams, ResourceContents};
use rmcp::transport::TokioChildProcess;
use rmcp::transport::child_process::process_wrap::tokio::CommandWrap;
use serde_json::{Value, json};

const MCP_BIN: &str = env!("CARGO_BIN_EXE_driftline-mcp");
const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rules.toml");
const WORLD: &str = "default";
/// How long the benchmark may take before the test gives up.
const BENCHMARK_LIMIT: Duration = Duration::from_secs(300);

/// A started `serve`, killed when dropped.
struct Served(Child);

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts `serve` on a free port with a tiny benchmark, and returns it with its address.
fn start_serve(cli: &str) -> (Served, String) {
    let mut child = Command::new(cli)
        .args(["serve", RULES, "--seed", "1", "--listen", "127.0.0.1:0"])
        // Hidden flags of the test-protocol build: a tiny benchmark that is never scored.
        .args(["--ticks", "100", "--seeds", "3"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("start serve");
    let stdout = child.stdout.take().expect("piped");
    let served = Served(child);
    let mut line = String::new();
    BufReader::new(stdout)
        .read_line(&mut line)
        .expect("the address line");
    let addr = line
        .trim()
        .strip_prefix("listening on ")
        .unwrap_or_else(|| panic!("serve did not say where it listens: {line:?}"))
        .to_owned();
    (served, addr)
}

fn text_json(result: &rmcp::model::CallToolResult) -> Value {
    let block = result.content.first().expect("a block");
    serde_json::from_str(&block.as_text().expect("text").text).expect("JSON text")
}

async fn read_json(
    client: &rmcp::service::RunningService<rmcp::RoleClient, ()>,
    uri: &str,
) -> Value {
    let read = client
        .read_resource(ReadResourceRequestParams::new(uri))
        .await
        .expect("read");
    let ResourceContents::TextResourceContents { text, .. } = &read.contents[0] else {
        panic!("text expected");
    };
    serde_json::from_str(text).expect("JSON body")
}

// One scripted scenario, read top to bottom.
#[allow(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a test-protocol driftline-cli: run ci/mcp-e2e.sh, which builds it and sets DRIFTLINE_CLI_TEST_PROTOCOL_BIN"]
async fn an_agent_runs_a_benchmark_a_shadow_control_and_a_query() {
    let cli = std::env::var("DRIFTLINE_CLI_TEST_PROTOCOL_BIN").expect(
        "DRIFTLINE_CLI_TEST_PROTOCOL_BIN names the test-protocol driftline-cli; run ci/mcp-e2e.sh",
    );
    let (_served, addr) = start_serve(&cli);
    let command = CommandWrap::with_new(MCP_BIN, |c| {
        c.arg("--endpoint").arg(format!("http://{addr}"));
    });
    let client =
        ().serve(TokioChildProcess::new(command).expect("start driftline-mcp"))
            .await
            .expect("initialize");

    // It lists Resources and Tools.
    let resources = client.list_all_resources().await.expect("resources");
    assert_eq!(resources.len(), 2, "epoch and health: {resources:?}");
    let templates = client
        .list_resource_templates(None)
        .await
        .expect("templates");
    assert_eq!(templates.resource_templates.len(), 1);
    let tools = client.list_all_tools().await.expect("tools");
    assert_eq!(tools.len(), 3);

    // It reads the epoch twice and sees the tick advance.
    let epoch = format!("driftline://world/{WORLD}/epoch");
    let first = read_json(&client, &epoch).await;
    let first_tick: u64 = first["tick"]
        .as_str()
        .expect("tick string")
        .parse()
        .expect("tick");
    let mut advanced = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let next = read_json(&client, &epoch).await;
        if next["tick"]
            .as_str()
            .expect("tick")
            .parse::<u64>()
            .expect("tick")
            > first_tick
        {
            advanced = true;
            break;
        }
    }
    assert!(advanced, "the tick never advanced past {first_tick}");

    // It polls the benchmark until the matrix arrives.
    let started = Instant::now();
    let benchmark = loop {
        let result = client
            .call_tool(CallToolRequestParams::new("run_headless_benchmark"))
            .await
            .expect("call");
        assert_eq!(result.is_error, Some(false), "{result:?}");
        let body = text_json(&result);
        match body["status"].as_str() {
            Some("complete") => break body,
            Some("running") => assert_eq!(body["retry_after_seconds"], json!("5")),
            other => panic!("unexpected status {other:?}"),
        }
        assert!(
            started.elapsed() < BENCHMARK_LIMIT,
            "the benchmark did not finish in time"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    // A test-protocol run is never a score.
    assert_eq!(benchmark["provenance"], json!("NonProtocol"));
    assert_eq!(benchmark["adaptive_verdict"], json!("NotScored"));
    assert_eq!(benchmark["non_plateau_verdict"], json!("NotScored"));
    assert_eq!(benchmark["ticks"], json!("100"));

    // The health resource gives the same matrix.
    let health = read_json(&client, &format!("driftline://world/{WORLD}/health")).await;
    assert_eq!(health["status"], json!("complete"));
    assert_eq!(health["matrix"], benchmark["matrix"]);

    // It runs a shadow control against the live tape.
    let shadow = client
        .call_tool(
            CallToolRequestParams::new("run_shadow_control").with_arguments(
                json!({"world_id": WORLD, "seed": 1})
                    .as_object()
                    .cloned()
                    .expect("object"),
            ),
        )
        .await
        .expect("call");
    assert_eq!(shadow.is_error, Some(false), "{shadow:?}");
    assert_eq!(text_json(&shadow)["matches"], json!(true));

    // It queries for a genotype hash, then reads that genome.
    let query = client
        .call_tool(CallToolRequestParams::new("query_phylogeny_sql").with_arguments(
            json!({
                "world_id": WORLD,
                "sql": "SELECT lower(hex(hash)) FROM genotypes ORDER BY origin_tick DESC, genotype LIMIT 1",
            })
            .as_object()
            .cloned()
            .expect("object"),
        ))
        .await
        .expect("call");
    assert_eq!(query.is_error, Some(false), "{query:?}");
    let rows = text_json(&query)["rows"].clone();
    let hash = rows[0][0].as_str().expect("a hash").to_owned();
    assert_eq!(hash.len(), 64, "{hash}");
    let genome = read_json(&client, &format!("driftline://genome/{hash}")).await;
    assert_eq!(genome["blake3_hash"], json!(hash));
    assert_ne!(genome["genome"].as_str().expect("hex"), "");

    // A statement that is not a SELECT is a tool error, not a protocol error.
    let rejected = client
        .call_tool(
            CallToolRequestParams::new("query_phylogeny_sql").with_arguments(
                json!({"world_id": WORLD, "sql": "DELETE FROM genotypes"})
                    .as_object()
                    .cloned()
                    .expect("object"),
            ),
        )
        .await
        .expect("a tool result");
    assert_eq!(rejected.is_error, Some(true));
    let text = &rejected.content[0].as_text().expect("text").text;
    assert!(text.starts_with("permission_denied:"), "{text}");

    client.cancel().await.expect("stop");
}
