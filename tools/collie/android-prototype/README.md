# Collie Android prototype

The shared-client build uses the same Collie Command, Today, Review, and Epic
views as desktop. Build it with `./scripts/build-android-prototype.sh --shared`.
The Android package ID and signing key stay the same, so this build can update
an installed Android prototype and reuse its SSH key.

The shared client saves its server settings in private Android storage and
remembers the selected terminal through Collie’s existing preferences. The
optional HQ token enables Today, Review, Epic, and the rest of the HQ-backed
workflows through an SSH forward. Enter the token from the Rex host directly
into the masked field on the phone. Leave the HQ port at 8765 for a standard
Collie HQ installation.

Command shows Sessions and Details as drawers on narrow screens and docks its
panels when there is room. The composer sends to the current terminal. A
separating fold or hinge keeps the workspace within a contiguous display area.

## Original terminal prototype

This prototype opens existing Rex terminals over the phone's NetBird VPN.
It uses the VM's regular SSH service and opens Rex's Unix socket through SSH.
It can list Claude and Codex sessions, display live output and scrollback,
and submit text and common terminal keys.

### Connect from Android

1. Install the arm64 APK and connect the phone to NetBird.
2. In Collie, enter the VM's NetBird address, SSH port and username, and the
   absolute path to the Rex socket. `rex whoami --json` on the VM reports the
   socket in its `endpoint` field. Use the path after `unix://`.
3. Copy the SHA256 fingerprint of the VM's Ed25519 SSH host key from a trusted
   session on the VM. With a default OpenSSH setup, run
   `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`. Paste the fingerprint
   into Collie.
4. Tap **Copy phone’s SSH public key**. Add that public key to the SSH user's
   `~/.ssh/authorized_keys` using your existing trusted SSH connection. Collie
   generates its own key and stores the private half in the prototype's
   Android no-backup directory. Remove the public key from the server when
   you stop testing.
5. Tap **Connect** and select a terminal. Type into the composer and tap
   **Send**. Leave a terminal open, briefly disconnect from NetBird, reconnect,
   and verify Collie resumes the same terminal.

The SSH server must allow Unix-socket forwarding for the configured account
and that account must have access to the Rex socket. Collie keeps the connection
form in memory for this prototype.

## Build

Use Rust 1.99.1, Zig 0.17, Android SDK platform 35, build-tools 35.0.0,
Android NDK r28c, Java 21, Kotlin 2.0.21, Python 3.11 or newer, and pkg-config.
Run these commands from `tools/collie`.

```sh
./scripts/bootstrap.sh
rustup target add --toolchain 1.99.1 aarch64-linux-android
./scripts/build-android-prototype.sh
```

Set `ANDROID_HOME` to the SDK directory. The APK lands in
`target/android-prototype/collie-prototype-arm64-v8a.apk`, or the corresponding
directory under `CARGO_TARGET_DIR`. With Android Platform Tools installed,
pass `--install` to install and start it on a phone attached to adb.
Reusing the same output directory also reuses the local debug signing key.
Set `COLLIE_ANDROID_KEYSTORE` to keep the signing key separately from the
build cache.
