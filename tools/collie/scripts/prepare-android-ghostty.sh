#!/usr/bin/env bash
set -euo pipefail

# ghostty-vt-sys 0.8 has no Android entry in its Zig target map.
# Build the same pinned source and use the crate's pkg-config entry point.
target="${1:?Expected an Android Rust target}"
export ANDROID_NDK_HOME="${2:?Expected the Android NDK path}"
case "$target" in
  aarch64-linux-android|x86_64-linux-android) ;;
  *) echo "Unsupported Ghostty target: $target" >&2; exit 2 ;;
esac

cd "$(dirname "$0")/.."
zig="${ZIG:-$PWD/.deps/zig-0.17.0/zig}"
build_dir="${CARGO_TARGET_DIR:-$PWD/target}/android-ghostty"
mkdir -p "$build_dir"
build_dir="$(cd "$build_dir" && pwd)"

lock=$(rustup run 1.99.1 cargo metadata --format-version 1 --locked \
  --filter-platform "$target" --no-default-features --features android-prototype \
  | python3 -c '
import json
from pathlib import Path
import sys
package, = (package for package in json.load(sys.stdin)["packages"]
            if package["name"] == "ghostty-vt-sys")
print(Path(package["manifest_path"]).with_name("GHOSTTY.lock"))
')
lock_value() { sed -n "s/^$1 = //p" "$lock"; }
commit="$(lock_value commit)"
root="$(lock_value root)"
version="$(lock_value version)"
prefix="$build_dir/$target-api26-$commit"
archive="$prefix/lib/libghostty-vt.a"

if [[ ! -f "$archive" || ! -f "$prefix/include/ghostty/vt.h" ]]; then
  stage="$(mktemp -d "$build_dir/source.XXXXXX")"
  trap 'rm -rf "$stage"' EXIT
  curl --fail --location --retry 3 "$(lock_value url)" -o "$stage/source.tar.gz"
  python3 - "$stage/source.tar.gz" "$(lock_value sha256)" <<'PY'
from hashlib import file_digest
import sys

with open(sys.argv[1], "rb") as archive:
    if file_digest(archive, "sha256").hexdigest() != sys.argv[2]:
        raise SystemExit("Ghostty source checksum differs from the dependency lock")
PY
  tar -xzf "$stage/source.tar.gz" -C "$stage"
  (
    cd "$stage/$root"
    "$zig" build -Demit-lib-vt -Doptimize=ReleaseFast -Dsimd=false \
      "-Dtarget=$target.26" -Dcpu=baseline "-Dversion-string=$version" \
      -Demit-xcframework=false -Demit-themes=false \
      --prefix "$prefix" --cache-dir "$build_dir/cache"
  ) >&2
fi

test -f "$archive"
test -f "$prefix/include/ghostty/vt.h"
pkgconfig="$prefix/collie-pkgconfig"
mkdir -p "$pkgconfig"
# The sys crate reads link search paths, while Ghostty's generated PC file
# emits an absolute archive name. Supply explicit -L and -l arguments.
cat > "$pkgconfig/libghostty-vt-static.pc" <<EOF
Name: Ghostty VT for Android
Description: Static Ghostty VT built for Collie's Android prototype
Version: 0.8.0
Libs: -L"$prefix/lib" -lghostty-vt
Cflags: -I"$prefix/include"
EOF
printf '%s\n' "$pkgconfig"
