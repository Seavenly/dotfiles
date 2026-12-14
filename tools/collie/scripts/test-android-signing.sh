#!/usr/bin/env bash
# Exercise the actual APK signer without accessing the operator's keys.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
export HOME="$stage"
unset COLLIE_ANDROID_KEYSTORE COLLIE_ANDROID_PASSWORD_FILE
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:?Set ANDROID_HOME}}"
tools="$sdk/build-tools/35.0.0"
cat > "$stage/AndroidManifest.xml" <<'XML'
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="io.collie.test">
    <uses-sdk android:minSdkVersion="26" />
    <application android:hasCode="false" />
</manifest>
XML
"$tools/aapt2" link -I "$sdk/platforms/android-35/android.jar" --manifest "$stage/AndroidManifest.xml" -o "$stage/input.apk"
sign_fixture() {
    python3 scripts/sign-android.py "$1" "$tools/apksigner" "$stage/cache" "$stage/input.apk" "$stage/output.apk"
}
expect_rejection() {
    if sign_fixture release > "$stage/error" 2>&1; then
        echo "Unexpected release signing success" >&2
        exit 1
    fi
    grep -Fq "$1" "$stage/error" || { cat "$stage/error"; exit 1; }
    test ! -e "$stage/output.apk"
}
expect_rejection 'android-signing.sha256'
sign_fixture dev
config="$HOME/.config/collie"
mkdir -p "$config"
"$tools/apksigner" verify --print-certs "$stage/output.apk" |
    awk '/certificate SHA-256 digest:/ {print $NF}' > "$config/android-signing.sha256"
rm "$stage/output.apk"
expect_rejection 'key.p12'
cp -R "$stage/cache/development-signing" "$config/android-signing"
chmod 644 "$config/android-signing/password"
expect_rejection 'owner-only'
chmod 600 "$config/android-signing/password"
sign_fixture release
"$tools/apksigner" verify "$stage/output.apk"
rm "$stage/output.apk"
printf '%064d\n' 0 > "$config/android-signing.sha256"
expect_rejection 'pinned certificate'
echo "PASS separate development key and fail-closed Android release signing"
