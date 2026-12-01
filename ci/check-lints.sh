#!/usr/bin/env bash
# Proves each determinism gate bites. Every fixture in ci/lint-fixtures/ breaks one
# rule; it replaces driftline-core's lib.rs in a scratch copy of the workspace, and
# this script fails unless clippy rejects it with the lint named on its first line.
# It also checks that each overflow test fails when the setting it relies on is off.
set -euo pipefail

command -v jq >/dev/null || { echo "check-lints.sh needs jq"; exit 1; }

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
    elif ! grep '^{' <<<"$out" | jq -e --arg code "$expect" -s \
        'any(.[]; .reason == "compiler-message" and .message.level == "error" and .message.code.code == $code)' \
        >/dev/null; then
        echo "FAIL $name: clippy failed, but not with $expect as an error"
        failed=1
    else
        echo "ok   $name: rejected by $expect"
    fi
done

cd "$root"
# Turning a profile setting off must make exactly the tests that rely on it fail,
# so a build error or a typo in --config cannot pass for a real result.
# overflow-checks guards primitive integer arithmetic (and Fx/Wide add, which uses it);
# debug-assertions guards the fixed crate's multiply, divide and from_num.
check_overflow() {
    local setting="$1"
    shift
    local out
    out="$(cargo test --release -p driftline-core --test overflow \
        --config "profile.release.$setting=false" 2>&1 || true)"
    local failing
    failing="$(sed -n 's/^test \([a-z_]*\) - should panic \.\.\. FAILED$/\1/p' <<<"$out" | sort | tr '\n' ' ')"
    local want
    want="$(printf '%s\n' "$@" | sort | tr '\n' ' ')"
    if [ "$failing" = "$want" ]; then
        echo "ok   overflow: with $setting off, exactly these fail: $want"
    else
        echo "FAIL overflow: with $setting off, expected [$want] to fail, got [$failing]"
        failed=1
    fi
}
check_overflow overflow-checks integer_overflow_panics fx_add_overflow_panics
check_overflow debug-assertions fx_mul_overflow_panics fx_div_overflow_panics \
    fx_from_num_overflow_panics wide_mul_overflow_panics

exit "$failed"
