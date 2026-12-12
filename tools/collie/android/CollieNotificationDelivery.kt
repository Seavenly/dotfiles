package dev.collie.prototype

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import org.json.JSONObject

/** Posts or removes queued alerts on the main thread, independent of any Activity. */
internal object CollieNotificationDelivery {
    const val CHANNEL = "collie-attention"
    private const val COMPLETIONS = "collie-completions"
    internal val idPattern = Regex("(?:[0-9a-fA-F]{32}|done-[0-9a-fA-F]{32}-[0-9]{1,20}|rex-done-[0-9a-fA-F-]{36}-[0-9a-fA-F]{16})")
    private val handler = Handler(Looper.getMainLooper())
    private val state = CollieAlertDeliveryState()
    private var cleanedLegacyCompletions = false

    fun attach(owner: Any) = state.attach(owner)
    fun resume(owner: Any) = state.resume(owner)
    fun pause(owner: Any) = state.pause(owner)
    fun detach(owner: Any) = state.detach(owner)

    fun configure(context: Context, nextGeneration: Long, nextScope: String, enabled: Boolean): Boolean {
        val clearOld = state.configure(nextGeneration, nextScope, enabled) ?: return false
        if (clearOld) clear(context)
        if (!cleanedLegacyCompletions) {
            val manager = context.getSystemService(NotificationManager::class.java)
            manager.activeNotifications.filter {
                it.notification.channelId == COMPLETIONS &&
                    it.tag != CollieAlertDeliveryState.LATEST_COMPLETION
            }.forEach { manager.cancel(it.tag, it.id) }
            cleanedLegacyCompletions = true
        }
        return true
    }

    fun setEnabled(context: Context, value: Boolean) {
        if (state.setEnabled(value)) clear(context)
    }

    fun permission(manager: NotificationManager): Boolean = manager.areNotificationsEnabled()

    fun smallIcon(context: Context): Int =
        context.resources.getIdentifier("collie_status", "drawable", context.packageName)
            .takeIf { it != 0 } ?: android.R.drawable.stat_notify_more

    fun enqueue(context: Context, raw: String): Boolean {
        val command = JSONObject(raw)
        val operation = command.optString("op")
        if (operation != "post" && operation != "remove") return false
        val app = context.applicationContext
        handler.post {
            val id = command.optString("id")
            if (!state.isCurrent(command.optLong("generation")) || !idPattern.matches(id)) return@post
            val manager = app.getSystemService(NotificationManager::class.java)
            val completion = CollieAlertDeliveryState.isCompletion(id)
            val channel = if (completion) COMPLETIONS else CHANNEL
            if (operation == "remove") {
                state.removeTag(id)?.let { manager.cancel(it, 1) }
            } else if (state.canPost(CollieAlertService.running, completion) && permission(manager)) {
                val intent = Intent(app, CollieActivity::class.java)
                    .setData(Uri.parse("collie-alert://attention/$id"))
                    .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                val pending = PendingIntent.getActivity(app, 0, intent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
                manager.createNotificationChannel(
                    if (completion) NotificationChannel(COMPLETIONS, "Agent completions", NotificationManager.IMPORTANCE_HIGH)
                    else NotificationChannel(CHANNEL, "Agent activity", NotificationManager.IMPORTANCE_DEFAULT)
                )
                val fullTitle = command.getString("title")
                val title = if (completion) fullTitle.substringBefore(" · ") else fullTitle
                val task = if (completion) fullTitle.substringAfter(" · ", "") else ""
                val notification = Notification.Builder(app, channel)
                    .setSmallIcon(smallIcon(app))
                    .setOnlyAlertOnce(true)
                    .setContentTitle(title)
                    .setContentIntent(pending)
                    .setAutoCancel(true)
                    .setVisibility(Notification.VISIBILITY_PRIVATE)
                if (task.isNotEmpty()) {
                    notification.setContentText(task)
                        .setStyle(Notification.BigTextStyle().bigText(task))
                }
                manager.notify(CollieAlertDeliveryState.notificationTag(id), 1, notification.build())
                state.posted(id)
            }
        }
        return true
    }

    private fun clear(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.activeNotifications.filter { it.notification.channelId in listOf(CHANNEL, COMPLETIONS) }
            .forEach { manager.cancel(it.tag, it.id) }
    }
}
