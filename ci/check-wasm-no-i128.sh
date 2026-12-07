#!/usr/bin/env bash
# Fails if the wasm32 build of driftline-core pulls in 128-bit arithmetic.
# wasm has no i128 type, so rustc lowers it to compiler-builtins calls (__multi3, ...).
# LTO drops unused dependency code; the name section is kept so functions are visible by name.
# clippy.toml also bans i128/u128 in core source; this checks the compiled output.
# Only code the harness reaches survives LTO, so every Fx/Wide operation must be called
# from tests/common/harness.rs to be covered. Rules parsing is deliberately left out:
# the toml/serde stack uses 128-bit integers, which is fine off the hot path.
# The harness restores a checkpoint, so zstd is built too: that needs a clang that targets wasm32.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
CARGO_PROFILE_RELEASE_STRIP=none CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_LTO=true \
    cargo build --locked -p driftline-core --example checksum \
    --target wasm32-unknown-unknown --release
wasm="target/wasm32-unknown-unknown/release/examples/checksum.wasm"

# Guard against a stripped module, which would make the scan below pass vacuously.
grep -aq 'checksum' "$wasm" || { echo "FAIL: $wasm has no names to scan"; exit 1; }

pattern='i128|u128|__(multi3|muloti4|divti3|udivti3|modti3|umodti3|udivmodti4|ashlti3|ashrti3|lshrti3)'
if hits="$(grep -aoE "$pattern" "$wasm" | sort -u)"; then
    echo "FAIL: 128-bit arithmetic in $wasm:"
    echo "$hits"
    exit 1
fi
echo "ok   no 128-bit arithmetic in $wasm"
