#!/usr/bin/env bash
# Build a Debian package from the release binaries.
# Output: dist/landfall_<version>_amd64.deb
#
# The udev rule uses TAG+="uaccess" rather than an input group, so the logged-in
# seat user gets access without a re-login.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
version="$(grep -m1 '^version = ' "$repo/Cargo.toml" | cut -d '"' -f2)"
target="${CARGO_TARGET_DIR:-$repo/target}"
stage="$repo/dist/deb"

[ -x "$target/release/landfall" ] || { echo "build first: cargo build --release" >&2; exit 1; }
command -v dpkg-deb >/dev/null || { echo "dpkg-deb is required" >&2; exit 1; }

rm -rf "$stage"
mkdir -p "$stage/DEBIAN" \
    "$stage/usr/bin" \
    "$stage/usr/share/applications" \
    "$stage/usr/share/icons/hicolor/scalable/apps" \
    "$stage/lib/udev/rules.d"

install -m755 "$target/release/landfall" "$stage/usr/bin/landfall"
install -m755 "$target/release/landfall-approval" "$stage/usr/bin/landfall-approval"

cat > "$stage/usr/share/applications/landfall-approval.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Landfall Approval
Comment=Approve or deny a Landfall desktop action
Exec=landfall-approval
Icon=landfall
Terminal=false
Categories=Utility;
EOF

cat > "$stage/usr/share/icons/hicolor/scalable/apps/landfall.svg" <<'EOF'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
  <rect width="64" height="64" rx="14" fill="#171204"/>
  <path d="M16 20 L32 44 L48 20" fill="none" stroke="#F4B840" stroke-width="7"
        stroke-linecap="round" stroke-linejoin="round"/>
  <path d="M16 48 H48" stroke="#F4B840" stroke-width="5" stroke-linecap="round"/>
</svg>
EOF

# uaccess: an ACL for the active seat user, no group membership or re-login.
cat > "$stage/lib/udev/rules.d/60-uinput.rules" <<'EOF'
KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"
EOF

cat > "$stage/DEBIAN/control" <<EOF
Package: landfall
Version: $version
Section: utils
Priority: optional
Architecture: amd64
Maintainer: Rajat Srivastava <rajat242003@gmail.com>
Depends: libc6
Recommends: pipewire, xdg-desktop-portal-gnome | xdg-desktop-portal
Homepage: https://github.com/rajat397/landfall
Description: Linux computer-use agent
 Landfall captures the screen, hears the user and injects input through
 the MCP protocol, with a human-only approval channel and a hash-chained
 audit log.
EOF

cat > "$stage/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload-rules || true
    udevadm trigger --subsystem-match=misc || true
fi
exit 0
EOF
chmod 755 "$stage/DEBIAN/postinst"

mkdir -p "$repo/dist"
deb="$repo/dist/landfall_${version}_amd64.deb"
dpkg-deb --build --root-owner-group "$stage" "$deb" >/dev/null
rm -rf "$stage"
echo "packaged: $deb"
dpkg-deb -f "$deb" Package Version Architecture Depends
