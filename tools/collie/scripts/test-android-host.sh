#!/usr/bin/env bash
set -euo pipefail
# Exercise the actual JNI host against distinct JVM objects without an Android device.
cd "$(dirname "$0")/.."
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/src"
cat > "$stage/Cargo.toml" <<'CARGO'
[package]
name = "collie-lifecycle"
version = "0.0.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[lints.rust]
unexpected_cfgs = { level = "warn", check-cfg = ['cfg(collie_webview)'] }

[dependencies]
jni = "0.21"
tokio = { version = "1", features = ["sync"] }
serde_json = "1"
CARGO
ln -s "$PWD/src/polling.rs" "$stage/src/polling.rs"
ln -s "$PWD/src/android_host.rs" "$stage/src/android_host.rs"
cat > "$stage/src/lib.rs" <<'RUST'
#![allow(dead_code)]
mod android_host;
mod polling;
mod system_back { pub fn dispatching(_: bool) {} }
use jni::{JNIEnv, objects::JObject, sys::jboolean};

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_install(
    mut env: JNIEnv<'_>, activity: JObject<'_>,
) -> jboolean {
    android_host::install(&mut env, &activity).is_ok().into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_visible(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jboolean {
    let subscription = android_host::catalog_interest();
    let demand = *subscription.borrow();
    (demand.visible && android_host::interest().visible).into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_reduced(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jboolean {
    android_host::reduced_motion().into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_collie_prototype_CollieActivity_networkSample(
    _: JNIEnv<'_>, _: JObject<'_>,
) -> jni::sys::jlong {
    android_host::network_bytes().map_or(-1, |bytes| bytes as i64)
}
RUST
cat > "$stage/Test.kt" <<'KOTLIN'
package dev.collie.prototype
class CollieActivity {
    var bytes = -1L
    var samples = 0
    fun collieNetworkBytes(): Long {
        samples += 1
        return bytes
    }
    external fun networkSample(): Long
    external fun install(): Boolean
    external fun setActivityVisible(visible: Boolean)
    external fun setReducedMotion(reduced: Boolean)
    external fun detachCollieHost()
    external fun visible(): Boolean
    external fun reduced(): Boolean
}

fun main(argv: Array<String>) {
    System.load(argv.single())
    val old = CollieActivity()
    check(old.install())
    old.setActivityVisible(true)
    check(old.visible())
    check(old.samples == 0)
    check(old.networkSample() == -1L)
    old.bytes = 5_000_000_000L
    check(old.networkSample() == old.bytes)
    val fresh = CollieActivity()
    check(fresh.install())
    check(!fresh.visible()) { "A new Activity must start in the background" }
    fresh.setActivityVisible(true)
    fresh.setReducedMotion(true)
    old.setActivityVisible(false)
    old.setReducedMotion(false)
    old.detachCollieHost()
    check(fresh.visible()) { "A stale onStop hid the current activity" }
    check(fresh.reduced()) { "A stale onResume overrode reduced motion" }
    fresh.bytes = 6_000_000_000L
    check(fresh.samples == 0)
    check(fresh.networkSample() == fresh.bytes)
    check(old.samples == 2 && fresh.samples == 1)
    fresh.setActivityVisible(false)
    check(!fresh.visible())
    fresh.setActivityVisible(true)
    fresh.detachCollieHost()
    check(!fresh.visible()) { "Detaching must clear visibility" }
    old.setActivityVisible(true)
    check(!old.visible()) { "Delayed onStart must not revive a detached activity" }
    check(fresh.networkSample() == -1L && fresh.samples == 1)
    println("PASS on-demand 64-bit traffic samples, unsupported counters and detachment")
    println("PASS replacement activity visibility, reduced motion, late callbacks and teardown")
}
KOTLIN
# Use the same offline dependency versions as Collie (including transitive pins).
cp Cargo.lock "$stage/Cargo.lock"
export CARGO_TARGET_DIR="$stage/target"
cd "$stage"
cargo build --offline --quiet
kotlinc Test.kt -include-runtime -d test.jar
case "$(uname)" in
    Darwin) suffix=dylib ;;
    *) suffix=so ;;
esac
java -jar test.jar "$stage/target/debug/libcollie_lifecycle.$suffix"
