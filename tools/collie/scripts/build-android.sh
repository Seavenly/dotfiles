#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

LAUNCHER=CollieStart
APP_ID=io.github.seavenly.collie
FEED=(--app)
ABI=arm64-v8a
INSTALL=0
PUBLISH=0
PROFILE=dev
while [[ $# -gt 0 ]]; do
  case "$1" in
    --abi)
      ABI="${2:?Expected arm64-v8a or x86_64 after --abi.}"
      shift
      ;;
    --legacy-bridge)
      APP_ID=dev.collie.prototype
      LAUNCHER=CollieActivity
      FEED=()
      ;;
    --install) INSTALL=1 ;;
    --release) PROFILE=release ;;
    --publish) PUBLISH=1; PROFILE=release ;;
    -h|--help)
      echo "Usage: $0 [--abi arm64-v8a|x86_64] [--release] [--install] [--publish] [--legacy-bridge]"
      echo "--publish builds an optimized ARM64 APK and verifies it on the live Check for updates feed."
      echo "--legacy-bridge targets the old package and feed for one-time migration."
      exit 0
      ;;
    *) echo "Unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

if [[ -n "${COLLIE_FIREBASE_CONFIG:-}" && "$APP_ID" == dev.collie.prototype ]]; then
  echo "Unset COLLIE_FIREBASE_CONFIG for the legacy migration bridge." >&2
  exit 2
fi
case "$ABI" in
  arm64-v8a) TARGET=aarch64-linux-android ;;
  x86_64) TARGET=x86_64-linux-android ;;
  *) echo "Unsupported Android ABI: $ABI" >&2; exit 2 ;;
esac

if [[ "$PUBLISH" -eq 1 && "$ABI" != arm64-v8a ]]; then
  echo "Only ARM64 builds can be published to Check for updates." >&2
  exit 2
fi

case "$(uname -s)" in
  Linux) NDK_HOST=linux-x86_64 ;;
  Darwin) NDK_HOST=darwin-x86_64 ;;
  *) echo "Build on Linux or macOS." >&2; exit 2 ;;
esac

SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [[ -z "$SDK" ]]; then
  echo "Set ANDROID_HOME to an Android SDK with platform 35, build-tools 35.0.0, and NDK 28.2.13676358." >&2
  exit 1
fi
NDK="${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-$SDK/ndk/28.2.13676358}}"
SDK_BUILD="$SDK/build-tools/35.0.0"
ANDROID_JAR="$SDK/platforms/android-35/android.jar"
NDK_BIN="$NDK/toolchains/llvm/prebuilt/$NDK_HOST/bin"
CLANG="$NDK_BIN/${TARGET}26-clang"
if [[ ! -f "$ANDROID_JAR" || ! -x "$SDK_BUILD/aapt2" || ! -x "$SDK_BUILD/d8" ||
      ! -x "$SDK_BUILD/zipalign" || ! -x "$SDK_BUILD/apksigner" || ! -x "$CLANG" ]]; then
  echo "Android platform 35, build-tools 35.0.0, or the NDK compiler are missing." >&2
  exit 1
fi
scripts/bootstrap.sh --check-rune
if [[ ! -d .deps/rune/crates/rune/android/src/main/java ]]; then
  echo "Run scripts/bootstrap.sh to install Collie's pinned Rune source." >&2
  exit 1
fi

if ! KOTLINC="$(command -v kotlinc)" || ! command -v keytool >/dev/null; then
  echo "Install Kotlin 2.0.21 and Java 21 with keytool, then add them to PATH." >&2
  exit 1
fi
KOTLIN_LIB="${KOTLIN_HOME:-$(cd "$(dirname "$KOTLINC")/.." && pwd)}/lib"
if [[ ! -f "$KOTLIN_LIB/kotlin-stdlib.jar" ]]; then
  echo "Set KOTLIN_HOME to a Kotlin compiler distribution with lib/kotlin-stdlib.jar." >&2
  exit 1
fi

TARGET_ENV="${TARGET//-/_}"
TARGET_UPPER="$(printf '%s' "$TARGET_ENV" | tr '[:lower:]' '[:upper:]')"
export "CC_${TARGET_ENV}=$CLANG"
export "AR_${TARGET_ENV}=$NDK_BIN/llvm-ar"
export "CARGO_TARGET_${TARGET_UPPER}_LINKER=$CLANG"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

GHOSTTY_PKGCONFIG="$(scripts/prepare-android-ghostty.sh "$TARGET" "$NDK")"
export "PKG_CONFIG_PATH_${TARGET_ENV}=$GHOSTTY_PKGCONFIG"
export "PKG_CONFIG_ALLOW_CROSS_${TARGET_ENV}=1"

cargo +1.99.1 rustc --locked --profile "$PROFILE" --target "$TARGET" --no-default-features \
  --features android-client --lib --crate-type cdylib

DEFAULT_OUT="$CARGO_TARGET_DIR/android"
OUT="${COLLIE_ANDROID_OUTPUT_DIR:-$DEFAULT_OUT}"
mkdir -p "$OUT"
STAGE="$(mktemp -d "$OUT/package.XXXXXX")"
KEY_STAGE=
trap 'rm -rf "$STAGE"; if [[ -n "$KEY_STAGE" ]]; then rm -rf "$KEY_STAGE"; fi' EXIT
mkdir -p "$STAGE/dex" "$STAGE/res/mipmap-nodpi" "$STAGE/res/drawable"

SO="$STAGE/libcollie.so"
PROFILE_OUTPUT="$PROFILE"
if [[ "$PROFILE" == dev ]]; then
  PROFILE_OUTPUT=debug
fi
"$NDK_BIN/llvm-strip" --strip-unneeded -o "$SO" "$CARGO_TARGET_DIR/$TARGET/$PROFILE_OUTPUT/libcollie.so"
python3 .deps/rune/scripts/check_android_so.py --so "$SO" --clang "$CLANG" \
  --nm "$NDK_BIN/llvm-nm" --readelf "$NDK_BIN/llvm-readelf" \
  --require-symbol JNI_OnLoad \
  --require-symbol Java_dev_collie_prototype_CollieActivity_setPrivateDirectory \
  --require-symbol Java_dev_collie_prototype_CollieActivity_setSystemBackDispatching \
  --require-symbol Java_dev_collie_prototype_CollieActivity_setActivityVisible \
  --require-symbol Java_dev_collie_prototype_CollieActivity_setReducedMotion \
  --require-symbol Java_dev_collie_prototype_CollieActivity_detachCollieHost \
  --require-symbol Java_dev_collie_prototype_CollieActivity_onCollieWebEvent \
  --require-symbol Java_dev_collie_prototype_CollieActivity_onCollieWebCover \
  --require-symbol Java_dev_collie_prototype_CollieActivity_onCollieScrollRelease \
  --require-symbol Java_dev_collie_prototype_CollieActivity_onCollieScrollSample \
  --require-symbol Java_dev_collie_prototype_CollieActivity_onCollieAlertEvent \
  --require-symbol Java_dev_collie_prototype_CollieActivity_prepareCollieAlertService \
  --require-symbol Java_dev_collie_prototype_CollieActivity_cancelCollieAlertServiceStart \
  --require-symbol Java_dev_collie_prototype_CollieAlertService_attachCollieAlertService \
  --require-symbol Java_dev_collie_prototype_CollieAlertService_detachCollieAlertService

if [[ -n "${COLLIE_FIREBASE_CONFIG:-}" ]]; then
  python3 scripts/prepare-android-push.py "$STAGE/push" "$COLLIE_FIREBASE_CONFIG" "$APP_ID" "$SO" "$ABI"
  ANDROID_HOME="$SDK" gradle -p "$STAGE/push" --no-daemon --max-workers=2 assembleRelease
  cp "$STAGE/push/build/outputs/apk/release/"*-unsigned.apk "$STAGE/unaligned.apk"
else
python3 scripts/prepare-android-webkit.py "$CARGO_TARGET_DIR/android-webkit" "$STAGE/webkit"
"$KOTLINC" -cp "$ANDROID_JAR:$STAGE/webkit/webkit.jar:$STAGE/webkit/core.jar" -jvm-target 11 -d "$STAGE/classes.jar" \
  .deps/rune/crates/rune/android/src/main/java/dev/rune/*.kt android/*.kt
"$SDK_BUILD/d8" --lib "$ANDROID_JAR" --min-api 26 --output "$STAGE/dex" \
  "$STAGE/classes.jar" "$KOTLIN_LIB/kotlin-stdlib.jar" "$STAGE/webkit/"*.jar

cp assets/icon.png "$STAGE/res/mipmap-nodpi/collie.png"
cp android/res/drawable/collie_status.xml "$STAGE/res/drawable/"
"$SDK_BUILD/aapt2" compile --dir "$STAGE/res" -o "$STAGE/resources.zip"
manifest=android/AndroidManifest.xml
if [[ "$APP_ID" == dev.collie.prototype ]]; then
  python3 scripts/prepare-android-bridge.py "$manifest" "$STAGE/AndroidManifest.xml"
  manifest="$STAGE/AndroidManifest.xml"
fi
"$SDK_BUILD/aapt2" link -I "$ANDROID_JAR" --manifest "$manifest" \
  -o "$STAGE/unaligned.apk" "$STAGE/resources.zip"
python3 - "$STAGE" "$SO" "$ABI" <<'PY'
from pathlib import Path
import sys
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile

stage, library = map(Path, sys.argv[1:3])
abi = sys.argv[3]
with ZipFile(stage / "unaligned.apk", "a") as apk:
    for dex in sorted((stage / "dex").glob("classes*.dex")):
        apk.write(dex, dex.name, ZIP_DEFLATED)
    apk.write(stage / "webkit" / "LICENSE.txt", "META-INF/Collie-AndroidX-LICENSE.txt", ZIP_DEFLATED)
    apk.write(library, f"lib/{abi}/libcollie.so", ZIP_STORED)
PY
fi
rm "$SO"
"$SDK_BUILD/zipalign" -f -P 16 4 "$STAGE/unaligned.apk" "$STAGE/aligned.apk"
rm "$STAGE/unaligned.apk"

KEYSTORE="${COLLIE_ANDROID_KEYSTORE:-$DEFAULT_OUT/debug.keystore}"
if [[ ! -f "$KEYSTORE" ]]; then
  key_directory="$(dirname "$KEYSTORE")"
  mkdir -p "$key_directory"
  KEY_STAGE="$(mktemp -d "$key_directory/.debug-keystore.XXXXXX")"
  (
    umask 077
    keytool -genkeypair -noprompt -keystore "$KEY_STAGE/debug.keystore" -storepass android -keypass android \
      -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
      -dname "CN=Collie Prototype Debug"
  )
  if ! ln "$KEY_STAGE/debug.keystore" "$KEYSTORE" && [[ ! -f "$KEYSTORE" ]]; then
    exit 1
  fi
fi

APK="$OUT/collie-android-$ABI.apk"
if [[ "$APP_ID" != dev.collie.prototype ]]; then
  APK="$OUT/$APP_ID-$ABI.apk"
fi
"$SDK_BUILD/apksigner" sign --ks "$KEYSTORE" --ks-pass pass:android --key-pass pass:android \
  --v4-signing-enabled false --out "$STAGE/collie.apk" "$STAGE/aligned.apk"
"$SDK_BUILD/apksigner" verify "$STAGE/collie.apk"
"$SDK_BUILD/zipalign" -c -P 16 4 "$STAGE/collie.apk"
mv "$STAGE/collie.apk" "$APK"
echo "Built APK: $APK"

if [[ "$PUBLISH" -eq 1 ]]; then
  python3 scripts/publish-android-update.py "$APK" "${FEED[@]}" --live --build-tools "$SDK_BUILD"
elif [[ "$ABI" == arm64-v8a ]]; then
  echo "Local build only. Check for updates is unchanged. Use --publish on the VM for an app update."
fi

if [[ "$INSTALL" -eq 1 ]]; then
  "$SDK/platform-tools/adb" install -r "$APK"
  "$SDK/platform-tools/adb" shell am start -n "$APP_ID/dev.collie.prototype.$LAUNCHER"
fi
