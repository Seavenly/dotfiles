#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
platform="$sdk/platforms/android-35/android.jar"
if [[ ! -f "$platform" ]]; then
  echo "Set ANDROID_HOME to an Android SDK with platform 35 installed." >&2
  exit 1
fi

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
fixture=android/tests/webview
kotlinc "$fixture"/stubs/*.kt -d "$stage/stubs.jar"
kotlinc -cp "$platform" android/CollieWebView.kt android/WebViewStartup.kt "$fixture/Proof.kt" \
  -include-runtime -d "$stage/proof.jar"
java -cp "$stage/stubs.jar:$stage/proof.jar:$platform" dev.collie.prototype.ProofKt
