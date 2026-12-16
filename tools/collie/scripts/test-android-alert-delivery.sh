#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cat > "$stage/AlertDeliveryTest.kt" <<'KOTLIN'
package dev.collie.prototype

fun main() {
    // Blocked channels are independent of app-wide notification permission.
    fun blocked(vararg muted: String) = CollieAlertDeliveryState.blockedChannel { it in muted }
    check(blocked() == null)
    check(blocked("collie-completions") == "collie-completions")
    check(blocked("collie-attention") == "collie-attention")
    check(blocked("collie-attention", "collie-completions") == "collie-completions")
    check(blocked("unrelated") == null)
    val state = CollieAlertDeliveryState()
    fun home(generation: Long, scope: String) = mapOf("" to CollieAlertDeliveryState.Feed(generation, scope))
    val activity = Any()
    state.attach(activity)
    state.resume(activity)
    check(state.configure(1, home(1, "first"), true) == true)
    check(!state.canPost(serviceRunning = true))
    check(state.canPost(serviceRunning = true, completion = true))

    var posts = 0
    var removals = 0
    val queued = {
        if (state.isCurrent(1, "attention") && state.canPost(serviceRunning = true)) posts++
    }
    state.pause(activity)
    state.detach(activity)
    queued()
    check(posts == 1)
    if (state.isCurrent(1, "attention")) removals++
    check(removals == 1)
    check(!state.canPost(serviceRunning = false))
    check(state.canPost(serviceRunning = true, completion = true))
    check(!state.canPost(serviceRunning = false, completion = true))

    val replacement = Any()
    state.attach(replacement)
    check(!state.isOwner(activity) && state.isOwner(replacement))
    check(state.serviceDemand(activity, true, true, false) == null) // stale denial
    check(state.serviceDemand(activity, true, true, true) == null) // stale grant
    check(state.serviceDemand(replacement, null, false, true) == null) // awaiting reset
    check(state.serviceDemand(replacement, null, true, false) == false)
    check(state.serviceDemand(replacement, false, true, true) == false)
    check(state.serviceDemand(replacement, true, true, true) == true)
    check(state.serviceDemand(replacement, true, false, true) == false)
    state.resume(replacement)
    state.detach(activity)
    check(!state.canPost(serviceRunning = true))
    check(state.configure(2, home(2, "first"), true) == true) // Recreation keeps delivered alerts.
    val firstTurn = "done-first-1"
    val secondTurn = "rex-done-second"
    check(CollieAlertDeliveryState.notificationTag(firstTurn) == CollieAlertDeliveryState.notificationTag(secondTurn))
    check(CollieAlertDeliveryState.notificationTag("attention") == "attention")
    state.posted(firstTurn)
    state.posted(secondTurn)
    check(state.removeTag(firstTurn) == null)
    check(state.removeTag(secondTurn) == CollieAlertDeliveryState.LATEST_COMPLETION)
    state.pause(replacement)
    check(state.configure(3, home(3, "second"), true) == true) // A new endpoint clears old alerts.
    check(state.configure(2, home(2, "first"), true) == false)
    queued()
    check(posts == 1) // Reject the delayed first endpoint callback.
    check(state.isCurrent(3, "attention") && state.canPost(serviceRunning = true))
    val remote = "~rx.work-1~done-" + "a".repeat(32) + "-2"
    check(CollieAlertDeliveryState.idPattern.matches(remote))
    check(!CollieAlertDeliveryState.idPattern.matches("~rx.~" + remote))
    check(!CollieAlertDeliveryState.idPattern.matches("~rx.bad/server~" + "a".repeat(32)))
    val both = home(3, "second") + ("work-1" to CollieAlertDeliveryState.Feed(4, "remote", "Office"))
    check(state.configure(5, both, true))
    check(state.isCurrent(4, remote) && !state.isCurrent(3, remote))
    check(state.scope(remote) == "remote")
    check(state.label(remote) == "Office" && state.label(firstTurn).isEmpty())
    state.posted(remote)
    state.posted(firstTurn)
    check(state.removeTag(remote) == "~rx.work-1~latest-completion")
    check(state.removeTag(firstTurn) == CollieAlertDeliveryState.LATEST_COMPLETION)
    state.posted(remote)
    val renamed = both + ("work-1" to CollieAlertDeliveryState.Feed(4, "remote", "Lab"))
    check(state.configure(5, renamed, true))
    check(state.label(remote) == "Lab" && state.isCurrent(4, remote))
    check(state.configure(6, home(3, "second"), true))
    check(state.label(remote).isEmpty())
    check(state.scope(remote) == null && !state.isCurrent(4, remote))
    check(state.removeTag(remote) == null)
    check(state.isCurrent(3, firstTurn))
    check(!state.configure(5, both, true))
    check(state.setEnabled(false))
    state.detach(replacement)
    check(!state.canPost(serviceRunning = true))
    println("PASS queued Android alerts, latest completion replacement, and stale removal handling")
}
KOTLIN
kotlinc android/CollieAlertDeliveryState.kt "$stage/AlertDeliveryTest.kt" -include-runtime -d "$stage/test.jar"
java -jar "$stage/test.jar"
