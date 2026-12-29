//! The Tools: `query_phylogeny_sql`, `run_shadow_control` and `run_headless_benchmark`. Each
//! is one RPC; the arguments are checked here and otherwise passed on unchanged.

use rmcp::model::{JsonObject, Tool};
use serde::{Deserialize, Deserializer, de::Error as _};
use serde_json::json;

use crate::resources::{WORLD_ID, hex};
use driftline_proto::v1::{QueryPhylogenySqlResponse, RunShadowControlResponse};

/// Name of the SQL tool.
pub const QUERY: &str = "query_phylogeny_sql";
/// Name of the shadow-control tool.
pub const SHADOW: &str = "run_shadow_control";
/// Name of the benchmark tool.
pub const BENCHMARK: &str = "run_headless_benchmark";

/// A checked tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// `QueryPhylogenySql` with this SQL.
    Query(String),
    /// `RunShadowControl` with this seed and tick limit (0 is the latest published tick).
    Shadow {
        /// The seed `serve` hosts.
        seed: u64,
        /// Ticks to cover, or 0.
        ticks: u64,
    },
    /// One `GetHealthMatrix` call.
    Benchmark,
}

/// Why a call's arguments are refused. It reaches the agent as a tool error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

/// A 64-bit integer given as a JSON number or as a decimal string.
fn u64_arg<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Number {
        Int(u64),
        Text(String),
    }
    match Number::deserialize(d)? {
        Number::Int(n) => Ok(n),
        Number::Text(t) => t.parse().map_err(D::Error::custom),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QueryArgs {
    world_id: String,
    sql: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShadowArgs {
    world_id: String,
    #[serde(deserialize_with = "u64_arg")]
    seed: u64,
    #[serde(default, deserialize_with = "u64_arg")]
    ticks: u64,
}

fn check_world(world_id: &str) -> Result<(), Refused> {
    if world_id == WORLD_ID {
        Ok(())
    } else {
        Err(Refused(format!(
            "no world `{world_id}`; the only world is `{WORLD_ID}`"
        )))
    }
}

fn arguments<T: serde::de::DeserializeOwned>(name: &str, args: JsonObject) -> Result<T, Refused> {
    serde_json::from_value(serde_json::Value::Object(args))
        .map_err(|e| Refused(format!("invalid arguments for {name}: {e}")))
}

/// Checks the arguments of the tool `name`. `None` is an unknown tool.
#[must_use]
pub fn parse(name: &str, args: Option<JsonObject>) -> Option<Result<Call, Refused>> {
    let args = args.unwrap_or_default();
    Some(match name {
        QUERY => arguments::<QueryArgs>(name, args)
            .and_then(|a| check_world(&a.world_id).map(|()| Call::Query(a.sql))),
        SHADOW => arguments::<ShadowArgs>(name, args).and_then(|a| {
            check_world(&a.world_id)?;
            Ok(Call::Shadow {
                seed: a.seed,
                ticks: a.ticks,
            })
        }),
        BENCHMARK => benchmark_call(&args),
        _ => return None,
    })
}

/// `run_headless_benchmark` takes no arguments: `GetHealthMatrix` accepts none, so an
/// argument is refused and never silently ignored.
fn benchmark_call(args: &JsonObject) -> Result<Call, Refused> {
    if args.is_empty() {
        return Ok(Call::Benchmark);
    }
    let unsupported = ["seed", "ticks", "rules_diff_toml"]
        .into_iter()
        .filter(|k| args.contains_key(*k))
        .collect::<Vec<_>>();
    Err(Refused(if unsupported.is_empty() {
        format!("{BENCHMARK} takes no arguments")
    } else {
        format!(
            "{} not supported yet: {BENCHMARK} takes no arguments and always runs the benchmark protocol the server was started with",
            unsupported.join(", ")
        )
    }))
}

fn schema(value: &serde_json::Value) -> JsonObject {
    value.as_object().cloned().unwrap_or_default()
}

/// The tools with their input schemas.
#[must_use]
pub fn definitions() -> Vec<Tool> {
    let world = json!({
        "type": "string",
        "description": format!("The world id. The only world is `{WORLD_ID}`."),
    });
    vec![
        Tool::new(
            QUERY,
            "Runs one read-only SELECT over the phylogeny telemetry (genotype tree, census, \
             events) and returns its columns and rows as text. The server rejects anything that \
             is not a SELECT and enforces row, memory and time limits; a rejection or a limit \
             comes back as a tool error that names the Connect code.",
            schema(&json!({
                "type": "object",
                "properties": {
                    "world_id": world,
                    "sql": {"type": "string", "description": "A single SELECT statement."},
                },
                "required": ["world_id", "sql"],
            })),
        ),
        Tool::new(
            SHADOW,
            "Replays the live run's demographic tape with selection removed (a neutral shadow \
             control) and reports whether the shadow's population counts match on every tape \
             row. A single call: a run longer than the client's timeout ends in a client timeout error even if \
             the server is still working.",
            schema(&json!({
                "type": "object",
                "properties": {
                    "world_id": world,
                    "seed": {
                        "type": ["integer", "string"],
                        "description": "The seed the server hosts, as a number or a decimal string.",
                    },
                    "ticks": {
                        "type": ["integer", "string"],
                        "description": "Ticks to cover; 0 or absent is the latest published tick.",
                    },
                },
                "required": ["world_id", "seed"],
            })),
        ),
        Tool::new(
            BENCHMARK,
            "Polls the health benchmark. The first call starts it. It never waits: it returns \
             status `running` with `retry_after_seconds` while the job runs, so call it again \
             after that many seconds, or status `complete` with the matrix, its provenance and \
             its verdicts. A full protocol run takes about an hour of single-core work. Takes no \
             arguments yet (seed, ticks and rules_diff_toml are refused). In `matrix`, 64-bit \
             integers are plain JSON numbers; elsewhere they are decimal strings. A `NonProtocol` \
             result is never a score.",
            schema(&json!({"type": "object", "properties": {}})),
        ),
    ]
}

/// The text a query result is returned as.
#[must_use]
pub fn query_body(response: &QueryPhylogenySqlResponse) -> String {
    let rows = response
        .rows
        .iter()
        .map(|row| &row.cells)
        .collect::<Vec<_>>();
    json!({"columns": response.columns, "rows": rows}).to_string()
}

/// The text a shadow-control result is returned as.
#[must_use]
pub fn shadow_body(response: &RunShadowControlResponse) -> String {
    json!({
        "matches": response.matches,
        "first_mismatch": response.first_mismatch,
        "tick": response.tick.to_string(),
        "live_hash": hex(&response.live_hash),
        "shadow_hash": hex(&response.shadow_hash),
        "live_genotypes": response.live_genotypes,
        "shadow_genotypes": response.shadow_genotypes,
    })
    .to_string()
}

#[cfg(test)]
mod tests;
