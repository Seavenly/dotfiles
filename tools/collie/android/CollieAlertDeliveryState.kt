package dev.collie.prototype

/** All calls happen on the main thread, including eligibility checks for queued alerts. */
internal class CollieAlertDeliveryState {
    private var activity: Any? = null
    private var foreground: Any? = null
    private var generation = 0L
    private var scope: String? = null
    private var enabled = false

    fun attach(owner: Any) {
        activity = owner
    }

    fun resume(owner: Any) {
        if (activity === owner) foreground = owner
    }

    fun pause(owner: Any) {
        if (foreground === owner) foreground = null
    }

    fun detach(owner: Any) {
        pause(owner)
        if (activity === owner) activity = null
    }

    /** Returns whether to clear old alerts or null when this update is stale. */
    fun configure(nextGeneration: Long, nextScope: String, enabled: Boolean): Boolean? {
        if (nextGeneration < generation) return null
        val scopeChanged = scope != null && scope != nextScope
        generation = nextGeneration
        scope = nextScope
        return setEnabled(enabled) || scopeChanged
    }

    fun setEnabled(value: Boolean): Boolean {
        val clear = enabled && !value
        enabled = value
        return clear
    }

    fun isCurrent(atGeneration: Long): Boolean = generation != 0L && atGeneration == generation

    fun canPost(serviceRunning: Boolean, completion: Boolean = false): Boolean = enabled &&
        (completion || foreground == null) &&
        (activity != null || serviceRunning)
}
