#!/usr/bin/env bash
# Fails if a .proto file under a directory (default: proto/) has a float or double field,
# or uses the float or double wrapper types: fixed-point values travel as sfixed32 or
# sfixed64 raw bits (design doc section 5.1). Comments are ignored.
# Exit status: 0 clean, 1 a violation, 2 the scan could not run.
# `--self-test` scans ci/proto-fixtures and succeeds only if that is rejected.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"

if [ "${1:-}" = "--self-test" ]; then
    status=0
    "$0" "$root/ci/proto-fixtures" >/dev/null || status=$?
    if [ "$status" -eq 1 ]; then
        echo "ok   ci/proto-fixtures rejected"
        exit 0
    fi
    echo "FAIL the fixture scan exited $status, expected 1"
    exit 1
fi

dir="${1:-$root/proto}"
[ -d "$dir" ] || { echo "check-proto-no-float.sh: $dir is not a directory"; exit 2; }

found=0
while IFS= read -r -d '' file; do
    # Drops // comments, so prose that names the rule does not trip it. A /* block */
    # comment is scanned: use // comments in .proto files.
    if sed 's|//.*||' "$file" | grep -nE '\b(float|double)\b|google\.protobuf\.(Float|Double)Value' |
        sed "s|^|$file:|" | grep .; then
        found=1
    fi
done < <(find "$dir" -name '*.proto' -print0)

if [ "$found" -ne 0 ]; then
    echo "float and double are not allowed in .proto files: use sfixed32 or sfixed64"
    exit 1
fi
echo "ok   no float or double in $dir"
