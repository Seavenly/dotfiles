package dev.collie.prototype

/** All calls happen on the main thread, including eligibility checks for queued alerts. */
internal class CollieAlertDeliveryState {
    private var activity: Any? = null
    private var foreground: Any? = null
    private var generation = 0L
    data class Feed(val generation: Long, val scope: String, val label: String = "")
    private var feeds: Map<String, Feed> = emptyMap()
    private var enabled = false
    private val latestCompletion = mutableMapOf<String, String>()

    companion object {
        const val ACTIVITY = "collie-attention"
        const val COMPLETIONS = "collie-completions"

        // Prioritize completions when both are off. Resume rechecks both channels.
        fun blockedChannel(blocked: (String) -> Boolean): String? =
            listOf(COMPLETIONS, ACTIVITY).firstOrNull(blocked)

        const val LATEST_COMPLETION = "latest-completion"
        val idPattern = Regex("(?:~rx[.][A-Za-z0-9-]+~)?(?:[0-9a-fA-F]{32}|done-[0-9a-fA-F]{32}-[0-9]{1,20}|rex-done-[0-9a-fA-F-]{36}-[0-9a-fA-F]{16})")
        private fun server(id: String) = if (id.startsWith("~rx.")) id.drop(4).substringBefore('~') else ""
        fun isCompletion(id: String): Boolean {
            val local = id.substringAfterLast('~')
            return local.startsWith("done-") || local.startsWith("rex-done-")
        }
        fun notificationTag(id: String): String {
            if (!isCompletion(id)) return id
            val server = server(id)
            return if (server.isEmpty()) LATEST_COMPLETION else "~rx.$server~$LATEST_COMPLETION"
        }
    }

    fun posted(id: String) {
        if (isCompletion(id)) latestCompletion[server(id)] = id
    }

    fun removeTag(id: String): String? {
        if (!isCompletion(id)) return id
        if (latestCompletion[server(id)] != id) return null
        latestCompletion.remove(server(id))
        return notificationTag(id)
    }

    fun attach(owner: Any) {
        activity = owner
    }

    fun isOwner(owner: Any) = activity === owner

    // A replacement Activity can resume before Rust has offered its
    // connection. Keep an authorized service alive until that handoff.
    fun serviceDemand(owner: Any, available: Boolean?, requested: Boolean, permitted: Boolean): Boolean? {
        if (!isOwner(owner)) return null
        if (!permitted) return false
        return available?.let { it && requested }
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

    // A delayed service callback may belong to a previous Activity, to a
    // disconnected server, or to a different connection with the same ID.
    fun configure(nextGeneration: Long, nextFeeds: Map<String, Feed>, enabled: Boolean): Boolean {
        if (nextGeneration < generation) return false
        generation = nextGeneration
        latestCompletion.keys.removeAll { feeds[it]?.scope != nextFeeds[it]?.scope }
        feeds = nextFeeds
        setEnabled(enabled)
        return true
    }

    fun label(id: String): String = feeds[server(id)]?.label.orEmpty()

    fun scope(id: String): String? = feeds[server(id)]?.scope

    fun setEnabled(value: Boolean): Boolean {
        val clear = enabled && !value
        enabled = value
        if (clear) latestCompletion.clear()
        return clear
    }

    fun isCurrent(atGeneration: Long, id: String): Boolean = feeds[server(id)]?.generation == atGeneration

    fun canPost(serviceRunning: Boolean, completion: Boolean = false): Boolean = enabled &&
        (completion || foreground == null) &&
        (activity != null || serviceRunning)
}
