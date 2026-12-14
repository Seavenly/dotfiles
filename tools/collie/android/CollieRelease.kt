package dev.collie.prototype

import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.security.MessageDigest
import java.util.zip.GZIPInputStream

internal const val LEGACY = "dev.collie.prototype"
internal const val CURRENT = "io.github.seavenly.collie"

internal data class CollieRelease(
    val version: String, val code: Long, val bytes: Long, val digest: String,
    val gzipBytes: Long? = null,
) {
    init {
        require(Regex("[0-9]{1,4}\\.[0-9]{1,4}\\.[0-9]{1,4}").matches(version) &&
            code in 1..Int.MAX_VALUE.toLong() && bytes in 1..MAX_BYTES &&
            (gzipBytes == null || gzipBytes in 1 until bytes) &&
            Regex("[0-9a-f]{64}").matches(digest)) { "The release feed returned invalid metadata." }
    }

    // Only the one-time bridge may install a matching build number alongside itself.
    fun eligible(installedPackage: String, installedCode: Long) = when (installedPackage) {
        LEGACY -> code >= installedCode
        CURRENT -> code > installedCode
        else -> false
    }

    val path get() = "/collie-android-$version-arm64-v8a.apk" + if (gzipBytes == null) "" else ".gz"
    val downloadBytes get() = gzipBytes ?: bytes

    fun verifyAndCopy(input: InputStream, output: OutputStream, onProgress: (Long) -> Unit = {}) {
        // Both transports verify exactly the same signed APK, including the
        // output bound. Never write decompressed bytes past the declared size.
        if (gzipBytes != null) {
            GZIPInputStream(input, 65536).use { verifyApkBytes(it, output, onProgress) }
        } else {
            verifyApkBytes(input, output, onProgress)
        }
    }

    private fun verifyApkBytes(input: InputStream, output: OutputStream, onProgress: (Long) -> Unit) {
        val sha256 = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(64 * 1024)
        var remaining = bytes
        while (true) {
            val read = input.read(buffer)
            if (read < 0) break
            remaining -= read
            require(remaining >= 0) { "The download exceeds the release size." }
            sha256.update(buffer, 0, read)
            output.write(buffer, 0, read)
            onProgress(bytes - remaining)
        }
        require(remaining == 0L) { "The download ended before the APK was complete." }
        require(sha256.digest().joinToString("") { "%02x".format(it) } == digest) {
            "The download failed the SHA-256 check."
        }
    }

    companion object {
        const val MAX_BYTES = 128L * 1024 * 1024
    }
}

// A download reaches the picker only after package and certificate checks.
// The cache contains the uncompressed APK even for a compressed transfer.
internal class VerifiedUpdate(private val apk: File, val release: CollieRelease) {
    fun discard() { apk.delete() }

    fun save(open: () -> OutputStream?) {
        try {
            check(apk.length() == release.bytes) { "The cached update is incomplete." }
            apk.inputStream().use { input ->
                val output = open() ?: error("Couldn’t write to the selected location.")
                output.use { release.copy(gzipBytes = null).verifyAndCopy(input, it) {} }
            }
        } finally {
            discard()
        }
    }
}
