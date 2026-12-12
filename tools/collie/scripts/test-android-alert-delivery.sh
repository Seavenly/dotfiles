#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cat > "$stage/AlertDeliveryTest.kt" <<'KOTLIN'
package dev.collie.prototype

fun main() {
    val state = CollieAlertDeliveryState()
    val activity = Any()
    state.attach(activity)
    state.resume(activity)
    check(state.configure(1, "first", true) == false)
    check(!state.canPost(serviceRunning = true))
    check(state.canPost(serviceRunning = true, completion = true))

    var posts = 0
    var removals = 0
    val queued = {
        if (state.isCurrent(1) && state.canPost(serviceRunning = true)) posts++
    }
    state.pause(activity)
    state.detach(activity)
    queued()
    check(posts == 1)
    if (state.isCurrent(1)) removals++
    check(removals == 1)
    check(!state.canPost(serviceRunning = false))
    check(state.canPost(serviceRunning = true, completion = true))
    check(!state.canPost(serviceRunning = false, completion = true))

    val replacement = Any()
    state.attach(replacement)
    state.resume(replacement)
    state.detach(activity)
    check(!state.canPost(serviceRunning = true))
    check(state.configure(2, "first", true) == false) // Recreation keeps delivered alerts.
    val firstTurn = "done-first-1"
    val secondTurn = "rex-done-second"
    check(CollieAlertDeliveryState.notificationTag(firstTurn) == CollieAlertDeliveryState.notificationTag(secondTurn))
    check(CollieAlertDeliveryState.notificationTag("attention") == "attention")
    state.posted(firstTurn)
    state.posted(secondTurn)
    check(state.removeTag(firstTurn) == null)
    check(state.removeTag(secondTurn) == CollieAlertDeliveryState.LATEST_COMPLETION)
    state.pause(replacement)
    check(state.configure(3, "second", true) == true) // A new endpoint clears old alerts.
    check(state.configure(2, "first", true) == null)
    queued()
    check(posts == 1) // Reject the delayed first endpoint callback.
    check(state.isCurrent(3) && state.canPost(serviceRunning = true))
    check(state.setEnabled(false))
    state.detach(replacement)
    check(!state.canPost(serviceRunning = true))
    println("PASS queued Android alerts, latest completion replacement, and stale removal handling")
}
KOTLIN
kotlinc android/CollieAlertDeliveryState.kt "$stage/AlertDeliveryTest.kt" -include-runtime -d "$stage/test.jar"
java -jar "$stage/test.jar"
