package dev.collie.prototype

import java.io.InputStream
import java.io.OutputStream
import java.security.MessageDigest

internal data class CollieRelease(val version: String, val code: Long, val bytes: Long, val digest: String) {
    init {
        require(Regex("[0-9]{1,4}\\.[0-9]{1,4}\\.[0-9]{1,4}").matches(version) &&
            code in 1..Int.MAX_VALUE.toLong() && bytes in 1..MAX_BYTES &&
            Regex("[0-9a-f]{64}").matches(digest)) { "The release feed returned invalid metadata." }
    }

    val path get() = "/collie-android-$version-arm64-v8a.apk"

    fun verifyAndCopy(input: InputStream, output: OutputStream, onProgress: (Long) -> Unit = {}) {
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
