#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cat > "$stage/UpdateTest.kt" <<'KOTLIN'
package dev.collie.prototype

import java.io.ByteArrayOutputStream
import java.security.MessageDigest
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
    val cached = java.io.File.createTempFile("collie-saved-", ".apk")
    val update = VerifiedUpdate(cached, compact)
    val saved = ByteArrayOutputStream()
    cached.writeBytes(apk)
    update.save { saved }
    check(saved.toByteArray().contentEquals(apk) && !cached.exists())
    cached.writeBytes(apk)
    check(runCatching { update.save { null } }.isFailure && !cached.exists())
    cached.writeBytes(apk.copyOf().apply { this[0] = 1 })
    check(runCatching { update.save { ByteArrayOutputStream() } }.isFailure && !cached.exists())
    cached.writeBytes(apk)
    update.discard()
    check(!cached.exists())
    println("PASS saving verified APKs, detecting cache corruption and cleaning up after cancellation or failure")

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
    val saves = mutableListOf<Int>()
    val discarded = mutableListOf<Int>()
    val retry = UpdateAttempt()
    attempt.complete(Result.success(12), discarded::add) { saves.add(it.getOrThrow()) }
    attempt.complete(Result.failure<Int>(Exception("late error")), discarded::add) { error("late UI") }
    retry.complete(Result.success(13), discarded::add) { saves.add(it.getOrThrow()) }
    check(saves == listOf(13) && discarded == listOf(12))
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
