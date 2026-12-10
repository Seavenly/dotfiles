#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cat > "$stage/UpdateTest.kt" <<'KOTLIN'
package dev.collie.prototype

import java.io.ByteArrayOutputStream
import java.security.MessageDigest

fun main() {
    val apk = ByteArray(128 * 1024 + 5) { it.toByte() }
    val hash = MessageDigest.getInstance("SHA-256").digest(apk).joinToString("") { "%02x".format(it) }
    val release = CollieRelease("0.2.172", 174, apk.size.toLong(), hash)
    check(release.path == "/collie-android-0.2.172-arm64-v8a.apk")
    val copied = ByteArrayOutputStream()
    val progress = mutableListOf<Long>()
    release.verifyAndCopy(apk.inputStream(), copied, progress::add)
    check(progress.zipWithNext().all { (prior, next) -> next > prior })
    check(progress.last() == release.bytes)
    check(copied.toByteArray().contentEquals(apk))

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
kotlinc android/CollieRelease.kt "$stage/UpdateTest.kt" -include-runtime -d "$stage/test.jar"
java -jar "$stage/test.jar"
