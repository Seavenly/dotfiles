package dev.collie.prototype

import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

internal fun decryptPush(binding: String, secret: ByteArray, sealed: ByteArray): String {
    try {
        require(sealed.size in 28..4096 && secret.size == 32)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(secret, "AES"), GCMParameterSpec(128, sealed, 0, 12))
        cipher.updateAAD(binding.toByteArray())
        return String(cipher.doFinal(sealed, 12, sealed.size - 12), Charsets.UTF_8)
    } finally {
        secret.fill(0)
    }
}

// The encrypted on-device record also contains routing scope and local UI
// labels. Copy only the fields required by HQ into each registration.
internal fun pushRegistration(
    device: (String) -> String, token: String, project: String,
): Map<String, String> = mapOf(
    "binding" to device("binding"),
    "secret" to device("secret"),
    "token" to token,
    "project" to project,
)
