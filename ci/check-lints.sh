#!/usr/bin/env bash
# Proves each determinism gate bites. Every fixture in ci/lint-fixtures/ breaks one
# rule; it replaces driftline-core's lib.rs in a scratch copy of the workspace, and
# this script fails unless clippy rejects it with the lint named on its first line.
# A fixture that names ci/check-no-platform-cfg.sh instead must be rejected by that scan.
# It also checks that the primitive-integer overflow test fails when overflow-checks is off.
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
    if [ "$expect" = "ci/check-no-platform-cfg.sh" ]; then
        # Exit status 1 is a hit; anything else means the scan passed or could not run.
        status=0
        "$root/$expect" "$scratch/crates/driftline-core" >/dev/null || status=$?
        if [ "$status" -eq 1 ]; then
            echo "ok   $name: rejected by $expect"
        else
            echo "FAIL $name: $expect exited $status, expected 1"
            failed=1
        fi
        continue
    fi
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
# overflow-checks guards primitive integer arithmetic. Fx and Wide use explicit checked
# operations, so their overflow tests hold with the profile setting off too.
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
check_overflow overflow-checks integer_overflow_panics

exit "$failed"
