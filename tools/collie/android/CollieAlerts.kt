package dev.collie.prototype

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import org.json.JSONObject

/** Posts the same HQ attention events as Collie's macOS banners. */
internal class CollieAlerts(private val activity: Activity, private val emit: (String) -> Unit) {
    private val manager = activity.getSystemService(NotificationManager::class.java)
    private var generation = 0L
    private var enabled = false
    private var available = false
    private var foreground = false
    private var serviceRequested = false

    private fun channelAllowed() =
        manager.getNotificationChannel(CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE

    private fun permission() = manager.areNotificationsEnabled() && channelAllowed()

    fun resume() {
        foreground = true
        status()
    }

    fun pause() {
        foreground = false
    }

    fun close() {
        available = false
        syncBackgroundConnection()
    }

    private fun syncBackgroundConnection() {
        val shouldRun = available && enabled && permission()
        val service = Intent(activity, CollieAlertService::class.java)
        if (!shouldRun) {
            if (serviceRequested) activity.stopService(service)
            serviceRequested = false
            return
        }
        if (foreground && !serviceRequested) {
            try {
                activity.startForegroundService(service)
                serviceRequested = true
            } catch (_: IllegalStateException) {
                // Android can revoke foreground start eligibility during an activity transition.
                // A later resume retries from a visible window.
            } catch (_: SecurityException) {
                emit(JSONObject().put("error", "Android could not start the background alert connection.").toString())
            }
        }
    }

    fun request() {
        val preferences = activity.getPreferences(Activity.MODE_PRIVATE)
        if (Build.VERSION.SDK_INT >= 33 &&
            activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED &&
            (!preferences.getBoolean("askedForAlerts", false) ||
                activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))
        ) {
            preferences.edit().putBoolean("askedForAlerts", true).apply()
            activity.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), PERMISSION_REQUEST)
        } else if (!manager.areNotificationsEnabled()) {
            activity.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName))
        } else if (!channelAllowed()) {
            activity.startActivity(Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
                .putExtra(Settings.EXTRA_CHANNEL_ID, CHANNEL))
        } else status()
    }

    fun status() {
        emit(JSONObject().put("permission", permission()).toString())
        syncBackgroundConnection()
    }

    fun activate(intent: Intent?) {
        val uri = intent?.data ?: return
        val id = uri.lastPathSegment ?: return
        if (uri.scheme != "collie-alert" || uri.host != "attention" || !ID.matches(id)) return
        emit(JSONObject().put("id", id).toString())
        intent.data = null
    }

    fun dispatch(raw: String) {
        val command = JSONObject(raw)
        when (command.optString("op")) {
            "request" -> request()
            "status" -> status()
            "enabled" -> {
                enabled = command.getBoolean("value")
                if (!enabled) clear()
                syncBackgroundConnection()
            }
            "reset" -> {
                if (generation != 0L) clear()
                generation = command.getLong("generation")
                enabled = command.getBoolean("enabled")
                available = command.getBoolean("available")
                syncBackgroundConnection()
            }
            "remove" -> if (command.optLong("generation") == generation) {
                manager.cancel(command.getString("id"), 1)
            }
            "post" -> {
                val id = command.getString("id")
                if (command.optLong("generation") != generation || foreground ||
                    !enabled || !available || !ID.matches(id) || !permission()
                ) return
                val intent = Intent(activity, CollieActivity::class.java)
                    .setData(Uri.parse("collie-alert://attention/$id"))
                    .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                val pending = PendingIntent.getActivity(activity, 0, intent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
                manager.createNotificationChannel(
                    NotificationChannel(CHANNEL, "Agent requests and waits", NotificationManager.IMPORTANCE_DEFAULT)
                )
                manager.notify(id, 1, Notification.Builder(activity, CHANNEL)
                    .setSmallIcon(android.R.drawable.stat_notify_more)
                    .setContentTitle(command.getString("title"))
                    .setContentIntent(pending)
                    .setAutoCancel(true)
                    .setVisibility(Notification.VISIBILITY_PRIVATE)
                    .build())
            }
        }
    }

    private fun clear() {
        manager.activeNotifications.filter { it.notification.channelId == CHANNEL }
            .forEach { manager.cancel(it.tag, it.id) }
    }

    companion object {
        const val PERMISSION_REQUEST = 34199
        private val ID = Regex("[0-9a-fA-F]{32}")
        private const val CHANNEL = "collie-attention"
    }
}
