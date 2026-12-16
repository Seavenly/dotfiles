package dev.collie.prototype

import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URI
import java.util.concurrent.CancellationException
import java.util.concurrent.atomic.AtomicReference

internal class UpdateUnavailable(message: String, cause: IOException? = null) : IOException(message, cause)

// Each check or download owns its own cancellation flag. A later retry
// cannot revive an earlier transfer or save its temporary file.
internal class UpdateAttempt {
    @Volatile var cancelled = false
        private set

    private val connection = AtomicReference<HttpURLConnection?>()

    fun cancel() {
        cancelled = true
        // The worker may be blocked before the first byte. Disconnect off
        // the UI thread and never close a subsequent attempt's connection.
        val active = connection.getAndSet(null) ?: return
        Thread({ runCatching { active.disconnect() } }, "collie-update-cancel").start()
    }

    private fun prepare(origin: URI, path: String): HttpURLConnection {
        require(origin.scheme == "http" && origin.host == "127.0.0.1" &&
            origin.port in 1..65535 && origin.rawUserInfo == null && origin.rawPath.isEmpty() &&
            origin.rawQuery == null && origin.rawFragment == null) { "Invalid Collie update connection." }
        val connection = origin.resolve("/app" + path).toURL().openConnection(Proxy.NO_PROXY) as HttpURLConnection
        // A .gz file is the payload. Avoid a second layer of HTTP compression.
        connection.setRequestProperty("Accept-Encoding", "identity")
        connection.instanceFollowRedirects = false
        connection.connectTimeout = 10_000
        connection.readTimeout = 20_000
        connection.useCaches = false
        return connection
    }

    fun <T> request(origin: URI, path: String, read: (HttpURLConnection) -> T): T {
        val initial = prepare(origin, path)
        check(connection.compareAndSet(null, initial))
        try {
            checkActive()
            val status = try {
                initial.responseCode
            } catch (error: IOException) {
                throw UpdateUnavailable("Couldn’t reach the Collie update server. Check your connection and try again.", error)
            }
            checkActive()
            if (status != 200) {
                throw UpdateUnavailable("The Collie update server is unavailable (HTTP $status). Try again later.")
            }
            try {
                return read(initial)
            } catch (error: java.net.SocketException) {
                throw UpdateUnavailable("The update connection was interrupted.", error)
            } catch (error: java.net.SocketTimeoutException) {
                throw UpdateUnavailable("The update server took too long to respond.", error)
            }
        } finally {
            connection.getAndSet(null)?.disconnect()
        }
    }

    fun download(
        origin: URI, release: CollieRelease, output: OutputStream,
        progress: (Long) -> Unit, resuming: (Long) -> Unit,
    ) {
        request(origin, release.path) { initial ->
            val total = release.downloadBytes
            if (release.gzipBytes != null || initial.contentLengthLong >= 0) {
                require(initial.contentLengthLong == total) { "The download size does not match the release." }
            }
            // Resume below the gzip decoder, keeping its dictionary and the
            // APK hash intact. Never spool a second copy to shared storage.
            val etag = initial.getHeaderField("ETag")?.takeIf {
                it.startsWith('"') && it.endsWith('"') && it.length in 3..128 &&
                    initial.getHeaderField("Accept-Ranges").equals("bytes", ignoreCase = true)
            }
            val input = UpdateStream(initial.inputStream, total, progress) { offset ->
                checkActive()
                if (etag == null) throw UpdateUnavailable("The update connection was interrupted.")
                resuming(offset)
                // Detach whichever socket failed. A second continuation
                // replaces the first one while preserving the same validator.
                connection.getAndSet(null)?.disconnect()
                checkActive()
                val next = prepare(origin, release.path)
                next.setRequestProperty("Range", "bytes=$offset-")
                next.setRequestProperty("If-Range", etag)
                check(connection.compareAndSet(null, next))
                checkActive()
                if (next.responseCode != 206 || next.getHeaderField("ETag") != etag ||
                    next.getHeaderField("Content-Range") != "bytes $offset-${total - 1}/$total" ||
                    next.contentLengthLong != total - offset) {
                    throw UpdateUnavailable("The download changed or could not resume. Check for updates again.")
                }
                next.inputStream
            }
            input.use { stream ->
                // Cancellation also applies while expanding already-received data.
                release.verifyAndCopy(stream, output) { checkActive() }
                require(stream.received == total) { "The download ended before the release was complete." }
            }
        }
    }

    fun checkActive() {
        if (cancelled) throw CancellationException()
    }

    // Run on the UI thread, serialized with cancellation and Activity teardown.
    fun <T> complete(result: Result<T>, discard: (T) -> Unit, deliver: (Result<T>) -> Unit) {
        if (cancelled) result.onSuccess(discard) else deliver(result)
    }
}

// Only failures reading the wire can trigger a continuation. Disk errors,
// cancellation, invalid gzip and failed verification never trigger a retry.
private class UpdateStream(
    private var wire: InputStream,
    private val total: Long,
    private val progress: (Long) -> Unit,
    private val resume: (Long) -> InputStream,
) : InputStream() {
    var received = 0L
        private set
    private var continuations = 0
    private var resumedAt = 0L
    private val one = ByteArray(1)

    override fun read(): Int = if (read(one, 0, 1) < 0) -1 else one[0].toInt() and 255

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        if (length == 0) return 0
        while (true) {
            val count = try {
                wire.read(buffer, offset, length)
            } catch (error: IOException) {
                if (received == total) throw error
                -1
            }
            if (count >= 0) {
                received += count
                require(received <= total) { "The download exceeds the release size." }
                if (count > 0) progress(received)
                return count
            }
            if (received == total) return -1
            // A second retry is worthwhile only if the first one made
            // progress. Cap the extra requests even on a flapping connection.
            if (received == 0L || continuations >= 2 ||
                (continuations > 0 && received - resumedAt < minOf(total / 8, 64 * 1024L).coerceAtLeast(1))) {
                throw UpdateUnavailable("The update connection was interrupted.")
            }
            continuations++
            resumedAt = received
            wire = try {
                resume(received)
            } catch (error: IOException) {
                throw UpdateUnavailable("The download could not resume. Check for updates again.", error)
            }
        }
    }

    override fun close() = wire.close()
}
