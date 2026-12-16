package dev.collie.prototype

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.RemoteInput
import android.os.Build
import android.graphics.Typeface
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.style.StyleSpan
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import org.json.JSONObject

/** Posts or removes queued alerts on the main thread, independent of any Activity. */
internal object CollieNotificationDelivery {
    private const val CHANNEL = CollieAlertDeliveryState.ACTIVITY
    private const val COMPLETIONS = CollieAlertDeliveryState.COMPLETIONS
    private const val SCOPE = "dev.collie.alert.scope"
    internal val idPattern = CollieAlertDeliveryState.idPattern
    private val handler = Handler(Looper.getMainLooper())
    private val state = CollieAlertDeliveryState()

    fun attach(owner: Any) = state.attach(owner)
    fun isOwner(owner: Any) = state.isOwner(owner)
    fun serviceDemand(owner: Any, available: Boolean?, requested: Boolean, permitted: Boolean) =
        state.serviceDemand(owner, available, requested, permitted)
    fun resume(owner: Any) = state.resume(owner)
    fun pause(owner: Any) = state.pause(owner)
    fun detach(owner: Any) = state.detach(owner)

    fun configure(context: Context, nextGeneration: Long, feeds: JSONObject, enabled: Boolean): Boolean {
        val next = feeds.keys().asSequence().associateWith { server ->
            val feed = feeds.getJSONObject(server)
            CollieAlertDeliveryState.Feed(feed.getLong("generation"), feed.getString("scope"), feed.optString("label"))
        }
        if (!state.configure(nextGeneration, next, enabled)) return false
        // Preserve alerts belonging to other servers when one disconnects.
        // A process restart can leave notifications from an earlier profile.
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.activeNotifications.filter { item ->
            val scope = item.notification.extras.getString(SCOPE)
            item.notification.channelId in listOf(CHANNEL, COMPLETIONS) &&
                (!enabled || scope == null || scope != state.scope(item.tag.orEmpty()))
        }.forEach { manager.cancel(it.tag, it.id) }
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
            if (!state.isCurrent(command.optLong("generation"), id) || !idPattern.matches(id)) return@post
            val manager = app.getSystemService(NotificationManager::class.java)
            val completion = CollieAlertDeliveryState.isCompletion(id)
            if (operation == "remove") {
                state.removeTag(id)?.let { manager.cancel(it, 1) }
            } else if (state.canPost(CollieAlertService.running, completion) && permission(manager)) {
                val scope = state.scope(id) ?: return@post
                show(app, id, scope, command.getString("title"), state.label(id))
                state.posted(id)
            }
        }
        return true
    }

    const val REPLY = "collie.notification.reply"

    fun show(
        app: Context, id: String, scope: String, fullTitle: String, serverLabel: String,
        preview: JSONObject? = null,
    ) {
        val manager = app.getSystemService(NotificationManager::class.java)
        if (!permission(manager)) return
        val completion = CollieAlertDeliveryState.isCompletion(id)
        val channel = if (completion) COMPLETIONS else CHANNEL
        val intent = Intent(app, CollieActivity::class.java)
            .setData(Uri.parse("collie-alert://attention/$id?scope=$scope"))
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val pending = PendingIntent.getActivity(app, 0, intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        manager.createNotificationChannel(
            if (completion) NotificationChannel(COMPLETIONS, "Agent completions", NotificationManager.IMPORTANCE_HIGH)
            else NotificationChannel(CHANNEL, "Agent activity", NotificationManager.IMPORTANCE_DEFAULT)
        )
        val title = if (completion) fullTitle.substringBefore(" · ") else fullTitle
        val task = if (completion) fullTitle.substringAfter(" · ", "") else ""
        val notification = Notification.Builder(app, channel)
            .setSmallIcon(smallIcon(app))
            .setOnlyAlertOnce(true)
            .setContentTitle(title)
            .addExtras(android.os.Bundle().apply { putString(SCOPE, scope) })
            .setContentIntent(pending)
            .setAutoCancel(true)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
        if (serverLabel.isNotBlank()) notification.setSubText(serverLabel)
        val reply = preview?.optString("reply").orEmpty()
        if (completion && reply.isNotBlank()) {
            val space = preview?.optString("space").orEmpty()
            val prompt = preview?.optString("prompt").orEmpty()
            val contextLine = if (prompt.isBlank()) task else "You: $prompt"
            val expanded = SpannableStringBuilder(reply)
            expanded.setSpan(StyleSpan(Typeface.BOLD), 0, reply.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            if (contextLine.isNotBlank()) expanded.append("\n").append(contextLine)
            val context = space.ifBlank { task }
            notification.setSubText(listOf(serverLabel, context).filter { it.isNotBlank() }.joinToString(" · "))
                .setContentTitle(reply)
                .setContentText(contextLine)
                .setStyle(Notification.BigTextStyle().setBigContentTitle("").bigText(expanded))
                .setPublicVersion(Notification.Builder(app, channel)
                    .setSmallIcon(smallIcon(app)).setContentTitle(title).build())
        } else if (task.isNotEmpty()) {
            notification.setContentText(task)
                .setStyle(Notification.BigTextStyle().bigText(task))
        }
        if (completion && id.substringAfterLast('~').startsWith("done-") && app.packageName == CURRENT) {
            // Android fills in only the reply text. Pin the private Activity, server
            // fingerprint and completion ID on a dedicated one-shot intent.
            val replyIntent = Intent(intent).setAction(REPLY)
            val mutable = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
            val action = PendingIntent.getActivity(app, 0, replyIntent,
                mutable or PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_CANCEL_CURRENT)
            val input = RemoteInput.Builder(REPLY).setLabel("Draft reply · Review in Collie").build()
            val builder = Notification.Action.Builder(null, "Reply", action)
                .addRemoteInput(input).setAllowGeneratedReplies(false)
            if (Build.VERSION.SDK_INT >= 28) builder.setSemanticAction(Notification.Action.SEMANTIC_ACTION_REPLY)
            if (Build.VERSION.SDK_INT >= 31) builder.setAuthenticationRequired(true)
            notification.addAction(builder.build())
        }
        manager.notify(CollieAlertDeliveryState.notificationTag(id), 1, notification.build())
    }

    private fun clear(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.activeNotifications.filter { it.notification.channelId in listOf(CHANNEL, COMPLETIONS) }
            .forEach { manager.cancel(it.tag, it.id) }
    }
}
