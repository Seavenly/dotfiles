package dev.collie.prototype

import android.app.Activity
import android.app.AlertDialog
import android.app.DownloadManager
import android.content.Context
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.text.format.Formatter
import android.view.Gravity
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.TextView
import org.json.JSONObject
import java.io.File
import java.net.URI

internal class CollieUpdates(private val activity: Activity) {
    private var active: UpdateProgress? = null
    companion object {
        const val SAVE_APK = 34198
    }

    private var pendingSave: VerifiedUpdate? = null
    private val saved by lazy { activity.getSharedPreferences("collie-download", Context.MODE_PRIVATE) }

    // Only inspect the row we created, never enumerate the user's downloads.
    // A deleted, moved, edited or inaccessible APK is a normal cache miss.
    private fun savedName(release: CollieRelease): String? {
        if (Build.VERSION.SDK_INT < 29) return null
        val key = saved.getString("release", null)
        if (key != release.savedKey) return null
        val uri = Uri.parse(saved.getString("uri", null) ?: return null)
        return try {
            val name = downloadName(uri) ?: return null
            activity.contentResolver.openInputStream(uri)?.use { input ->
                name.takeIf { release.matchesSaved(key, input) }
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun downloadName(uri: Uri): String? {
        val columns = arrayOf(MediaStore.MediaColumns.DISPLAY_NAME, MediaStore.MediaColumns.RELATIVE_PATH)
        return activity.contentResolver.query(uri, columns, null, null, null)?.use { cursor ->
            if (cursor.moveToFirst() && cursor.getString(1)?.trimEnd('/') == Environment.DIRECTORY_DOWNLOADS) {
                cursor.getString(0)?.takeIf { it.endsWith(".apk") && it.none(Char::isISOControl) }
            } else null
        }
    }

    private fun openDownloads(filename: String) {
        try {
            activity.startActivity(Intent(DownloadManager.ACTION_VIEW_DOWNLOADS))
        } catch (_: Exception) {
            dialog("Update saved", "Open $filename in Files → Downloads to install.")
        }
    }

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
            val release = request(parsed, "/collie-android-latest.json") { connection ->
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
            val current = installed()
            val eligible = release.eligible(current.packageName, version(current))
            release to if (eligible) savedName(release) else null
        }, retryOrigin = origin) { (release, filename) ->
            val current = installed()
            if (!release.eligible(current.packageName, version(current))) {
                dialog("Collie is up to date", "You’re running ${current.versionName}.")
            } else if (filename != null) {
                AlertDialog.Builder(activity)
                    .setTitle("Collie ${release.version} is downloaded")
                    .setMessage("Verified $filename in Downloads. Tap the file to install.")
                    .setNegativeButton("Later", null)
                    .setPositiveButton("Open Downloads") { _, _ -> openDownloads(filename) }
                    .show()
            } else {
                val size = Formatter.formatFileSize(activity, release.downloadBytes)
                val hint = if (migrating) {
                    "Keep Classic until you’ve checked your connections in the new app."
                } else {
                    "You’re running ${current.versionName}."
                }
                val next = if (Build.VERSION.SDK_INT >= 29) {
                    "Downloads will open. Tap Collie-${release.version}.apk to install."
                } else {
                    "Choose where to save the APK, then open it in Files."
                }
                AlertDialog.Builder(activity)
                    .setTitle(if (migrating) "Move to Collie" else "Collie ${release.version} is available")
                    .setMessage("$hint Download and verify $size? $next")
                    .setNegativeButton("Cancel", null)
                    .setPositiveButton("Download") { _, _ -> download(URI(origin), release) }
                    .show()
            }
        }
    }

    private fun download(origin: URI, release: CollieRelease) {
        val size = Formatter.formatFileSize(activity, release.downloadBytes)
        val message = "Downloading Collie ${release.version} · $size"
        run(message, { report ->
            val apk = File.createTempFile("collie-update-", ".apk", activity.cacheDir)
            try {
                apk.outputStream().buffered().use { output ->
                    fun percent(bytes: Long) = (100 * bytes / release.downloadBytes).toInt()
                    download(origin, release, output,
                        progress = { report(message, percent(it)) },
                        resuming = { report("Resuming Collie ${release.version} download…", percent(it)) },
                    )
                }
                report("Verifying update…", null)
                verifyApk(apk, release)
                VerifiedUpdate(apk, release)
            } catch (error: Throwable) {
                apk.delete()
                throw error
            }
        }, discard = VerifiedUpdate::discard, retryOrigin = origin.toString(), finish = ::saveDownload)
    }

    private fun saveDownload(update: VerifiedUpdate) {
        if (Build.VERSION.SDK_INT < 29) {
            chooseDestination(update)
            return
        }
        // MediaStore gives us a new file without broad storage access. Only
        // reveal it after the second digest check and stream close succeed.
        run("Saving to Downloads…", {
            val resolver = activity.contentResolver
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, update.filename)
                put(MediaStore.MediaColumns.MIME_TYPE, "application/vnd.android.package-archive")
                put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
            val uri = runCatching {
                resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
            }.getOrNull() ?: return@run null
            update.save(
                open = { resolver.openOutputStream(uri, "w") },
                publish = {
                    val ready = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
                    check(resolver.update(uri, ready, null, null) == 1) {
                        "Couldn’t finish saving the update."
                    }
                },
                rollback = { resolver.delete(uri, null, null) },
            )
            saved.edit().putString("release", update.release.savedKey)
                .putString("uri", uri.toString()).apply()
            runCatching { downloadName(uri) }.getOrNull() ?: update.filename
        }, discard = { update.discard() }, cancellable = false) { filename ->
            if (filename == null) chooseDestination(update) else openDownloads(filename)
        }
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
                putExtra(Intent.EXTRA_TITLE, update.filename)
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
            update.save(open = { activity.contentResolver.openOutputStream(destination, "wt") })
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

    private fun dialog(title: String, message: String) {
        AlertDialog.Builder(activity).setTitle(title).setMessage(message).setPositiveButton("OK", null).show()
    }

    private fun <T> run(
        message: String, work: UpdateAttempt.((String, Int?) -> Unit) -> T,
        discard: (T) -> Unit = {}, cancellable: Boolean = true, retryOrigin: String? = null, finish: (T) -> Unit,
    ) {
        if (active?.showing == true || activity.isDestroyed || activity.isFinishing) return
        val progress = UpdateProgress(activity, message, cancellable)
        active = progress
        val attempt = progress.attempt
        Thread({
            val result = runCatching {
                if (cancellable) attempt.checkActive()
                var lastPercent: Int? = null
                var lastStage = message
                attempt.work { stage, percent ->
                    attempt.checkActive()
                    if (stage != lastStage || percent != lastPercent) {
                        lastStage = stage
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
                    completed.fold(finish) { error ->
                        if (error is UpdateUnavailable && retryOrigin != null) {
                            AlertDialog.Builder(activity)
                                .setTitle("Update unavailable")
                                .setMessage(error.message)
                                .setNegativeButton("Close", null)
                                .setPositiveButton("Check again") { _, _ -> check(retryOrigin) }
                                .show()
                        } else {
                            dialog("Update unavailable", error.message ?: "Try checking for updates again.")
                        }
                    }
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
