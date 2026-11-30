#!/usr/bin/env bash
# Proves each determinism gate bites. Every fixture in ci/lint-fixtures/ breaks one
# rule; it replaces driftline-core's lib.rs in a scratch copy of the workspace, and
# this script fails unless clippy rejects it with the lint named on its first line.
# It also checks that the overflow test fails when overflow checks are turned off.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
# One shared target dir so dependencies build once, not once per fixture.
export CARGO_TARGET_DIR="$root/target/lint-fixtures"

cp -R "$root/Cargo.toml" "$root/Cargo.lock" "$root/rust-toolchain.toml" "$root/crates" "$scratch/"
cd "$scratch"

failed=0
for fixture in "$root"/ci/lint-fixtures/*.rs; do
    name="$(basename "$fixture")"
    expect="$(sed -n '1s|^// expect: ||p' "$fixture")"
    if [ -z "$expect" ]; then
        echo "FAIL $name: first line must be '// expect: <lint>'"
        failed=1
        continue
    fi
    cp "$fixture" crates/driftline-core/src/lib.rs
    if out="$(cargo clippy --quiet -p driftline-core --lib --message-format=json 2>&1)"; then
        echo "FAIL $name: clippy passed, expected $expect"
        failed=1
    elif ! grep -qF "\"code\":\"$expect\"" <<<"$out"; then
        echo "FAIL $name: clippy failed, but not with $expect"
        failed=1
    else
        echo "ok   $name: rejected by $expect"
    fi
done

cd "$root"
if cargo test --quiet --release -p driftline-core --test overflow \
    --config 'profile.release.overflow-checks=false' >/dev/null 2>&1; then
    echo "FAIL overflow: the test passed with overflow checks off"
    failed=1
else
    echo "ok   overflow: the test fails with overflow checks off"
fi

exit "$failed"
