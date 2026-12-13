#!/usr/bin/env bash
# Fails if driftline-core has a platform-specific code path: a cfg on the target
# (target_arch, target_os, ...), the unix/windows shorthands, or a per-target table in
# Cargo.toml. cfg(test) and cfg(debug_assertions) are fine. Clippy has no lint for cfg
# attributes, so this is a text scan of the whole crate; it also matches comments and
# strings, which keeps it simple and strict. Exits 1 on a hit and 2 if the scan cannot run.
# Usage: check-no-platform-cfg.sh [crate-dir]
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
dir="${1:-$root/crates/driftline-core}"
[ -f "$dir/Cargo.toml" ] || { echo "FAIL: $dir is not a crate directory"; exit 2; }

status=0
hits="$(grep -rnE \
    -e '\btarget_(arch|feature|os|family|env|abi|endian|pointer_width|vendor|has_atomic)\b' \
    -e '\bcfg(_attr)?!?\(.*\b(unix|windows)\b' \
    -e '^\[target\.' \
    "$dir")" || status=$?
case "$status" in
    0)
        echo "FAIL: platform-specific code paths in $dir:"
        echo "$hits"
        exit 1
        ;;
    1) echo "ok   no platform-specific cfg in $dir" ;;
    *)
        echo "FAIL: could not scan $dir"
        exit 2
        ;;
esac
