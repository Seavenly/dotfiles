#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
command -v rustup >/dev/null || { echo "Install Rust via https://rustup.rs, then rerun this command." >&2; exit 1; }
if [[ "$(uname -s)" == Darwin ]] && ! xcrun --find clang >/dev/null 2>&1; then
  echo "Install the Apple Command Line Tools with xcode-select --install, then rerun this command." >&2
  exit 1
fi
revision=bf546c9688c9d2cdcdb2663c3b6bb258b8419bbe
if [[ -d .deps/rune/.git ]]; then
  actual=$(git -C .deps/rune rev-parse HEAD)
  [[ "$actual" == "$revision" ]] || { echo "Rune checkout does not match pinned revision." >&2; exit 1; }
elif [[ ! -f .deps/rune-revision ]] || [[ "$(cat .deps/rune-revision)" != "$revision" ]]; then
  [[ ! -e .deps/rune ]] || { echo "Unexpected .deps/rune directory; move it aside before bootstrapping." >&2; exit 1; }
  mkdir -p .deps
  stage=$(mktemp -d .deps/rune-download.XXXXXX)
  trap 'rm -rf "$stage"' EXIT
  curl --fail --location --retry 3 "https://codeload.github.com/anomalyco/rune/tar.gz/$revision" -o "$stage/rune.tar.gz"
  tar -xzf "$stage/rune.tar.gz" -C "$stage"
  mv "$stage/rune-$revision" .deps/rune
  printf '%s\n' "$revision" > .deps/rune-revision
fi
if ! rustup run 1.99.1 rustc --version >/dev/null 2>&1; then
  rustup toolchain install 1.99.1 --profile minimal
fi

if [[ -z "${ZIG:-}" && ! -x .deps/zig-0.17.0/zig ]]; then
  (
    case "$(uname -s):$(uname -m)" in
      Linux:x86_64)
        platform=x86_64-linux
        checksum=1cbe9df9f27e6b78d14ccbca43b6703a404ef79ef1c463de901d7f088d4e2026 ;;
      Linux:aarch64|Linux:arm64)
        platform=aarch64-linux
        checksum=9e8d11661d4ae3bd57702a3832781e23ad151dde5798e16a5ccd503f65234ff8 ;;
      Darwin:x86_64)
        platform=x86_64-macos
        checksum=4f9a1c5269aa17ebda5e6d3c2b89d6cbf36f7d2b22a0306e9ab98f25f95529c6 ;;
      Darwin:arm64)
        platform=aarch64-macos
        checksum=b607e9b9234790a008116ae5bdb71c6243b84b9fb42a53a9e70fde41c06c536a ;;
      *) echo "Set ZIG to a Zig 0.17 compiler for this platform." >&2; exit 1 ;;
    esac
    stage=$(mktemp -d .deps/zig-download.XXXXXX)
    trap 'rm -rf "$stage"' EXIT
    curl --fail --location --retry 3 "https://ziglang.org/download/0.17.0/zig-$platform-0.17.0.tar.xz" -o "$stage/zig.tar.xz"
    printf '%s  %s\n' "$checksum" "$stage/zig.tar.xz" | shasum -a 256 -c
    tar -xJf "$stage/zig.tar.xz" -C "$stage"
    mv "$stage/zig-$platform-0.17.0" .deps/zig-0.17.0
  )
fi
