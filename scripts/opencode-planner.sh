#!/usr/bin/env bash
# Route a Landfall planning step through a local opencode server.
#
#   scripts/opencode-planner.sh "goal" [model]
#
# Uses opencode's own model access (the same client -> server -> provider path
# the TUI uses), so no API key is exported. If no server is listening it starts
# one and stops it on exit; an already-running server is left alone.
#
# Env overrides: OPENCODE_PORT (default 4097), LANDFALL_BIN.
set -euo pipefail

goal="${1:?usage: opencode-planner.sh \"goal\" [model]}"
model="${2:-subq-savant-1.4-free}"
port="${OPENCODE_PORT:-4097}"
base="http://127.0.0.1:${port}"
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
bin="${LANDFALL_BIN:-$(command -v landfall || echo "$repo/target/debug/landfall")}"

[ -x "$bin" ] || { echo "landfall binary not found (set LANDFALL_BIN): $bin" >&2; exit 1; }

listening() { (exec 3<>"/dev/tcp/127.0.0.1/${port}") 2>/dev/null; }

pid=""
if ! listening; then
    opencode serve --port "$port" --hostname 127.0.0.1 >/tmp/opencode-planner-serve.log 2>&1 &
    pid=$!
    for _ in $(seq 1 40); do
        listening && break
        sleep 0.5
    done
    listening || { echo "opencode server did not start; see /tmp/opencode-planner-serve.log" >&2; exit 1; }
fi

cleanup() {
    [ -n "$pid" ] || return 0
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
}
trap cleanup EXIT

LANDFALL_API=opencode-server \
LANDFALL_BASE_URL="$base" \
LANDFALL_OPENCODE_PROVIDER=opencode \
LANDFALL_OPENCODE_MODEL="$model" \
    "$bin" plan "$goal"
