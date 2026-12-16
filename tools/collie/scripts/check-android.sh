#!/usr/bin/env bash
# Local Android release checks. Never publishes an APK or contacts a phone.
set -euo pipefail
cd "$(dirname "$0")/.."

python="${COLLIE_HQ_PYTHON:-${RUNE_HQ_PYTHON:-python3}}"
if [[ ! -f "${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}/platforms/android-35/android.jar" ]]; then
    echo "Set ANDROID_HOME to an Android SDK with platform 35 installed." >&2
    exit 1
fi

# Run the real update client and loopback server together in the same suite.
# Stop on failure so the failing command is the last one printed.
echo "Checking Android release feed"
"$python" scripts/test-android-feed.py
echo "Checking HQ push registration and delivery"
"$python" scripts/test-hq-push.py
for check in signing update host webview push alert-delivery; do
    echo "Checking test-android-$check.sh"
    bash "scripts/test-android-$check.sh"
done
echo "Passed all eight Android checks."
