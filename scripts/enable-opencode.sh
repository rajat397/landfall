#!/usr/bin/env bash
# Enable or disable the landfall MCP server in opencode's config.
# Usage: enable-opencode.sh [true|false]
set -euo pipefail

cfg="$HOME/.config/opencode/opencode.jsonc"
value="${1:-true}"
[ "$value" = true ] || [ "$value" = false ] || { echo "usage: $0 [true|false]" >&2; exit 2; }
[ -f "$cfg" ] || { echo "missing $cfg" >&2; exit 1; }

cp "$cfg" "$cfg.bak-$(date +%s)"

python3 - "$cfg" "$value" <<'PY'
import json, re, sys
path, value = sys.argv[1], sys.argv[2]
text = open(path).read()
pattern = re.compile(r'("landfall"\s*:\s*\{[^}]*?"enabled"\s*:\s*)(true|false)')
new, count = pattern.subn(lambda m: m.group(1) + value, text)
if count != 1:
    sys.exit(f"expected exactly one landfall entry, found {count}")
open(path, "w").write(new)
stripped = re.sub(r'^\s*//.*$', '', new, flags=re.M)
json.loads(stripped)  # fail loudly if the edit broke the file
print(f"landfall enabled={value} (config still parses)")
PY
