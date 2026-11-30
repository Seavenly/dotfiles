#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/bootstrap.sh
export ZIG="${ZIG:-$PWD/.deps/zig-0.17.0/zig}"
rustup run 1.99.1 cargo run --locked --no-default-features --bin rex-smoke -- "${1:-${RUNE_REX_SOCKET:?Pass the Rex socket as the first argument}}"
