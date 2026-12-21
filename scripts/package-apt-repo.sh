#!/usr/bin/env bash
# Build the signed apt repository served by GitHub Pages (docs/apt).
#
#   curl -fsSL https://rajat397.github.io/landfall/apt/key.asc \
#     | sudo gpg --dearmor -o /usr/share/keyrings/landfall.gpg
#   echo "deb [signed-by=/usr/share/keyrings/landfall.gpg] \
#   https://rajat397.github.io/landfall/apt stable main" \
#     | sudo tee /etc/apt/sources.list.d/landfall.list
#   sudo apt update && sudo apt install landfall
#
# Needs the .deb from scripts/package-deb.sh and a signing key in the local
# keyring (never committed). Override the key with LANDFALL_APT_KEY.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
version="$(grep -m1 '^version = ' "$repo/Cargo.toml" | cut -d '"' -f2)"
deb="$repo/dist/landfall_${version}_amd64.deb"
[ -f "$deb" ] || { echo "build the .deb first: scripts/package-deb.sh" >&2; exit 1; }

key="${LANDFALL_APT_KEY:-$(gpg --list-keys --with-colons "Landfall APT" 2>/dev/null | awk -F: '/^fpr/{print $10; exit}')}"
[ -n "$key" ] || { echo "no signing key: gpg --quick-gen-key 'Landfall APT'" >&2; exit 1; }

suite=stable
component=main
apt="$repo/docs/apt"
pool="$apt/pool/$component/l/landfall"
binary="$apt/dists/$suite/$component/binary-amd64"

rm -rf "$apt"
mkdir -p "$pool" "$binary"
cp "$deb" "$pool/"

apt-ftparchive packages "$apt/pool" > "$binary/Packages"
gzip -kf "$binary/Packages"

( cd "$apt/dists/$suite" && apt-ftparchive \
    -o APT::FTPArchive::Release::Origin=Landfall \
    -o APT::FTPArchive::Release::Label=Landfall \
    -o APT::FTPArchive::Release::Suite="$suite" \
    -o APT::FTPArchive::Release::Codename="$suite" \
    -o APT::FTPArchive::Release::Architectures=amd64 \
    -o APT::FTPArchive::Release::Components="$component" \
    -o APT::FTPArchive::Release::Description="Landfall apt repository" \
    release . > Release )

gpg --batch --yes --local-user "$key" --clearsign -o "$apt/dists/$suite/InRelease" "$apt/dists/$suite/Release"
gpg --batch --yes --local-user "$key" --armor --detach-sign -o "$apt/dists/$suite/Release.gpg" "$apt/dists/$suite/Release"
gpg --armor --export "$key" > "$apt/key.asc"

echo "apt repository: $apt"
echo "signed with:   $key"
find "$apt" -type f | sed "s|$repo/||" | sort
