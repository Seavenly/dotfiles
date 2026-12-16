#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cat > "$stage/UpdateTest.kt" <<'KOTLIN'
package dev.collie.prototype

import java.io.ByteArrayOutputStream
import java.net.ServerSocket
import java.security.MessageDigest
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import java.util.zip.GZIPOutputStream

fun main() {
    val apk = ByteArray(128 * 1024 + 5) { it.toByte() }
    val hash = MessageDigest.getInstance("SHA-256").digest(apk).joinToString("") { "%02x".format(it) }
    val release = CollieRelease("0.2.172", 174, apk.size.toLong(), hash)
    check(release.eligible(LEGACY, 174))
    check(!release.eligible(LEGACY, 175))
    check(!release.eligible(CURRENT, 174))
    check(!release.eligible(CURRENT, 175))
    check(release.eligible(CURRENT, 173))
    check(!release.eligible("unrelated", 173))
    check(release.path == "/collie-android-0.2.172-arm64-v8a.apk")
    val copied = ByteArrayOutputStream()
    val progress = mutableListOf<Long>()
    release.verifyAndCopy(apk.inputStream(), copied, progress::add)
    check(progress.zipWithNext().all { (prior, next) -> next > prior })
    check(progress.last() == release.bytes)
    check(copied.toByteArray().contentEquals(apk))

    val zipped = ByteArrayOutputStream().also { buffer ->
        GZIPOutputStream(buffer).use { it.write(apk) }
    }.toByteArray()
    val compact = release.copy(gzipBytes = zipped.size.toLong())
    check(compact.path == release.path + ".gz")
    check(compact.downloadBytes == zipped.size.toLong() && release.downloadBytes == release.bytes)
    // The saved APK is always uncompressed, even if the feed changes transport.
    check(compact.matchesSaved(release.savedKey, apk.inputStream()))
    check(!compact.matchesSaved(release.savedKey, zipped.inputStream()))
    check(!compact.matchesSaved(release.savedKey, apk.copyOf(apk.size - 1).inputStream()))
    check(!compact.matchesSaved(release.savedKey, apk.copyOf().apply { this[1] = 2 }.inputStream()))
    check(!compact.copy(code = 175).matchesSaved(release.savedKey, apk.inputStream()))
    check(!compact.copy(version = "0.2.173").matchesSaved(release.savedKey, apk.inputStream()))
    check(!compact.copy(digest = "0".repeat(64)).matchesSaved(release.savedKey, apk.inputStream()))
    println("PASS only exact saved APKs can be reused across download formats")

    val cached = java.io.File.createTempFile("collie-saved-", ".apk")
    try {
        val staged = ByteArrayOutputStream()
        cached.writeBytes(apk)
        compact.stageApk(cached, staged)
        check(staged.toByteArray().contentEquals(apk))
        for (invalid in listOf(apk.copyOf().apply { this[0] = 1 }, apk.copyOf(apk.size - 1))) {
            cached.writeBytes(invalid)
            check(runCatching { compact.stageApk(cached, ByteArrayOutputStream()) }.isFailure)
        }
    } finally {
        cached.delete()
    }
    println("PASS export staging verifies decompressed APK bytes and rejects cache corruption")

    for (fault in listOf("none", "open", "hash", "close", "publish")) {
        cached.writeBytes(if (fault == "hash") apk.copyOf().apply { this[0] = 1 } else apk)
        val events = mutableListOf<String>()
        val destination = object : ByteArrayOutputStream() {
            override fun close() {
                if (fault == "close") error("close failed")
                events.add("closed")
            }
        }
        val result = runCatching {
            VerifiedUpdate(cached, compact).save(
                open = { if (fault == "open") null else destination },
                publish = {
                    events.add("publish")
                    if (fault == "publish") error("publish failed")
                },
                rollback = { events.add("rollback") },
            )
        }
        check(!cached.exists() && result.isSuccess == (fault == "none"))
        check(events == when (fault) {
            "none" -> listOf("closed", "publish")
            "publish" -> listOf("closed", "publish", "rollback")
            "hash" -> listOf("closed", "rollback")
            else -> listOf("rollback")
        })
    }
    println("PASS only verified, closed downloads are published and failed exports are cleaned up")

    val expanded = ByteArrayOutputStream()
    progress.clear()
    compact.verifyAndCopy(zipped.inputStream(), expanded, progress::add)
    check(expanded.toByteArray().contentEquals(apk) && progress.last() == release.bytes)
    for (invalid in listOf(zipped.copyOf(zipped.size - 2), zipped.copyOf().apply { this[9] = 0; this[15] = 99 }, apk)) {
        check(runCatching { compact.verifyAndCopy(invalid.inputStream(), ByteArrayOutputStream()) }.isFailure)
    }
    for (bad in listOf(compact.copy(bytes = compact.bytes - 1), compact.copy(digest = "0".repeat(64)))) {
        check(runCatching { bad.verifyAndCopy(zipped.inputStream(), ByteArrayOutputStream()) }.isFailure)
    }
    check(runCatching { release.copy(gzipBytes = 0) }.isFailure)
    check(runCatching { release.copy(gzipBytes = release.bytes) }.isFailure)
    println("PASS compact updates restore the same APK and enforce the signed size and hash")

    // Start with an unavailable update endpoint, then recover through the same
    // request path. A failed check must not fetch an APK or follow a redirect.
    ServerSocket(0, 1, java.net.InetAddress.getByName("127.0.0.1")).use { listener ->
        listener.soTimeout = 4000
        val origin = java.net.URI("http://127.0.0.1:${listener.localPort}")
        fun checkFeed() = UpdateAttempt().request(origin, "/collie-android-latest.json") {
            it.inputStream.bufferedReader().use { stream -> stream.readText() }
        }
        fun respond(status: Int) = thread(isDaemon = true) {
            listener.accept().use { peer ->
                peer.soTimeout = 4000
                val reader = peer.getInputStream().bufferedReader()
                check(reader.readLine() == "GET /app/collie-android-latest.json HTTP/1.1")
                while (!reader.readLine().isNullOrEmpty()) {}
                peer.getOutputStream().write(("HTTP/1.1 $status Reply\r\nLocation: /elsewhere\r\n" +
                    "Content-Length: 2\r\nConnection: close\r\n\r\nok").toByteArray())
            }
        }
        for (status in listOf(503, 404, 302)) {
            val job = respond(status)
            val failure = runCatching { checkFeed() }.exceptionOrNull()
            job.join(4000)
            check(failure is UpdateUnavailable && failure.message!!.contains(status.toString()))
        }
        val ok = respond(200)
        check(checkFeed() == "ok")
        ok.join(4000)
        listener.close()
        val failure = runCatching { checkFeed() }.exceptionOrNull()
        check(failure is UpdateUnavailable && !failure.message!!.contains("127.0.0.1"))
        check(runCatching { release.copy(digest = "bad") }.exceptionOrNull() !is UpdateUnavailable)
    }
    println("PASS interrupted checks can recheck the feed while redirects remain blocked")

    // Close the socket mid-body, including inside a gzip member. Only a
    // matching continuation may feed the original verifier and decoder.
    fun interrupted(release: CollieRelease, payload: ByteArray, fault: String = "") {
        val cut = payload.size / 2
        val twice = fault in listOf("twice", "exhausted", "lastChanged")
        val secondCut = cut + (payload.size - cut) / 2
        val output = ByteArrayOutputStream()
        val tag = "\"signed-release\""
        val server = ServerSocket(0, 2, java.net.InetAddress.getByName("127.0.0.1"))
        server.use { listener ->
            listener.soTimeout = 3000
            val origin = java.net.URI("http://127.0.0.1:${listener.localPort}")
            val attempt = UpdateAttempt()
            val job = java.util.concurrent.FutureTask {
                repeat(if (fault == "legacy") 1 else if (twice) 3 else 2) { part ->
                    listener.accept().use { peer ->
                        peer.soTimeout = 3000
                        val reader = peer.getInputStream().bufferedReader()
                        check(reader.readLine() == "GET /app${release.path} HTTP/1.1")
                        val headers = generateSequence { reader.readLine() }.takeWhile { it.isNotEmpty() }
                            .associate { it.substringBefore(":").lowercase() to it.substringAfter(":").trim() }
                        val resume = part > 0
                        val start = listOf(0, cut, secondCut)[part]
                        val first = if (resume && fault == "offset") start + 1 else start
                        val etag = if ((resume && fault == "changed") || (part == 2 && fault == "lastChanged")) "\"different\"" else tag
                        check(headers["range"] == if (resume) "bytes=$start-" else null)
                        check(headers["if-range"] == if (resume) tag else null)
                        if (resume && fault == "cancel") {
                            attempt.cancel()
                            return@use
                        }
                        val status = if (resume && fault != "ignored") 206 else 200
                        val head = "HTTP/1.1 $status Reply\r\nConnection: close\r\n" +
                            "Content-Length: ${payload.size - start}\r\n" +
                            (if (fault != "legacy") "Accept-Ranges: bytes\r\nETag: $etag\r\n" else "") +
                            (if (resume) "Content-Range: bytes $first-${payload.lastIndex}/${payload.size}\r\n" else "") +
                            "\r\n"
                        peer.getOutputStream().apply {
                            write(head.toByteArray())
                            val count = when {
                                !resume -> cut
                                fault == "dropped" -> 1
                                fault == "stalled" -> 0
                                twice && part == 1 -> secondCut - cut
                                fault == "exhausted" -> 1
                                else -> payload.size - start
                            }
                            write(payload, start, count)
                        }
                    }
                }
            }
            thread(isDaemon = true) { job.run() }
            val received = mutableListOf<Long>()
            val resuming = mutableListOf<Long>()
            val result = runCatching {
                attempt.download(origin, release, output, progress = received::add, resuming = { offset ->
                    check(offset == received.last())
                    resuming.add(offset)
                })
            }
            if (fault.isEmpty() || fault == "twice") {
                result.getOrThrow()
                check(output.toByteArray().contentEquals(apk))
                check(received.last() == release.downloadBytes) {
                    "Progress reports ${received.last()} bytes for ${release.downloadBytes} bytes on the wire"
                }
                check(received.zipWithNext().all { (first, next) -> first < next })
                check(received.contains(cut.toLong()))
                check(resuming == if (twice) listOf(cut.toLong(), secondCut.toLong()) else listOf(cut.toLong()))
            } else {
                if (fault == "cancel") {
                    check(attempt.cancelled && result.isFailure)
                    var delivered = false
                    attempt.complete(result, {}, { delivered = true })
                    check(!delivered)
                } else {
                    check(result.exceptionOrNull() is UpdateUnavailable) { "Unexpected failure: $fault $result" }
                }
            }
            if (fault == "legacy") check(resuming.isEmpty())
            job.get(4, TimeUnit.SECONDS)
        }
    }
    interrupted(release, apk)
    interrupted(compact, zipped)
    interrupted(release, apk, "twice")
    interrupted(compact, zipped, "twice")
    for (fault in listOf("exhausted", "lastChanged", "stalled", "legacy", "changed", "offset", "ignored", "dropped", "cancel")) {
        interrupted(compact, zipped, fault)
    }
    println("PASS interrupted raw and gzip updates recover twice and reject stalled or invalid continuations")

    // A stalled response cannot reach the progress callback. Cancelling
    // must release its connection without waiting for the read timeout.
    ServerSocket(0, 1, java.net.InetAddress.getByName("127.0.0.1")).use { listener ->
        listener.soTimeout = 4000
        val attempt = UpdateAttempt()
        val done = CountDownLatch(1)
        val reader = thread(isDaemon = true) {
            val origin = java.net.URI("http://127.0.0.1:${listener.localPort}")
            runCatching { attempt.request(origin, release.path) { it.responseCode } }
            done.countDown()
        }
        listener.accept().use { peer ->
            peer.soTimeout = 4000
            check(peer.getInputStream().read() != -1)
            attempt.cancel()
            attempt.cancel()
            check(done.await(3, TimeUnit.SECONDS)) { "Cancelled request still waiting for the server" }
        }
        reader.join(1000)
    }
    println("PASS Cancel interrupts a stalled update request before the read timeout")

    // Cancel during a stream, including when the progress percentage has
    // not yet changed. The next chunk must not keep the download running.
    val attempt = UpdateAttempt()
    val partial = ByteArrayOutputStream()
    val cancelled = runCatching {
        release.verifyAndCopy(apk.inputStream(), partial) {
            attempt.checkActive()
            attempt.cancel()
        }
    }
    check(cancelled.exceptionOrNull() is java.util.concurrent.CancellationException)
    check(partial.size() < apk.size)

    // The worker can have a verified download ready while Cancel is
    // waiting on the UI thread. It must discard it and leave a retry alone.
    val exports = mutableListOf<Int>()
    val discarded = mutableListOf<Int>()
    val retry = UpdateAttempt()
    attempt.complete(Result.success(12), discarded::add) { exports.add(it.getOrThrow()) }
    attempt.complete(Result.failure<Int>(Exception("late error")), discarded::add) { error("late UI") }
    retry.complete(Result.success(13), discarded::add) { exports.add(it.getOrThrow()) }
    check(exports == listOf(13) && discarded == listOf(12))
    println("PASS cancellation stops the transfer and discards a prepared file without disturbing a retry")

    val corrupt = apk.copyOf().apply { this[lastIndex] = 0 }
    for (invalid in listOf(corrupt, apk.dropLast(1).toByteArray(), apk + 0.toByte())) {
        check(runCatching {
            release.verifyAndCopy(invalid.inputStream(), ByteArrayOutputStream())
        }.isFailure)
    }
    check(runCatching { release.copy(version = "../0.2.172") }.isFailure)
    check(runCatching { release.copy(bytes = CollieRelease.MAX_BYTES + 1) }.isFailure)
    check(runCatching { release.copy(code = 0) }.isFailure)
    check(runCatching { release.copy(digest = "invalid") }.isFailure)
    println("PASS Android updates reject altered, truncated, oversized, and invalid releases")
}
KOTLIN
kotlinc android/CollieRelease.kt android/UpdateAttempt.kt "$stage/UpdateTest.kt" -include-runtime -d "$stage/test.jar"
java -jar "$stage/test.jar"
