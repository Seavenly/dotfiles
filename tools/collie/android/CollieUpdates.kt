package dev.collie.prototype

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.text.format.Formatter
import android.view.Gravity
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URI

internal class CollieUpdates(private val activity: Activity) {
    private var active: UpdateProgress? = null
    companion object {
        const val SAVE_APK = 34198
    }

    private var pendingSave: VerifiedUpdate? = null

    // Android can kill this process while the system picker is in front.
    // Only remove leftovers from earlier launches, never another active copy.
    private fun removeOldDownloads() {
        val cutoff = System.currentTimeMillis() - 24 * 60 * 60 * 1000L
        activity.cacheDir.listFiles()?.filter {
            it.name.startsWith("collie-update-") && it.name.endsWith(".apk") && it.lastModified() < cutoff
        }?.forEach { it.delete() }
    }

    fun destroy() {
        pendingSave?.discard()
        pendingSave = null
        active?.cancel()
        active = null
    }

    // Only the signed bridge may offer a side-by-side install. No server field
    // can choose the destination package or weaken checks for ordinary updates.
    private val migrating = activity.packageName == LEGACY

    fun check(origin: String) {
        if (pendingSave != null || active?.showing == true) return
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
            if (!release.eligible(current.packageName, version(current))) {
                dialog("Collie is up to date", "You’re running ${current.versionName}.")
            } else {
                val size = Formatter.formatFileSize(activity, release.downloadBytes)
                val hint = if (migrating) {
                    "Keep Classic until you’ve checked your connections in the new app."
                } else {
                    "You’re running ${current.versionName}."
                }
                AlertDialog.Builder(activity)
                    .setTitle(if (migrating) "Move to Collie" else "Collie ${release.version} is available")
                    .setMessage("$hint Download and verify the update ($size), then save it to Downloads and open it in Files.")
                    .setNegativeButton("Cancel", null)
                    .setPositiveButton("Download") { _, _ -> download(URI(origin), release) }
                    .show()
            }
        }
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
                VerifiedUpdate(apk, release)
            } catch (error: Throwable) {
                apk.delete()
                throw error
            }
        }, discard = VerifiedUpdate::discard, finish = ::chooseDestination)
    }

    // Android owns destination selection. Never request package installation
    // privileges or pass downloaded code to an installer from Collie.
    @Suppress("DEPRECATION")
    private fun chooseDestination(update: VerifiedUpdate) {
        pendingSave = update
        try {
            activity.startActivityForResult(Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = "application/vnd.android.package-archive"
                putExtra(Intent.EXTRA_TITLE, "Collie-${update.release.version}.apk")
            }, SAVE_APK)
        } catch (_: Exception) {
            pendingSave = null
            update.discard()
            dialog("Couldn’t save update", "Android couldn’t open the file picker.")
        }
    }

    fun saveResult(destination: Uri?) {
        val update = pendingSave ?: return
        pendingSave = null
        if (destination == null || destination.scheme != "content" ||
            activity.isDestroyed || activity.isFinishing) {
            update.discard()
            return
        }
        // Once the picker creates a document, finish writing it even if
        // the activity closes. A cancelled copy would leave a partial APK.
        run("Saving update…", {
            update.save { activity.contentResolver.openOutputStream(destination, "wt") }
        }, cancellable = false) {
            dialog("Update saved", "Open the saved APK in Files to install. If Play Protect blocks it, stop and keep your current version.")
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
        discard: (T) -> Unit = {}, cancellable: Boolean = true, finish: (T) -> Unit,
    ) {
        if (active?.showing == true || activity.isDestroyed || activity.isFinishing) return
        val progress = UpdateProgress(activity, message, cancellable)
        active = progress
        val attempt = progress.attempt
        Thread({
            val result = runCatching {
                if (cancellable) attempt.checkActive()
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

private class UpdateProgress(activity: Activity, initialMessage: String, cancellable: Boolean) {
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
            .setCancelable(cancellable)
            .apply { if (cancellable) setNegativeButton("Cancel") { _, _ -> attempt.cancel() } }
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
