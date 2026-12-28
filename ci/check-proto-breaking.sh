#!/usr/bin/env bash
# Fails if proto/ breaks the schemas on the base branch (default: origin/main), as
# `buf breaking` judges it. While the base branch has no proto/buf.yaml there is nothing
# to compare with: the script says so and succeeds. That is the only skip.
# Needs buf, and the base branch fetched (CI: fetch-depth 0).
set -euo pipefail

base="${1:-origin/main}"
cd "$(dirname "$0")/.."

command -v buf >/dev/null || { echo "check-proto-breaking.sh needs buf"; exit 2; }
git rev-parse --verify --quiet "$base" >/dev/null || { echo "$base is not fetched"; exit 2; }

if ! git cat-file -e "$base:proto/buf.yaml" 2>/dev/null; then
    echo "SKIPPED: $base has no proto/buf.yaml yet, so there is no baseline to compare with"
    exit 0
fi
buf breaking proto --against ".git#ref=$base,subdir=proto"
echo "ok   proto/ does not break $base"
