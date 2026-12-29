#!/usr/bin/env bash
# The scripted MCP client, end to end: builds a `driftline-cli` with the test-only
# `test-protocol` feature into its own target directory (so a normal build is never replaced
# and the feature never reaches a release build), then runs tests/scripted_client.rs of
# driftline-mcp against it. A matrix from that build is non-protocol and never scored.
#
# Needs `buf` on PATH, as every build of driftline-proto does. It never downloads it.
set -euo pipefail

cd "$(dirname "$0")/.."

if ! command -v buf >/dev/null; then
    echo "mcp-e2e.sh needs buf on PATH (driftline-proto's build script runs it)." >&2
    exit 1
fi

target="${MCP_E2E_TARGET_DIR:-target/mcp-e2e}"
cargo build -p driftline-cli --locked --features test-protocol --target-dir "$target"

DRIFTLINE_CLI_TEST_PROTOCOL_BIN="$PWD/$target/debug/driftline-cli" \
    cargo test -p driftline-mcp --locked --test scripted_client -- --ignored --nocapture
