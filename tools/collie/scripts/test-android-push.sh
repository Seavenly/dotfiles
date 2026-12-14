#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cat > "$stage/Test.kt" <<'KOTLIN'
package dev.collie.prototype

fun main() {
    val bytes = java.util.Base64.getDecoder().decode(readln())
    val binding = "a".repeat(32)
    val key = ByteArray(32) { it.toByte() }
    val text = decryptPush(binding, key.copyOf(), bytes)
    check(text == """{"id":"event","title":"Café · done","at":123}""")
    check(runCatching { decryptPush("wrong", key.copyOf(), bytes) }.isFailure)
    bytes[12] = (bytes[12].toInt() xor 1).toByte()
    check(runCatching { decryptPush(binding, key.copyOf(), bytes) }.isFailure)
    check(runCatching { decryptPush(binding, key.copyOf(), bytes.take(12).toByteArray()) }.isFailure)
}
KOTLIN
kotlinc android/push/PushEnvelope.kt "$stage/Test.kt" -include-runtime -d "$stage/test.jar"
PYTHONPATH=scripts python3 - <<'PY' | java -jar "$stage/test.jar"
import hq_push
device = dict(binding="a"*32, token="fixture", secret=bytes(range(32)))
print(hq_push.message(device, "event", "Café · done", 123)["message"]["data"]["sealed"])
PY
