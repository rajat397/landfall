#!/usr/bin/env bash
# Build a release tarball with the binaries, the installer, a desktop entry and
# an icon, plus its sha256. Output: dist/landfall-<version>-x86_64-linux.tar.gz
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
version="$(grep -m1 '^version = ' "$repo/Cargo.toml" | cut -d '"' -f2)"
target="${CARGO_TARGET_DIR:-$repo/target}"
out="$repo/dist"
stage="$out/stage"

export CARGO_TARGET_DIR="$target"
(cd "$repo" && cargo build --release)

rm -rf "$out"
mkdir -p "$stage/bin" \
    "$stage/share/applications" \
    "$stage/share/icons/hicolor/scalable/apps"
install -m755 "$target/release/landfall" "$stage/bin/landfall"
install -m755 "$target/release/landfall-approval" "$stage/bin/landfall-approval"
install -m755 "$repo/scripts/bootstrap.sh" "$stage/bootstrap.sh"

cat > "$stage/share/applications/landfall-approval.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Landfall Approval
Comment=Approve or deny a Landfall desktop action
Exec=landfall-approval
Icon=landfall
Terminal=false
Categories=Utility;
EOF

cat > "$stage/share/icons/hicolor/scalable/apps/landfall.svg" <<'EOF'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
  <rect width="64" height="64" rx="14" fill="#171204"/>
  <path d="M16 20 L32 44 L48 20" fill="none" stroke="#F4B840" stroke-width="7"
        stroke-linecap="round" stroke-linejoin="round"/>
  <path d="M16 48 H48" stroke="#F4B840" stroke-width="5" stroke-linecap="round"/>
</svg>
EOF

tarball="landfall-${version}-x86_64-linux.tar.gz"
tar -C "$stage" -czf "$out/$tarball" .
(cd "$out" && sha256sum "$tarball" | cut -d ' ' -f1 > "$tarball.sha256")
rm -rf "$stage"
echo "packaged: $out/$tarball"
echo "sha256:   $(cat "$out/$tarball.sha256")"
