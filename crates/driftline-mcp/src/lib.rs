//! `driftline-mcp`: an MCP server over stdio that lets a local agent read the live state of a
//! `driftline-cli serve` world and run experiments on it (design doc section 5.5).
//!
//! It has no simulation logic. Every Resource read and every Tool call is one call to a
//! method of `serve`, through the [`Backend`] seam, and nothing is cached here.
//!
//! Failures. A failed RPC behind a Tool is a tool-level error (`is_error`) with the Connect
//! code and the server's message, so an agent can read it. A failed Resource read is an MCP
//! error for that read only. A client time limit is reported as one, and cancelling the MCP
//! request drops the RPC.

mod backend;
mod error;
pub mod resources;
pub mod tools;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use rmcp::RoleServer;
use rmcp::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorData,
    Implementation, JsonObject, ListResourceTemplatesResult, ListResourcesResult, ListToolsResult,
    PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
    Resource, ResourceContents, ResourceTemplate, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;

pub use backend::{Backend, ConnectBackend};
pub use error::{BackendError, CallError, Failure};

use resources::{EPOCH_URI, GENOME_TEMPLATE, HEALTH_URI, MIME, Target, UriError};
use tools::Call;

/// The address `driftline-cli serve` listens on when it is not given `--listen`.
pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8650";

/// Client time limits.
///
/// The limit for a call must be longer than the server's own limits, so that the server's
/// error arrives first: the SQL store's timeout is 5 s, so 60 s is enough. A run of
/// `RunShadowControl` is one call and gets 600 s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Every call except a shadow run.
    pub call: Duration,
    /// `RunShadowControl`.
    pub shadow: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            call: Duration::from_secs(60),
            shadow: Duration::from_secs(600),
        }
    }
}

/// The MCP server: Resources and Tools over a [`Backend`].
pub struct DriftlineServer<B> {
    backend: Arc<B>,
    limits: Limits,
}

impl<B> Clone for DriftlineServer<B> {
    fn clone(&self) -> Self {
        Self {
            backend: Arc::clone(&self.backend),
            limits: self.limits,
        }
    }
}

/// Runs `rpc` under a time limit, and drops it as soon as `cancel` completes.
async fn limited<T>(
    call: &'static str,
    limit: Duration,
    cancel: impl Future<Output = ()>,
    rpc: impl Future<Output = Result<T, BackendError>>,
) -> Result<T, CallError> {
    tokio::select! {
        () = cancel => Err(CallError::Cancelled),
        done = tokio::time::timeout(limit, rpc) => match done {
            Ok(result) => result.map_err(CallError::Backend),
            Err(_) => Err(CallError::TimedOut { call, limit }),
        },
    }
}

fn text_resource(uri: &str, body: String) -> ReadResourceResult {
    // ttl 0: a client must read again, because every read is a fresh RPC.
    ReadResourceResult::new(vec![ResourceContents::text(body, uri).with_mime_type(MIME)])
        .with_ttl_ms(0)
}

fn tool_result(outcome: Result<String, Failure>) -> CallToolResult {
    match outcome {
        Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(e.to_string())]),
    }
}

impl<B: Backend> DriftlineServer<B> {
    /// A server over `backend` with the given time limits.
    pub fn new(backend: B, limits: Limits) -> Self {
        Self {
            backend: Arc::new(backend),
            limits,
        }
    }

    /// Reads one resource with one fresh RPC. `cancel` completing drops the RPC.
    ///
    /// # Errors
    /// An MCP error for this read only: not found for an unknown URI, world or genome,
    /// invalid params for a bad hash, internal for a failed call.
    pub async fn read(
        &self,
        uri: &str,
        cancel: impl Future<Output = ()>,
    ) -> Result<ReadResourceResult, ErrorData> {
        let target = resources::parse_uri(uri).map_err(|e| match e {
            UriError::NotFound(message) => ErrorData::resource_not_found(message, None),
            UriError::BadHash(message) => ErrorData::invalid_params(message, None),
        })?;
        let call = self.limits.call;
        let failed = |e: CallError| ErrorData::internal_error(e.to_string(), None);
        let body = match target {
            Target::Epoch => {
                let response = limited("GetStateHash", call, cancel, self.backend.get_state_hash())
                    .await
                    .map_err(failed)?;
                resources::epoch_body(&response)
            }
            Target::Health => {
                let response = limited(
                    "GetHealthMatrix",
                    call,
                    cancel,
                    self.backend.get_health_matrix(),
                )
                .await;
                resources::health_body(response)
                    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?
            }
            Target::Genome(hash) => {
                let response = limited(
                    "GetGenomeByHash",
                    call,
                    cancel,
                    self.backend.get_genome_by_hash(hash.to_vec()),
                )
                .await
                .map_err(|e| match e {
                    CallError::Backend(BackendError {
                        code: connectrpc::ErrorCode::NotFound,
                        message,
                        ..
                    }) => ErrorData::resource_not_found(message, None),
                    e => failed(e),
                })?;
                resources::genome_body(&hash, &response)
            }
        };
        Ok(text_resource(uri, body))
    }

    /// Calls one tool. A failure of the call is a tool-level error in the result. `cancel`
    /// completing drops the RPC.
    ///
    /// # Errors
    /// An MCP error only for an unknown tool.
    pub async fn call(
        &self,
        name: &str,
        arguments: Option<JsonObject>,
        cancel: impl Future<Output = ()>,
    ) -> Result<CallToolResult, ErrorData> {
        let checked = tools::parse(name, arguments)
            .ok_or_else(|| ErrorData::invalid_params(format!("no tool named `{name}`"), None))?;
        let call = match checked {
            Ok(call) => call,
            Err(tools::Refused(message)) => return Ok(tool_result(Err(Failure::Bad(message)))),
        };
        let Limits {
            call: limit,
            shadow,
        } = self.limits;
        let outcome = match call {
            Call::Query(sql) => limited(
                "QueryPhylogenySql",
                limit,
                cancel,
                self.backend.query_phylogeny_sql(sql),
            )
            .await
            .map(|r| tools::query_body(&r))
            .map_err(Failure::Call),
            Call::Shadow { seed, ticks } => {
                let request = driftline_proto::v1::RunShadowControlRequest {
                    seed,
                    ticks,
                    ..Default::default()
                };
                limited(
                    "RunShadowControl",
                    shadow,
                    cancel,
                    self.backend.run_shadow_control(request),
                )
                .await
                .map(|r| tools::shadow_body(&r))
                .map_err(Failure::Call)
            }
            Call::Benchmark => {
                let response = limited(
                    "GetHealthMatrix",
                    limit,
                    cancel,
                    self.backend.get_health_matrix(),
                )
                .await;
                resources::health_body(response)
            }
        };
        Ok(tool_result(outcome))
    }

    /// One `GetStateHash` call, to check that `serve` answers.
    ///
    /// # Errors
    /// Why the call failed, or that it timed out.
    pub async fn ping(&self) -> Result<(), CallError> {
        limited(
            "GetStateHash",
            self.limits.call,
            std::future::pending(),
            self.backend.get_state_hash(),
        )
        .await
        .map(|_| ())
    }
}

// The trait wants a future from every method, even the ones that await nothing.
#[allow(clippy::unused_async_trait_impl)]
impl<B: Backend> ServerHandler for DriftlineServer<B> {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_resources()
                .enable_tools()
                .build(),
        )
        .with_server_info(Implementation::new(
            "driftline-mcp",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(
            "Reads and experiments on one Driftline world served by `driftline-cli serve`. \
             Resources are read-only and live; Tools call the experiment service. \
             `run_headless_benchmark` must be polled.",
        )
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(vec![
            Resource::new(EPOCH_URI, "epoch")
                .with_description(
                    "The tick and the state hash of the world (a fresh call per read). Epoch \
                     details are not served yet, so `epoch` is null.",
                )
                .with_mime_type(MIME),
            Resource::new(HEALTH_URI, "health")
                .with_description(
                    "The health matrix. The first read starts the benchmark job if none has \
                     run; while it runs the body is `status: running` with a retry hint, so read \
                     again later. In `matrix`, 64-bit integers are plain JSON numbers; elsewhere \
                     they are decimal strings. Provenance and verdicts are separate fields: a \
                     `NonProtocol` result is never a score.",
                )
                .with_mime_type(MIME),
        ]))
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        Ok(ListResourceTemplatesResult::with_all_items(vec![
            ResourceTemplate::new(GENOME_TEMPLATE, "genome")
                .with_description(
                    "A genome by its BLAKE3 hash (64 hex digits), as the hex of its canonical \
                     encoding. A genotype hash comes from a `query_phylogeny_sql` result.",
                )
                .with_mime_type(MIME),
        ]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let read = self.read(&request.uri, context.ct.cancelled()).await?;
        Ok(read.into())
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools::definitions()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let result = self
            .call(&request.name, request.arguments, context.ct.cancelled())
            .await?;
        Ok(result.into())
    }
}

/// What `driftline-mcp` prints to stderr after a usage error.
pub const USAGE: &str = "usage: driftline-mcp [--endpoint URL]\n\
    \n\
    Serves MCP over stdio for a local agent. --endpoint is the http URL of a running\n\
    `driftline-cli serve` (default http://127.0.0.1:8650).";

/// The command line, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The `serve` endpoint.
    pub endpoint: http::Uri,
}

/// Reads the command line (without the program name).
///
/// # Errors
/// A message for a usage error: an unknown or repeated flag, a missing value, or a URL that is
/// not a plain `http://host:port`.
pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Config, String> {
    let mut args = args.into_iter();
    let mut endpoint = None;
    while let Some(flag) = args.next() {
        if flag != "--endpoint" {
            return Err(format!("unknown argument `{flag}`"));
        }
        let value = args.next().ok_or("--endpoint needs a URL")?;
        if endpoint.replace(value).is_some() {
            return Err("--endpoint given twice".into());
        }
    }
    let text = endpoint.as_deref().unwrap_or(DEFAULT_ENDPOINT);
    let uri: http::Uri = text
        .parse()
        .map_err(|e| format!("`{text}` is not a URL: {e}"))?;
    if uri.scheme_str() != Some("http") || uri.authority().is_none() {
        return Err(format!(
            "`{text}` is not an http URL like http://127.0.0.1:8650 (https is not supported)"
        ));
    }
    Ok(Config { endpoint: uri })
}

#[cfg(test)]
mod tests;
