#!/usr/bin/env bash
# Runs the whole test suite under coverage instrumentation and fails if line coverage
# of the workspace's own code (crates/*/src) is below the floor. Test, example and
# bench files are not counted, and neither are unit tests: they live in their own
# `tests.rs` files (e.g. src/rules/tests.rs), which are excluded by name, so the floor
# measures library code only. Extra arguments go to cargo llvm-cov, e.g. --html.
set -euo pipefail

floor=95

if ! command -v cargo-llvm-cov >/dev/null; then
    echo "coverage.sh needs cargo-llvm-cov:"
    echo "  rustup component add llvm-tools-preview"
    echo "  cargo install cargo-llvm-cov --locked --version 0.9.2"
    exit 1
fi

cd "$(dirname "$0")/.."
cargo llvm-cov --workspace --locked --fail-under-lines "$floor" \
    --ignore-filename-regex '(^|/)tests\.rs$' "$@"
