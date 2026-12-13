#!/usr/bin/env bash
# Fails if driftline-core has a platform-specific code path: a cfg on the target
# (target_arch, target_os, ...), the unix/windows shorthands, or a per-target table or
# dotted key in Cargo.toml. cfg(test) and cfg(debug_assertions) are fine. Clippy has no
# lint for cfg attributes, so this is a text scan of the whole crate; it also matches
# comments and strings, which keeps it simple and strict. A cfg's parentheses are matched
# across lines, so a cfg(all(...)) that rustfmt wraps is still seen whole.
# Exits 1 on a hit and 2 if the scan cannot run.
# Usage: check-no-platform-cfg.sh [crate-dir]
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
dir="${1:-$root/crates/driftline-core}"
[ -f "$dir/Cargo.toml" ] || { echo "FAIL: $dir is not a crate directory"; exit 2; }

# grep exits 1 when nothing matches; only 2 and up mean the scan failed.
scan_grep() {
    local status=0
    grep -rnE "$@" "$dir" || status=$?
    [ "$status" -le 1 ] || return 2
}

# Each step returns on failure itself: errexit is off inside the $(scan) || ... below.
scan() {
    scan_grep -e '\btarget_(arch|feature|os|family|env|abi|endian|pointer_width|vendor|has_atomic)\b' || return 2
    # [target.'cfg(unix)'.dependencies] tables and target.'cfg(unix)'.dependencies.x = ... keys.
    scan_grep --include='*.toml' -e '^[[:space:]]*\[?[[:space:]]*target\.' || return 2
    # cfg(...), cfg!(...) and cfg_attr(...) naming unix or windows, parentheses matched
    # recursively over the whole file. Prints file:line:cfg with whitespace collapsed.
    find "$dir" -type f -name '*.rs' -exec perl -e '
        for my $file (@ARGV) {
            open(my $fh, "<", $file) or die "$file: $!\n";
            local $_ = do { local $/; <$fh> };
            while (/\bcfg(?:_attr)?!?\s*(\((?:[^()]++|(?1))*\))/g) {
                my ($cfg, $start) = ($&, $-[0]);
                next unless $1 =~ /\b(?:unix|windows)\b/;
                my $line = 1 + (substr($_, 0, $start) =~ tr/\n//);
                $cfg =~ s/\s+/ /g;
                print "$file:$line:$cfg\n";
            }
        }' {} + || return 2
}

hits="$(scan)" || { echo "FAIL: could not scan $dir"; exit 2; }
if [ -n "$hits" ]; then
    echo "FAIL: platform-specific code paths in $dir:"
    echo "$hits"
    exit 1
fi
echo "ok   no platform-specific cfg in $dir"
