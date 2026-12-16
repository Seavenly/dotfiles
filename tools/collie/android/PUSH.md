# Android package migration and encrypted push

This is a staged rollout. Keep the current install until migration, an actual
completion and the new update feed have all been checked on the phone.

## Build and install order

1. Build a bridge release with `scripts/build-android.sh --release --legacy-bridge` and
   `COLLIE_FIREBASE_CONFIG` unset. Use the existing signing key and a higher
   version code for the upgrade from 0.2.211. Add `--publish` to target the
   existing root feed. Install this update first.
2. Register the Android application ID `io.github.seavenly.collie` in the
   selected Firebase project. The older Kotlin and JNI namespace stays internal.
   Save the Android client JSON outside the checkout. Keep service account
   credentials exclusively on the HQ host.
3. Use the regular SDK, NDK, Rune, Rust and signing setup plus SDK platform 36,
   Gradle 8.11.1 and JDK 17. Run
   `COLLIE_FIREBASE_CONFIG=/private/path/google-services.json scripts/build-android.sh --release`.
   Verify the application ID and signing certificate with aapt2 and apksigner.
4. After installing the bridge, open **Collie Classic** and use **Check for
   updates** again. Follow the bridge’s prompts. If it offers
   **Download**, open the saved APK in Downloads to install alongside Classic.
   Stop if Play Protect blocks the app. Open **Collie**. On first launch the bridge checks
   the requesting UID, package and signature. The new app checks the provider
   and signer before importing. Only the SSH key, two server profile files
   and command preferences are eligible. The new app re-encrypts the protected
   files under its own Keystore key and commits the directory in one rename.
   The Binder transfer is limited to 384 KiB. A failed import leaves the old
   app untouched. A first launch without the bridge initializes a fresh
   directory, and subsequent launches never overwrite an existing directory.
5. Check every server, drafts, pins, host fingerprints, terminal input and
   approvals. Grant notification permission to the new app. Verify a background
   completion and tap through to its originating server. Disable alerts in
   the old app to avoid duplicate notifications. Android installation and
   notification permissions do not transfer automatically.

Use `COLLIE_FIREBASE_CONFIG=/private/path/google-services.json scripts/build-android.sh --publish`
for the new package after device testing. The new app uses the separate
`/app/` directory under the SSH-forwarded release server. The legacy feed
remains at the root for pre-bridge versions. Publish the new app first so
Classic can offer the migration immediately. Each publisher rejects the other application ID and
checks the pinned signing certificate.

## Repeat releases on the Collie VM

Use the existing Android build environment and the original signing key.
For new builds on this VM, add these settings before running the publisher.
The native toolchain can keep its existing Java runtime. Gradle needs a full
JDK with javac.

```sh
push_tools="$HOME/.cache/collie-build/android-tools/push"
export GRADLE_USER_HOME="$push_tools/cache"
export GRADLE_OPTS="-Dorg.gradle.java.home=$push_tools/jdk"
export PATH="$push_tools/gradle-8.11.1/bin:$PATH"
export COLLIE_FIREBASE_CONFIG="$HOME/.config/collie/firebase/google-services.json"
scripts/build-android.sh --publish
```

Keep using the Firebase project `seavenly-collie`. Only the Android client
configuration belongs in the build. Never use the HQ sender key here.
The bridge is a one-time upgrade. Future releases go to the app feed only.

## HQ setup

Use a dedicated service account authorized to send FCM messages in the
same project. Restrict access to its JSON file to the service user. Install
`google-auth[requests]` and `cryptography` in the HQ interpreter environment.
Deploy `scripts/hq_push.py` and `scripts/hq_activity.py` alongside the updated HQ host and set
`COLLIE_FCM_CREDENTIALS` to the absolute service account file path in that
service only. Restart the service during an agreed maintenance window.
Repeat on each participating HQ server. Without the variable HQ does not
start a push worker.

Registration travels over the existing authenticated HQ connection. The
sender requests FCM validation before accepting a registration. A server
without support or a failed registration keeps the phone on live alerts.
The server stores token and key material in a private push.sqlite3 file.
Protect this file and backups like credentials. Google receives routing
metadata, a random binding and encrypted data. Titles and event IDs are
inside AES-256-GCM, authenticated against the per-server binding.
With multiple servers, Collie adds the saved server name on the phone.
It stays in encrypted device storage. Renaming a server keeps its existing
binding, and the registration payload excludes the local label.
Completion previews include a short excerpt of the reply, the matching
prompt and a workspace name inside that encrypted payload. The server
stores at most 60 current preview rows in the private HQ database and
prunes entries older than a day hourly. A missing reply falls back to the
task title. The public lock-screen version omits the preview. A user who
allows sensitive lock-screen content can still see private notifications.

**Reply** opens Android’s inline editor. Submitting the text opens the
matching agent in Collie for review. Only the user can send it from the
composer. An existing draft or active handoff blocks insertion. No server
login or SSH key goes to Firebase.

## Limits and verification

- Delivery covers HQ agent completions, questions and targeted waits.
  Unmanaged Rex-only completions on a push-enabled HQ require a separate
  event source. Test this case before rollout.
- HQ observes local changes once per second. No idle network polling is
  required by the sender. New events expire after ten minutes. Events during
  an HQ outage and pending retries across a restart can be missed.
- Registrations expire after 30 days. Resume renews after a day and picks up
  token changes. Reopen the app after a token reset. Disconnected profiles
  are ignored locally and inaccessible remote registrations age out.
- If a terminal works but Phone alerts are missing, open **Servers** and
  check the affected server's **Connection details** for HQ status.
  Android attaches Rex once and subscribes to that same catalog for alerts.
  An HQ retry must reuse the catalog. Exercise both paths with
  `cargo test --lib --features android-client ssh_alerts_reuse_attached_rex`.
- On the host, check `journalctl --user -u collie-hq --since "15 minutes ago"`.
  An “FCM accepted completion” entry confirms handoff to Firebase. Delivery
  to the device and display by Android still need a phone check. The log
  omits tokens, binding IDs, titles, and message content.
- Run `python3 scripts/test-hq-push.py`, `scripts/test-android-push.sh`,
  `python3 scripts/test-android-feed.py`, `scripts/test-android-update.sh`
  and `scripts/test-android-alert-delivery.sh`. Use the push Python environment
  and the build JDK and Kotlin compiler. If your build shell uses a different
  Python, set `COLLIE_HQ_PYTHON` to the interpreter with `cryptography`
  for `scripts/test-android-push.sh`. Offline tests cannot prove background
  delivery by Google Play services or migration on a real Android device.
