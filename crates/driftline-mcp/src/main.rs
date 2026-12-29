//! The `driftline-mcp` binary: MCP over stdio. Only MCP messages go to stdout; logs and
//! errors go to stderr.

use std::process::ExitCode;

use driftline_mcp::{ConnectBackend, DriftlineServer, Limits, USAGE, parse_args};
use rmcp::ServiceExt;

fn main() -> ExitCode {
    let config = match parse_args(std::env::args().skip(1)) {
        Ok(config) => config,
        Err(message) => {
            eprintln!("driftline-mcp: {message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("driftline-mcp: cannot start the async runtime: {e}");
            return ExitCode::from(1);
        }
    };
    runtime.block_on(async {
        let server = DriftlineServer::new(
            ConnectBackend::new(config.endpoint.clone()),
            Limits::default(),
        );
        // Later outages are per-call errors; only a server that never answered stops us.
        if let Err(e) = server.ping().await {
            eprintln!(
                "driftline-mcp: cannot reach `driftline-cli serve` at {}: {e}",
                config.endpoint
            );
            return ExitCode::from(1);
        }
        let running = match server.serve(rmcp::transport::stdio()).await {
            Ok(running) => running,
            Err(e) => {
                eprintln!("driftline-mcp: cannot start the MCP session: {e}");
                return ExitCode::from(1);
            }
        };
        match running.waiting().await {
            Ok(_) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("driftline-mcp: the MCP session failed: {e}");
                ExitCode::from(1)
            }
        }
    })
}
