package dev.collie.prototype

import android.content.Context
import android.util.Base64
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import org.json.JSONObject
import java.security.SecureRandom
import java.util.UUID

private fun ByteArray.encode() = Base64.encodeToString(this, Base64.NO_WRAP)
private fun String.decode() = Base64.decode(this, Base64.NO_WRAP)

private fun Context.store() = getSharedPreferences("collie-push", Context.MODE_PRIVATE)
private fun Context.devices(): JSONObject {
    val encrypted = store().getString("devices", null) ?: return JSONObject()
    return JSONObject(String(CollieCredentialCrypto.crypt("push", false, encrypted.decode())))
}

internal class ColliePush(
    activity: CollieActivity,
    private val emit: (String) -> Unit,
    private val changed: (Boolean) -> Unit,
) {
    private val app = activity.applicationContext
    private var request = ""
    private var current = ""
    private var labels = emptyMap<String, String>()
    private var pending: JSONObject? = null
    private var renewed = app.store().getLong("renewed", 0L)
    var ready = false
        private set

    fun close() {
        request = ""
        pending = null
    }

    fun resume() {
        if (System.currentTimeMillis() - renewed > 86400000L || storeChanged()) current = ""
    }

    private fun storeChanged() = app.store().getBoolean("refresh", false)

    fun sync(feeds: JSONObject, enabled: Boolean) {
        val servers = feeds.keys().asSequence().sorted().toList()
        val eligible = enabled && servers.isNotEmpty() && servers.all { feeds.getJSONObject(it).optBoolean("hq") }
        val key = if (eligible) servers.joinToString { it + "/" + feeds.getJSONObject(it).getString("scope") } else "-"
        val nextLabels = if (eligible) servers.associateWith {
            feeds.getJSONObject(it).optString("label")
        } else emptyMap()
        val renamed = labels != nextLabels
        labels = nextLabels
        if (current == key) {
            // A rename leaves the binding and any in-flight registration intact.
            if (renamed && ready) runCatching { updateLabels(app.devices()) }
            return
        }
        close()
        current = key
        val stored = runCatching { app.devices() }.getOrDefault(JSONObject())
        val same = eligible && stored.length() == servers.size && servers.all {
            stored.optJSONObject(it)?.optString("scope") == feeds.getJSONObject(it).getString("scope")
        }
        if (same && !storeChanged() && System.currentTimeMillis() - renewed in 0L..86400000L) {
            runCatching { updateLabels(stored) }
            ready = true
            changed(true)
            return
        }
        if (!same) {
            app.store().edit().remove("devices").apply()
            ready = false
            changed(false)
            val remove = JSONObject()
            for (server in stored.keys()) {
                val device = stored.getJSONObject(server)
                if (device.getString("scope") == feeds.optJSONObject(server)?.optString("scope")) {
                    remove.put(server, JSONObject().put("scope", device.getString("scope")).put("registration",
                        JSONObject().put("binding", device.getString("binding")).put("remove", true)))
                }
            }
            if (remove.length() > 0 && !eligible) emit(JSONObject().put("register", remove).toString())
        }
        if (!eligible) return
        val id = UUID.randomUUID().toString()
        request = id
        android.os.Handler(android.os.Looper.getMainLooper()).postDelayed({
            if (request == id) finish(false)
        }, 30000L + 12000L * servers.size)
        runCatching {
            FirebaseMessaging.getInstance().token.addOnCompleteListener { task ->
                if (request != id) return@addOnCompleteListener
                val project = FirebaseApp.getInstance().options.projectId
                if (!task.isSuccessful || project.isNullOrBlank()) {
                    finish(false)
                    return@addOnCompleteListener
                }
                val devices = JSONObject()
                val registrations = JSONObject()
                for (server in servers) {
                    val scope = feeds.getJSONObject(server).getString("scope")
                    val device = stored.optJSONObject(server)?.takeIf { it.getString("scope") == scope }
                        ?: JSONObject().put("scope", scope)
                            .put("binding", UUID.randomUUID().toString().replace("-", ""))
                            .put("secret", ByteArray(32).also { SecureRandom().nextBytes(it) }.encode())
                    devices.put(server, device)
                    val registration = JSONObject(pushRegistration(
                        device::getString, task.result, project,
                    ))
                    registrations.put(server, JSONObject().put("scope", scope).put("registration", registration))
                }
                pending = devices
                emit(JSONObject().put("request", id).put("register", registrations).toString())
            }
        }.onFailure { finish(false) }
    }

    fun result(command: JSONObject) {
        if (request.isNotEmpty() && command.optString("request") == request) finish(command.optBoolean("ok"))
    }

    private fun updateLabels(devices: JSONObject) {
        if (labels.all { (id, label) -> devices.optJSONObject(id)?.optString("label") == label }) return
        app.store().edit().putString("devices", encryptedDevices(devices)).apply()
    }

    private fun encryptedDevices(devices: JSONObject): String {
        for ((id, label) in labels) devices.getJSONObject(id).put("label", label)
        return CollieCredentialCrypto.crypt("push", true, devices.toString().toByteArray()).encode()
    }

    private fun finish(success: Boolean) {
        ready = success && runCatching {
            app.store().edit().putString("devices", encryptedDevices(checkNotNull(pending)))
                .putLong("renewed", System.currentTimeMillis()).remove("refresh").commit()
        }.getOrDefault(false)
        if (!ready) app.store().edit().remove("devices").apply()
        renewed = if (ready) System.currentTimeMillis() else 0L
        close()
        changed(ready)
    }
}

class CollieMessaging : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        store().edit().putBoolean("refresh", true).apply()
    }

    override fun onMessageReceived(message: RemoteMessage) {
        // Never use an incoming server ID or a cleartext title to construct an intent.
        runCatching {
            val binding = message.data.getValue("binding")
            val devices = devices()
            val server = devices.keys().asSequence().single {
                devices.getJSONObject(it).getString("binding") == binding
            }
            val device = devices.getJSONObject(server)
            val sealed = message.data.getValue("sealed").decode()
            val payload = JSONObject(decryptPush(binding, device.getString("secret").decode(), sealed))
            require(System.currentTimeMillis() / 1000 - payload.getLong("at") in -60L..600L)
            val local = payload.getString("id")
            val id = if (server.isEmpty()) local else "~rx.$server~$local"
            require('~' !in local && CollieNotificationDelivery.idPattern.matches(id))
            val active = devices().optJSONObject(server) ?: return
            if (active.optString("binding") == binding) {
                CollieNotificationDelivery.show(this, id, active.getString("scope"),
                    payload.getString("title"), active.optString("label"), payload)
            }
        }
    }
}
