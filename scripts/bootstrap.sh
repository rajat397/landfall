#!/usr/bin/env bash
# One-line installer: downloads the latest release, verifies its checksum and
# installs it. The user never clones the repository.
#
#   curl -fsSL https://raw.githubusercontent.com/rajat397/landfall/main/scripts/bootstrap.sh | bash
#
# It asks for sudo once (the /dev/uinput udev rule and the input group), and
# registers the MCP server with opencode if that config exists.
# Overrides: LANDFALL_VERSION (a tag), LANDFALL_REPO, LANDFALL_PREFIX.
set -euo pipefail

repo="${LANDFALL_REPO:-rajat397/landfall}"
version="${LANDFALL_VERSION:-latest}"
prefix="${LANDFALL_PREFIX:-$HOME/.local}"
say() { printf '\n== %s ==\n' "$*"; }

say "1/4 download"
if [ "$version" = latest ]; then
    release="https://api.github.com/repos/${repo}/releases/latest"
else
    release="https://api.github.com/repos/${repo}/releases/tags/${version}"
fi
url=$(curl -fsSL "$release" | grep -oE 'https://[^"]+x86_64-linux\.tar\.gz' | head -1)
[ -n "$url" ] || { echo "no Linux release asset found for ${version}" >&2; exit 1; }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$url" -o "$tmp/pkg.tar.gz"
curl -fsSL "$url.sha256" -o "$tmp/pkg.sha256"
echo "$(cat "$tmp/pkg.sha256")  $tmp/pkg.tar.gz" | sha256sum -c - >/dev/null
tar -C "$tmp" -xzf "$tmp/pkg.tar.gz"

say "2/4 install to $prefix"
mkdir -p "$prefix/bin" "$prefix/share/applications" "$prefix/share/icons/hicolor/scalable/apps"
install -m755 "$tmp/bin/landfall" "$prefix/bin/landfall"
install -m755 "$tmp/bin/landfall-approval" "$prefix/bin/landfall-approval"
install -m644 "$tmp/share/applications/landfall-approval.desktop" "$prefix/share/applications/"
install -m644 "$tmp/share/icons/hicolor/scalable/apps/landfall.svg" "$prefix/share/icons/hicolor/scalable/apps/"
echo "installed: $prefix/bin/landfall"

say "3/4 /dev/uinput access (sudo)"
sudo -v
if [ ! -f /etc/udev/rules.d/60-uinput.rules ]; then
    echo 'KERNEL=="uinput", SUBSYSTEM=="misc", GROUP="input", MODE="0660"' |
        sudo tee /etc/udev/rules.d/60-uinput.rules >/dev/null
    sudo udevadm control --reload-rules
    sudo udevadm trigger
fi
group_changed=0
if ! id -nG | tr ' ' '\n' | grep -qx input; then
    sudo usermod -aG input "$USER"
    group_changed=1
fi

say "4/4 opencode MCP entry"
cfg="$HOME/.config/opencode/opencode.jsonc"
if [ -f "$cfg" ]; then
    cp "$cfg" "$cfg.bak-$(date +%s)"
    python3 - "$cfg" "$prefix/bin/landfall" <<'PY'
import json, re, sys
path, binary = sys.argv[1], sys.argv[2]
text = open(path).read()
entry = ('    "landfall": {\n      "type": "local",\n'
         f'      "command": ["{binary}", "mcp"],\n      "enabled": true\n    }},\n')
if re.search(r'"landfall"\s*:', text):
    text = re.sub(r'("landfall"\s*:\s*\{[^}]*?"command"\s*:\s*)\[[^\]]*\]',
                  lambda m: m.group(1) + f'["{binary}", "mcp"]', text, count=1)
else:
    text = text.replace('"mcp": {', '"mcp": {\n' + entry, 1)
open(path, 'w').write(text)
json.loads(re.sub(r'^\s*//.*$', '', text, flags=re.M))
PY
    echo "registered in $cfg"
else
    echo "no opencode config; skipped"
fi

say "done"
if [ "$group_changed" = 1 ]; then
    echo "Log out and back in once (the input group is new), then start opencode."
else
    echo "Start opencode: the desktop_* tools are available."
fi
echo "The first desktop_observe asks you to share your screen once."
