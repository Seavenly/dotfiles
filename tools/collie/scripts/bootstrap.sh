#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
revision=a32440d3cf787e90bb9eafcf6618ea1b67eadfac

rune_revision() {
  if [[ -e .deps/rune/.git ]]; then
    git -C .deps/rune rev-parse HEAD
  elif [[ -d .deps/rune && -f .deps/rune-revision ]]; then
    cat .deps/rune-revision
  fi
}

if [[ "${1:-}" == --check-rune ]]; then
  if [[ "$(rune_revision)" != "$revision" ]]; then
    echo "Rune source does not match the pinned revision. Run scripts/bootstrap.sh before building." >&2
    exit 1
  fi
  exit 0
fi

command -v rustup >/dev/null || { echo "Install Rust via https://rustup.rs, then rerun this command." >&2; exit 1; }
if [[ "$(uname -s)" == Darwin ]] && ! xcrun --find clang >/dev/null 2>&1; then
  echo "Install the Apple Command Line Tools with xcode-select --install, then rerun this command." >&2
  exit 1
fi
if [[ -e .deps/rune/.git ]]; then
  actual=$(rune_revision)
  [[ "$actual" == "$revision" ]] || { echo "Rune checkout does not match pinned revision." >&2; exit 1; }
elif [[ "$(rune_revision)" != "$revision" ]]; then
  previous=$(cat .deps/rune-revision 2>/dev/null || true)
  if [[ -e .deps/rune || -L .deps/rune ]]; then
    [[ -d .deps/rune && ! -L .deps/rune && "$previous" =~ ^[0-9a-f]{40}$ ]] ||
      { echo "Unexpected .deps/rune directory; move it aside before bootstrapping." >&2; exit 1; }
  fi
  mkdir -p .deps
  stage=$(mktemp -d .deps/rune-download.XXXXXX)
  trap 'rm -rf "$stage"' EXIT
  curl --fail --location --retry 3 "https://codeload.github.com/anomalyco/rune/tar.gz/$revision" -o "$stage/rune.tar.gz"
  tar -xzf "$stage/rune.tar.gz" -C "$stage"
  printf '%s\n' "$revision" > "$stage/revision"
  lock=.deps/rune-install.lock
  mkdir "$lock" || { echo "Another bootstrap is installing Rune." >&2; exit 1; }
  trap 'rmdir "$lock"; rm -rf "$stage"' EXIT
  installed=$(cat .deps/rune-revision 2>/dev/null || true)
  if [[ "$installed" != "$revision" || ! -d .deps/rune ]]; then
    if [[ "$installed" != "$previous" ]]; then
      echo "The Rune source changed during download. Rerun bootstrap." >&2
      exit 1
    fi
    backup=
    if [[ -d .deps/rune ]]; then
      backup=$(mktemp -d ".deps/rune-$previous.XXXXXX")
      mv .deps/rune "$backup/rune"
      printf 'Previous Rune source saved at %s/rune\n' "$backup"
    fi
    if ! mv "$stage/rune-$revision" .deps/rune; then
      if [[ -n "$backup" ]]; then
        mv "$backup/rune" .deps/rune
      fi
      exit 1
    fi
    mv "$stage/revision" .deps/rune-revision
  fi
  rmdir "$lock"
  trap 'rm -rf "$stage"' EXIT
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
