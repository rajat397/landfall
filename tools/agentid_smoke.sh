#!/usr/bin/env bash
# Reproducible check of the AgentID boundary around Landfall.
#
# Needs the AgentID source (AGENTID_HOME, default ~/agentid-core) and Go.
# Builds AgentID, mints a dev config, compiles a mandate that permits the
# Landfall tools, and asserts the resulting wrapper config is valid.
# Prints "AGENTID SMOKE OK" on success.
set -euo pipefail

agentid_home="${AGENTID_HOME:-$HOME/agentid-core}"
[ -d "$agentid_home" ] || { echo "agentid source not found: $agentid_home" >&2; exit 1; }
go="${GO:-go}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

(cd "$agentid_home" && "$go" build -o "$work/agentid" ./cmd/agentid)
"$work/agentid" mint-dev --out "$work" >/dev/null
mkdir -p "$work/cfg"

python3 - "$work" <<'PY'
import json, sys
work = sys.argv[1]
base = {"system": "landfall", "resource_type": "desktop", "resource_id_field": "",
        "provenance": "trusted", "credential_env": "LANDFALL_CHILD_TOKEN"}
tools = [
    {"name": "desktop_status", "action": "landfall.desktop.status", "allowed_args": ["_"], "stage": "read"},
    {"name": "desktop_observe", "action": "landfall.desktop.observe", "allowed_args": ["window"], "stage": "read"},
    {"name": "desktop_act", "action": "landfall.desktop.act", "allowed_args": ["actions"], "stage": "write"},
    {"name": "desktop_session", "action": "landfall.desktop.session", "allowed_args": ["command"], "stage": "write"},
]
json.dump([{**base, **t} for t in tools], open(f"{work}/cfg/tools.json", "w"), indent=1)
open(f"{work}/cfg/mandate.yaml", "w").write("""agent_id: landfall-desktop-agent
principal: {type: human, id: operator}
environment: production
allow:
  systems: [landfall]
deny: []
expires_at: 2027-01-31T00:00:00Z
""")
PY

"$work/agentid" compile --mandate "$work/cfg/mandate.yaml" --tools "$work/cfg/tools.json" --out "$work/cfg/bundle" >/dev/null
out="$("$work/agentid" config check --file "$work/cfg/bundle/mcp.json" 2>&1)"
echo "$out"
case "$out" in
    *"config ok: 4 tools"*) echo "AGENTID SMOKE OK" ;;
    *) exit 1 ;;
esac
