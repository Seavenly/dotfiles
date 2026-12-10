package dev.collie.prototype

import android.app.Activity
import android.app.AlertDialog
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.view.Gravity
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URI
import java.lang.ref.WeakReference

internal class CollieUpdates(private val activity: Activity) {
    private var working = false
    private var afterPermission: (() -> Unit)? = null

    fun resume() {
        CollieUpdateReceiver.resume(activity)
        val install = afterPermission
        afterPermission = null
        if (activity.packageManager.canRequestPackageInstalls()) install?.invoke()
    }

    fun pause() = CollieUpdateReceiver.pause(activity)

    fun check(origin: String) {
        run("Checking for updates…", {
            val parsed = URI(origin)
            require(parsed.scheme == "http" && parsed.host == "127.0.0.1" &&
                parsed.port in 1..65535 && parsed.rawUserInfo == null && parsed.rawPath.isEmpty() &&
                parsed.rawQuery == null && parsed.rawFragment == null) { "Invalid Collie update connection." }
            request(parsed, "/collie-android-latest.json") { connection ->
                val raw = ByteArray(8193)
                var length = 0
                connection.inputStream.use { input ->
                    while (length < raw.size) {
                        val read = input.read(raw, length, raw.size - length)
                        if (read < 0) break
                        length += read
                    }
                }
                require(length <= 8192) { "The release feed is too large." }
                val json = JSONObject(String(raw, 0, length, Charsets.UTF_8))
                CollieRelease(json.getString("version"), json.getLong("versionCode"),
                    json.getLong("bytes"), json.getString("sha256"))
            }
        }) { release ->
            val current = version(installed())
            if (release.code <= current) {
                dialog("Collie is up to date", "You’re running ${installed().versionName}.")
            } else {
                AlertDialog.Builder(activity)
                    .setTitle("Collie ${release.version} is available")
                    .setMessage("Download the signed update and open the Android installer.")
                    .setNegativeButton("Cancel", null)
                    .setPositiveButton("Download and install") { _, _ ->
                        requestInstall { download(URI(origin), release) }
                    }.show()
            }
        }
    }

    private fun requestInstall(install: () -> Unit) {
        if (activity.packageManager.canRequestPackageInstalls()) {
            install()
            return
        }
        AlertDialog.Builder(activity)
            .setTitle("Allow updates from Collie")
            .setMessage("Allow this source in Android Settings. Collie will then open the installer for your approval.")
            .setNegativeButton("Cancel", null)
            .setPositiveButton("Open Settings") { _, _ ->
                afterPermission = install
                try {
                    activity.startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.fromParts("package", activity.packageName, null)))
                } catch (_: Exception) {
                    afterPermission = null
                    dialog("Couldn’t open settings", "Android couldn’t open its install permission settings.")
                }
            }.show()
    }

    private fun download(origin: URI, release: CollieRelease) {
        run("Downloading Collie ${release.version}…", { report ->
            val apk = File.createTempFile("collie-update-", ".apk", activity.cacheDir)
            try {
                request(origin, release.path) { connection ->
                    connection.inputStream.use { input ->
                        apk.outputStream().buffered().use { output ->
                            var reported = -1
                            release.verifyAndCopy(input, output) { copied ->
                                val percent = (100 * copied / release.bytes).toInt()
                                if (percent != reported) {
                                    reported = percent
                                    report("Downloading Collie ${release.version}…", percent)
                                }
                            }
                        }
                    }
                }
                report("Verifying update…", null)
                verifyApk(apk, release)
                report("Preparing Android installer…", null)
                prepareInstaller(apk)
            } finally {
                apk.delete()
            }
        }, discard = { id ->
            runCatching { activity.packageManager.packageInstaller.abandonSession(id) }
        }) { sessionId ->
            val installer = activity.packageManager.packageInstaller
            try {
                val callback = Intent(activity, CollieUpdateReceiver::class.java).setAction(CollieUpdateReceiver.ACTION)
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                    (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
                val status = PendingIntent.getBroadcast(activity, sessionId, callback, flags)
                installer.openSession(sessionId).use { it.commit(status.intentSender) }
            } catch (error: Exception) {
                runCatching { installer.abandonSession(sessionId) }
                dialog("Couldn’t open the installer", error.message ?: "Android couldn’t start the APK update.")
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun signingFlags() = PackageManager.GET_SIGNATURES or
        (if (Build.VERSION.SDK_INT >= 28) PackageManager.GET_SIGNING_CERTIFICATES else 0)

    @Suppress("DEPRECATION")
    private fun installed(): PackageInfo = activity.packageManager.getPackageInfo(activity.packageName, signingFlags())

    @Suppress("DEPRECATION")
    private fun version(info: PackageInfo) = if (Build.VERSION.SDK_INT >= 28) info.longVersionCode
        else info.versionCode.toLong()

    @Suppress("DEPRECATION")
    private fun signers(info: PackageInfo) = if (Build.VERSION.SDK_INT >= 28)
        info.signingInfo?.apkContentsSigners?.toSet() else info.signatures?.toSet()

    @Suppress("DEPRECATION")
    private fun verifyApk(apk: File, release: CollieRelease) {
        val current = installed()
        val candidate = activity.packageManager.getPackageArchiveInfo(apk.absolutePath, signingFlags())
            ?: error("Android couldn’t read the downloaded APK.")
        require(candidate.packageName == activity.packageName &&
            candidate.versionName == release.version && version(candidate) == release.code &&
            version(candidate) > version(current)) { "The APK is not a newer Collie release." }
        val installedSigners = signers(current)
        require(!installedSigners.isNullOrEmpty() && signers(candidate) == installedSigners) {
            "The APK is signed with a different certificate."
        }
    }

    private fun prepareInstaller(apk: File): Int {
        val installer = activity.packageManager.packageInstaller
        val parameters = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(activity.packageName)
            setSize(apk.length())
            if (Build.VERSION.SDK_INT >= 31) setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED)
        }
        val id = installer.createSession(parameters)
        try {
            installer.openSession(id).use { session ->
                session.openWrite("base.apk", 0, apk.length()).use { output ->
                    apk.inputStream().use { it.copyTo(output) }
                    session.fsync(output)
                }
            }
            return id
        } catch (error: Exception) {
            runCatching { installer.abandonSession(id) }
            throw error
        }
    }

    private fun <T> request(origin: URI, path: String, read: (HttpURLConnection) -> T): T {
        val connection = origin.resolve(path).toURL().openConnection(Proxy.NO_PROXY) as HttpURLConnection
        connection.instanceFollowRedirects = false
        connection.connectTimeout = 10_000
        connection.readTimeout = 20_000
        connection.useCaches = false
        try {
            require(connection.responseCode == 200) { "The server’s Collie release feed is unavailable." }
            return read(connection)
        } finally {
            connection.disconnect()
        }
    }

    private fun dialog(title: String, message: String) {
        AlertDialog.Builder(activity).setTitle(title).setMessage(message).setPositiveButton("OK", null).show()
    }

    private fun <T> run(
        message: String, work: ((String, Int?) -> Unit) -> T,
        discard: (T) -> Unit = {}, finish: (T) -> Unit,
    ) {
        if (working || activity.isDestroyed || activity.isFinishing) return
        working = true
        val progress = UpdateProgress(activity, message)
        Thread({
            val result = runCatching {
                work { stage, percent ->
                    activity.runOnUiThread {
                        if (!activity.isDestroyed && !activity.isFinishing) progress.show(stage, percent)
                    }
                }
            }
            activity.runOnUiThread {
                working = false
                if (activity.isDestroyed || activity.isFinishing) {
                    result.onSuccess(discard)
                    return@runOnUiThread
                }
                progress.dismiss()
                result.fold(finish) { dialog("Update unavailable", it.message ?: "Try checking for updates again.") }
            }
        }, "collie-update").start()
    }
}

private class UpdateProgress(activity: Activity, initialMessage: String) {
    private val text = TextView(activity).apply {
        gravity = Gravity.CENTER
        accessibilityLiveRegion = TextView.ACCESSIBILITY_LIVE_REGION_POLITE
    }
    private val bar = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
        max = 100
        isIndeterminate = true
    }
    private val dialog: AlertDialog

    init {
        val density = activity.resources.displayMetrics.density
        val padding = (24 * density).toInt()
        val panel = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            setPadding(padding, padding, padding, padding)
            addView(text, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
            addView(bar, LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = (12 * density).toInt() })
        }
        show(initialMessage, null)
        dialog = AlertDialog.Builder(activity)
            .setView(panel)
            .setCancelable(false)
            .create()
        dialog.show()
        dialog.window?.setGravity(Gravity.CENTER)
    }

    fun show(message: String, percent: Int?) {
        text.text = if (percent == null) message else "$message $percent%"
        bar.isIndeterminate = percent == null
        if (percent != null) bar.setProgress(percent, true)
    }

    fun dismiss() = dialog.dismiss()
}

class CollieUpdateReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != ACTION) return
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                @Suppress("DEPRECATION")
                val confirmation = if (Build.VERSION.SDK_INT >= 33)
                    intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                else intent.getParcelableExtra(Intent.EXTRA_INTENT) as? Intent
                pending = confirmation
                activity?.get()?.let(::resume)
            }
            PackageInstaller.STATUS_SUCCESS, PackageInstaller.STATUS_FAILURE_ABORTED -> Unit
            else -> Toast.makeText(context, "Android couldn’t install the Collie update.", Toast.LENGTH_LONG).show()
        }
    }

    companion object {
        internal const val ACTION = "dev.collie.prototype.UPDATE_STATUS"
        private var activity: WeakReference<Activity>? = null
        private var pending: Intent? = null

        internal fun resume(owner: Activity) {
            activity = WeakReference(owner)
            val confirmation = pending ?: return
            pending = null
            try {
                owner.startActivity(confirmation)
            } catch (_: Exception) {
                Toast.makeText(owner, "Couldn’t open the Android installer.", Toast.LENGTH_LONG).show()
            }
        }

        internal fun pause(owner: Activity) {
            if (activity?.get() === owner) activity = null
        }
    }
}
