#!/usr/bin/env bash
# Build meetings-manager and install it at scripts/meeting-invite/bin/meetings-manager
# (gitignored; ~/hq/bin/meetings-manager symlinks to it). Run after changing src/.
set -euo pipefail
dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cargo build --release --manifest-path "$dir/Cargo.toml"
mkdir -p "$dir/bin"
# copy + rename rather than overwrite: a running instance keeps its old inode
cp "$dir/target/release/meetings-manager" "$dir/bin/.meetings-manager.new"
mv "$dir/bin/.meetings-manager.new" "$dir/bin/meetings-manager"
