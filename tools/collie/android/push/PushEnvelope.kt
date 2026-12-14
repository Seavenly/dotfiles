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
