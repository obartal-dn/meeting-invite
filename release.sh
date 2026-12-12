#!/usr/bin/env bash
# Release: ./release.sh X.Y.Z
# Bumps Cargo.toml, commits, tags vX.Y.Z, pushes, then updates the brew formula
# in vitalybe/homebrew-tap (url + sha256) so `brew upgrade meetings-manager` picks it up.
set -euo pipefail
cd "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

v="${1:?usage: ./release.sh X.Y.Z}"
[[ "$(git branch --show-current)" == main ]] || { echo "not on main" >&2; exit 1; }
[[ -z "$(git status --porcelain)" ]] || { echo "working tree not clean" >&2; exit 1; }

sed -i "s/^version = \".*\"/version = \"$v\"/" Cargo.toml
cargo build --release >/dev/null   # refreshes Cargo.lock
git commit -qam "Release v$v"
git tag "v$v"
git push -q origin main "v$v"

# hash only after the tag exists: before that GitHub serves an HTML 404 page
url="https://github.com/vitalybe/meeting-invite/archive/refs/tags/v$v.tar.gz"
tmp="$(mktemp -d)"
curl -sfL "$url" -o "$tmp/src.tgz"
tar -tzf "$tmp/src.tgz" >/dev/null   # fails if it isn't a real archive
sha="$(shasum -a 256 "$tmp/src.tgz" | cut -d' ' -f1)"

# the vitalybe-github host alias is the SSH key's identity
git clone -q git@vitalybe-github:vitalybe/homebrew-tap.git "$tmp/tap"
f="$tmp/tap/Formula/meetings-manager.rb"
sed -i -E "s|^  url .*|  url \"$url\"|; s|^  sha256 .*|  sha256 \"$sha\"|" "$f"
git -C "$tmp/tap" commit -qam "meetings-manager $v"
git -C "$tmp/tap" push -q origin HEAD
echo "released v$v (sha256 $sha)"
