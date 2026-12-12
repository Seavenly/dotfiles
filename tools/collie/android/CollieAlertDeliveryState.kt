package dev.collie.prototype

/** All calls happen on the main thread, including eligibility checks for queued alerts. */
internal class CollieAlertDeliveryState {
    private var activity: Any? = null
    private var foreground: Any? = null
    private var generation = 0L
    private var scope: String? = null
    private var enabled = false
    private var latestCompletion: String? = null

    companion object {
        const val LATEST_COMPLETION = "latest-completion"
        fun isCompletion(id: String) = id.startsWith("done-") || id.startsWith("rex-done-")
        fun notificationTag(id: String) = if (isCompletion(id)) LATEST_COMPLETION else id
    }

    fun posted(id: String) {
        if (isCompletion(id)) latestCompletion = id
    }

    fun removeTag(id: String): String? {
        if (!isCompletion(id)) return id
        if (latestCompletion != id) return null
        latestCompletion = null
        return LATEST_COMPLETION
    }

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
        if (scopeChanged) latestCompletion = null
        return setEnabled(enabled) || scopeChanged
    }

    fun setEnabled(value: Boolean): Boolean {
        val clear = enabled && !value
        enabled = value
        if (clear) latestCompletion = null
        return clear
    }

    fun isCurrent(atGeneration: Long): Boolean = generation != 0L && atGeneration == generation

    fun canPost(serviceRunning: Boolean, completion: Boolean = false): Boolean = enabled &&
        (completion || foreground == null) &&
        (activity != null || serviceRunning)
}
