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
import android.text.format.Formatter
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
    private var active: UpdateProgress? = null
    private var afterPermission: (() -> Unit)? = null

    fun resume() {
        CollieUpdateReceiver.resume(activity)
        val install = afterPermission
        afterPermission = null
        if (install != null && activity.packageManager.canRequestPackageInstalls()) install()
    }

    fun pause() = CollieUpdateReceiver.pause(activity)

    private fun removeOldDownloads() {
        val cutoff = System.currentTimeMillis() - 24 * 60 * 60 * 1000L
        activity.cacheDir.listFiles()?.filter {
            it.name.startsWith("collie-update-") && it.name.endsWith(".apk") && it.lastModified() < cutoff
        }?.forEach { it.delete() }
    }

    fun destroy() {
        afterPermission = null
        active?.cancel()
        active = null
    }

    // Only the signed bridge may offer a side-by-side install. No server field
    // can choose the destination package or weaken checks for ordinary updates.
    private val migrating = activity.packageName == LEGACY

    fun check(origin: String) {
        if (afterPermission != null || active?.showing == true) return
        if (migrating) {
            val pm = activity.packageManager
            val launch = pm.getLaunchIntentForPackage(CURRENT)
            if (launch != null) {
                if (pm.checkSignatures(LEGACY, CURRENT) != PackageManager.SIGNATURE_MATCH) {
                    dialog("Can’t move settings", "The other app has a different signing certificate.")
                    return
                }
                AlertDialog.Builder(activity)
                    .setTitle("Collie is installed")
                    .setMessage("Open Collie to check your servers and get future updates.")
                    .setNegativeButton("Cancel", null)
                    .setPositiveButton("Open Collie") { _, _ -> activity.startActivity(launch) }.show()
                return
            }
        }
        run("Checking for updates…", {
            removeOldDownloads()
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
                    json.getLong("bytes"), json.getString("sha256"),
                    if (json.has("gzipBytes")) json.getLong("gzipBytes") else null)
            }
        }) { release ->
            val current = installed()
            if (migrating && release.eligible(current.packageName, version(current))) {
                val size = Formatter.formatFileSize(activity, release.downloadBytes)
                AlertDialog.Builder(activity)
                    .setTitle("Move to Collie")
                    .setMessage("Install Collie ($size) alongside Collie Classic. Open Collie to copy your servers, SSH key and preferences. Keep Classic until you’ve checked your connections.")
                    .setNegativeButton("Cancel", null)
                    .setPositiveButton("Download and install") { _, _ ->
                        requestInstall { download(URI(origin), release) }
                    }.show()
            } else if (!release.eligible(current.packageName, version(current))) {
                dialog("Collie is up to date", "You’re running ${current.versionName}.")
            } else {
                val size = Formatter.formatFileSize(activity, release.downloadBytes)
                AlertDialog.Builder(activity)
                    .setTitle("Collie ${release.version} is available")
                    .setMessage("You’re running ${current.versionName}. Download $size and open the Android installer for approval?")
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
        val message = "Downloading Collie ${release.version}…"
        run(message, { report ->
            val apk = File.createTempFile("collie-update-", ".apk", activity.cacheDir)
            try {
                request(origin, release.path) { connection ->
                    if (release.gzipBytes != null) {
                        require(connection.contentLengthLong == release.downloadBytes) {
                            "The compressed download size does not match the release."
                        }
                    }
                    connection.inputStream.use { input ->
                        apk.outputStream().buffered().use { output ->
                            release.verifyAndCopy(input, output) { copied ->
                                report(message, (100 * copied / release.bytes).toInt())
                            }
                        }
                    }
                }
                report("Verifying update…", null)
                verifyApk(apk, release)
                report("Preparing Android installer…", null)
                prepareInstaller(apk, release)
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
        require(candidate.packageName == CURRENT &&
            candidate.versionName == release.version && version(candidate) == release.code &&
            release.eligible(current.packageName, version(current))) { "The APK does not match this Collie release." }
        val installedSigners = signers(current)
        require(!installedSigners.isNullOrEmpty() && signers(candidate) == installedSigners) {
            "The APK is signed with a different certificate."
        }
    }

    private fun prepareInstaller(apk: File, release: CollieRelease): Int {
        val installer = activity.packageManager.packageInstaller
        val parameters = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(CURRENT)
            setSize(apk.length())
            if (Build.VERSION.SDK_INT >= 31) setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED)
        }
        val id = installer.createSession(parameters)
        try {
            installer.openSession(id).use { session ->
                session.openWrite("base.apk", 0, apk.length()).use { output ->
                    release.stageApk(apk, output)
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
        val connection = origin.resolve("/app" + path).toURL().openConnection(Proxy.NO_PROXY) as HttpURLConnection
        // A .gz file is the payload. Avoid a second layer of HTTP compression.
        connection.setRequestProperty("Accept-Encoding", "identity")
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
        if (active?.showing == true || activity.isDestroyed || activity.isFinishing) return
        val progress = UpdateProgress(activity, message)
        active = progress
        val attempt = progress.attempt
        Thread({
            val result = runCatching {
                attempt.checkActive()
                var lastPercent: Int? = null
                work { stage, percent ->
                    attempt.checkActive()
                    if (percent == null || percent != lastPercent) {
                        lastPercent = percent
                        activity.runOnUiThread {
                            if (progress.showing && !activity.isDestroyed && !activity.isFinishing) {
                                progress.show(stage, percent)
                            }
                        }
                    }
                }
            }
            activity.runOnUiThread {
                if (active === progress) active = null
                if (!progress.showing || activity.isDestroyed || activity.isFinishing) attempt.cancel()
                progress.dismiss()
                attempt.complete(result, discard) { completed ->
                    completed.fold(finish) { dialog("Update unavailable", it.message ?: "Try checking for updates again.") }
                }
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
    val attempt = UpdateAttempt()
    val showing get() = !attempt.cancelled && dialog.isShowing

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
            .setNegativeButton("Cancel") { _, _ -> attempt.cancel() }
            .setOnCancelListener { attempt.cancel() }
            .create()
        dialog.setCanceledOnTouchOutside(false)
        dialog.show()
        dialog.window?.setGravity(Gravity.CENTER)
    }

    fun show(message: String, percent: Int?) {
        text.text = if (percent == null) message else "$message $percent%"
        bar.isIndeterminate = percent == null
        if (percent != null) bar.setProgress(percent, true)
    }

    fun cancel() {
        attempt.cancel()
        dismiss()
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
