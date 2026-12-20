#!/usr/bin/env bash
# One-step setup for Landfall on Ubuntu/Debian x86-64.
#
#   ./install.sh
#
# Installs the system dependencies, Rust, builds the release binary, grants
# access to /dev/uinput, and registers the MCP server with opencode if its
# config exists. Every step is checked first, so re-running is safe.
#
# It needs sudo once (for apt, udev and the input group) and asks for the
# password interactively. Nothing is sent anywhere.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
say() { printf '\n== %s ==\n' "$*"; }
die() { echo "install: $*" >&2; exit 1; }
group_changed=0

say "0/6 preflight"
[ "$(uname -s)-$(uname -m)" = "Linux-x86_64" ] || die "supported on Linux x86-64 only"
command -v apt-get >/dev/null || die "needs apt-get (Ubuntu/Debian)"
command -v python3 >/dev/null || die "needs python3"

say "1/6 system packages (sudo)"
sudo -v
sudo apt-get update -qq
sudo apt-get install -y -qq \
    build-essential pkg-config \
    libpipewire-0.3-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev

say "2/6 Rust toolchain"
if ! command -v cargo >/dev/null; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |
        sh -s -- -y --profile minimal
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
fi
cargo --version

say "3/6 build (release)"
(cd "$repo" && cargo build --release)
bin="$repo/target/release/landfall"
[ -x "$bin" ] || die "build did not produce $bin"

say "4/6 /dev/uinput access"
rule=/etc/udev/rules.d/60-uinput.rules
if [ ! -f "$rule" ]; then
    echo 'KERNEL=="uinput", SUBSYSTEM=="misc", GROUP="input", MODE="0660"' |
        sudo tee "$rule" >/dev/null
    sudo udevadm control --reload-rules
    sudo udevadm trigger
fi
if ! id -nG | tr ' ' '\n' | grep -qx input; then
    sudo usermod -aG input "$USER"
    group_changed=1
fi

say "5/6 opencode MCP entry"
cfg="$HOME/.config/opencode/opencode.jsonc"
if [ -f "$cfg" ]; then
    cp "$cfg" "$cfg.bak-$(date +%s)"
    python3 - "$cfg" "$bin" <<'PY'
import json, re, sys
path, binary = sys.argv[1], sys.argv[2]
text = open(path).read()
entry = (
    '    "landfall": {\n'
    '      "type": "local",\n'
    f'      "command": ["{binary}", "mcp"],\n'
    '      "enabled": true\n'
    '    },\n'
)
if re.search(r'"landfall"\s*:', text):
    text = re.sub(
        r'("landfall"\s*:\s*\{[^}]*?"command"\s*:\s*)\[[^\]]*\]',
        lambda m: m.group(1) + f'["{binary}", "mcp"]',
        text, count=1)
    text = re.sub(
        r'("landfall"\s*:\s*\{[^}]*?"enabled"\s*:\s*)(true|false)',
        lambda m: m.group(1) + 'true', text, count=1)
else:
    text = text.replace('"mcp": {', '"mcp": {\n' + entry, 1)
open(path, 'w').write(text)
json.loads(re.sub(r'^\s*//.*$', '', text, flags=re.M))  # must still parse
print(f"configured {path} -> {binary} mcp")
PY
else
    echo "no $cfg; skipping (see docs/INTEGRATION.md to add the server by hand)"
fi

say "6/6 done"
if [ "$group_changed" = 1 ]; then
    echo "Log out and back in once (the input group is new), then start opencode."
else
    echo "Start opencode: the desktop_* tools are available."
fi
echo "The first desktop_observe asks you to share your screen once."
