package dev.collie.prototype

import android.Manifest
import android.app.Activity
import android.app.NotificationManager
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import org.json.JSONObject

/** Manages the Activity's alert controls, permissions and activation intents. */
internal class CollieAlerts(private val activity: CollieActivity, private val emit: (String) -> Unit) {
    private val manager = activity.getSystemService(NotificationManager::class.java)
    private var enabled = false
    private var available: Boolean? = null
    private var foreground = false
    private var serviceRequested = false

    private var feeds = JSONObject()
    private val push = ColliePush(activity, emit) { ready ->
        if (CollieNotificationDelivery.isOwner(this)) {
            emit(JSONObject().put("push", ready).toString())
            syncBackgroundConnection()
        }
    }

    init {
        CollieNotificationDelivery.attach(this)
    }

    private fun blockedChannel() = CollieAlertDeliveryState.blockedChannel { id ->
        manager.getNotificationChannel(id)?.importance == NotificationManager.IMPORTANCE_NONE
    }

    private fun openSettings(channel: String?) {
        val app = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
            .putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
        val target = if (channel == null) app else Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
            .putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName)
            .putExtra(Settings.EXTRA_CHANNEL_ID, channel)
        runCatching { activity.startActivity(target) }
            .recoverCatching { activity.startActivity(app) }
            .onFailure { emit(JSONObject().put("error", "Open Android notification settings for Collie.").toString()) }
    }

    private fun permission() = CollieNotificationDelivery.permission(manager)

    fun resume() {
        foreground = true
        push.resume()
        CollieNotificationDelivery.resume(this)
        if (!CollieAlertService.running) serviceRequested = false
        status()
    }

    fun pause() {
        foreground = false
        CollieNotificationDelivery.pause(this)
    }

    fun close() {
        push.close()
        CollieNotificationDelivery.detach(this)
    }

    private fun syncBackgroundConnection() {
        val shouldRun = CollieNotificationDelivery.serviceDemand(this, available, enabled, permission()) ?: return
        push.sync(feeds, shouldRun)
        val service = Intent(activity, CollieAlertService::class.java)
        if (!shouldRun || push.ready) {
            if (serviceRequested || CollieAlertService.running) activity.stopService(service)
            if (serviceRequested) activity.cancelCollieAlertServiceStart()
            serviceRequested = false
            return
        }
        if (foreground && !serviceRequested && !CollieAlertService.running && activity.prepareCollieAlertService()) {
            try {
                serviceRequested = activity.startForegroundService(service) != null
                if (!serviceRequested) activity.cancelCollieAlertServiceStart()
            } catch (_: IllegalStateException) {
                // Android can revoke foreground start eligibility during an activity transition.
                // A later resume retries from a visible window.
                activity.cancelCollieAlertServiceStart()
            } catch (_: SecurityException) {
                activity.cancelCollieAlertServiceStart()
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
        } else if (!permission()) {
            openSettings(null)
        } else status()
    }

    fun status() {
        if (!CollieNotificationDelivery.isOwner(this)) return
        val allowed = permission()
        val blocked = if (allowed) blockedChannel() else null
        emit(JSONObject().put("permission", allowed).put("blockedChannel", blocked).toString())
        syncBackgroundConnection()
    }

    fun activate(intent: Intent?) {
        val uri = intent?.data ?: return
        val id = uri.lastPathSegment ?: return
        if (uri.scheme != "collie-alert" || uri.host != "attention" ||
            !CollieNotificationDelivery.idPattern.matches(id)) return
        val event = JSONObject().put("id", id).put("scope", uri.getQueryParameter("scope"))
        if (intent.action == CollieNotificationDelivery.REPLY && activity.packageName == CURRENT) {
            android.app.RemoteInput.getResultsFromIntent(intent)
                ?.getCharSequence(CollieNotificationDelivery.REPLY)?.toString()
                ?.let { event.put("reply", it) }
        }
        emit(event.toString())
        intent.data = null
    }

    fun dispatch(raw: String) {
        if (!CollieNotificationDelivery.isOwner(this)) return
        val command = JSONObject(raw)
        when (command.optString("op")) {
            "pushResult" -> push.result(command)
            "request" -> request()
            "status" -> status()
            "channelSettings" -> openSettings(if (permission()) blockedChannel() else null)
            "enabled" -> {
                enabled = command.getBoolean("value")
                CollieNotificationDelivery.setEnabled(activity, enabled && available == true)
                syncBackgroundConnection()
            }
            "reset" -> {
                val enabled = command.getBoolean("enabled")
                val available = command.getBoolean("available")
                if (!CollieNotificationDelivery.configure(
                        activity, command.getLong("generation"), command.getJSONObject("feeds"), enabled && available,
                    )) return
                feeds = command.getJSONObject("feeds")
                this.enabled = enabled
                this.available = available
                syncBackgroundConnection()
            }
        }
    }

    companion object {
        const val PERMISSION_REQUEST = 34199
    }
}
