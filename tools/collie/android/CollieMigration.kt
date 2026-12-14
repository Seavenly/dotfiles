package dev.collie.prototype

import android.content.Intent
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Binder
import android.os.Build
import android.os.Bundle
import java.io.File

private const val AUTHORITY = "$LEGACY.migration"
private const val METHOD = "import-v1"
private const val COMMAND = "config/command.json"
private val header = "collie-credential-v1\u0000".toByteArray()
private val files = listOf("rex-ssh-key", "rex-server.json", "rex-servers.json", COMMAND)

// Only the legacy manifest advertises this provider. Binder authenticates both apps.
// Do not accept paths, URIs or a requested package name from the caller.
class CollieMigration : ContentProvider() {
    override fun onCreate() = true

    override fun call(method: String, arg: String?, extras: Bundle?): Bundle {
        val app = requireNotNull(context)
        val pm = app.packageManager
        val uid = Binder.getCallingUid()
        if (app.packageName != LEGACY || method != METHOD ||
            pm.getPackagesForUid(uid)?.singleOrNull() != CURRENT ||
            pm.checkSignatures(app.applicationInfo.uid, uid) != PackageManager.SIGNATURE_MATCH
        ) throw SecurityException()
        val result = Bundle()
        var remaining = 384 * 1024L
        for (name in files) {
            val file = File(app.noBackupFilesDir, name)
            if (!file.isFile) continue
            check(file.length() <= remaining)
            val data = file.readBytes()
            remaining -= data.size
            check(remaining >= 0)
            if (name == COMMAND) result.putByteArray(name, data)
            else {
                check(data.take(header.size) == header.toList())
                result.putByteArray(name, CollieCredentialCrypto.crypt(name, false, data.copyOfRange(header.size, data.size)))
            }
        }
        return result
    }

    override fun query(uri: Uri, projection: Array<out String>?, selection: String?,
                       selectionArgs: Array<out String>?, sortOrder: String?) = null
    override fun insert(uri: Uri, values: ContentValues?) = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) = 0
    override fun getType(uri: Uri) = null
}

// Commit by renaming the entire directory. Never merge identities or replace existing settings.
internal fun collieDirectory(app: Context): File =
    if (app.packageName == CURRENT) File(app.noBackupFilesDir, "collie") else app.noBackupFilesDir

// Run before Rune initializes its process-wide private directory or generates an SSH key.
class CollieStart : android.app.Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        if (collieDirectory(this).isDirectory) {
            launch()
            return
        }
        Thread {
            val imported = runCatching { collieStorage(applicationContext) }.isSuccess
            runOnUiThread {
                if (isFinishing || isDestroyed) return@runOnUiThread
                if (imported) launch()
                else android.app.AlertDialog.Builder(this)
                    .setTitle("Couldn’t copy Collie settings")
                    .setMessage("Your original app is unchanged. Unlock your device and reopen Collie to try again.")
                    .setCancelable(false).setPositiveButton("Close") { _, _ -> finish() }.show()
            }
        }.start()
    }

    private fun launch() {
        val next = Intent(this, CollieActivity::class.java)
        // Transfer temporary read access for shared reports before this launcher finishes.
        next.addFlags(intent.flags and (Intent.FLAG_GRANT_READ_URI_PERMISSION or
            Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY))
        when (intent.action) {
            Intent.ACTION_VIEW -> {
                next.action = Intent.ACTION_VIEW
                next.setDataAndType(intent.data, intent.type)
            }
            Intent.ACTION_SEND -> if (intent.type == "text/html") {
                val stream = runCatching {
                    if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                    else {
                        @Suppress("DEPRECATION")
                        intent.getParcelableExtra<android.os.Parcelable>(Intent.EXTRA_STREAM) as? Uri
                    }
                }.getOrNull()
                if (stream?.scheme == "content") {
                    next.action = Intent.ACTION_SEND
                    next.type = "text/html"
                    next.putExtra(Intent.EXTRA_STREAM, stream)
                    next.clipData = android.content.ClipData.newRawUri("Report", stream)
                }
            }
        }
        startActivity(next)
        finish()
    }
}

@Synchronized
private fun collieStorage(app: Context): File {
    val root = app.noBackupFilesDir
    if (app.packageName != CURRENT) return root
    val target = collieDirectory(app)
    if (target.isDirectory) return target
    val stage = File(root, "migration.tmp")
    stage.deleteRecursively()
    check(stage.mkdir())
    try {
        val pm = app.packageManager
        if (pm.resolveContentProvider(AUTHORITY, 0)?.packageName == LEGACY &&
            pm.checkSignatures(LEGACY, CURRENT) == PackageManager.SIGNATURE_MATCH) {
            val data = checkNotNull(app.contentResolver.call(Uri.parse("content://$AUTHORITY"), METHOD, null, null))
            for (name in files) {
                val bytes = data.getByteArray(name) ?: continue
                val file = File(stage, name)
                file.parentFile?.mkdirs()
                try {
                    if (name == COMMAND) file.writeBytes(bytes)
                    else {
                        val sealed = CollieCredentialCrypto.crypt(name, true, bytes.copyOf())
                        val verify = CollieCredentialCrypto.crypt(name, false, sealed.copyOf())
                        try { check(bytes.contentEquals(verify)) } finally { verify.fill(0) }
                        file.writeBytes(header + sealed)
                    }
                } finally { bytes.fill(0) }
            }
        }
        check(stage.renameTo(target))
    } finally {
        stage.deleteRecursively()
    }
    return target
}
