package dev.collie.prototype

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Encrypts credentials using a device-local key that Android does not export. */
internal object CollieCredentialCrypto {
    private const val PROVIDER = "AndroidKeyStore"
    private const val ALIAS = "dev.collie.prototype.credentials.v1"
    private const val NONCE_SIZE = 12
    private const val TAG_BITS = 128

    @Synchronized
    private fun key(create: Boolean): SecretKey {
        val store = KeyStore.getInstance(PROVIDER).apply { load(null) }
        val existing = store.getKey(ALIAS, null)
        if (existing != null) return existing as SecretKey
        check(create) { "Collie credential key is missing" }
        val spec = KeyGenParameterSpec.Builder(
            ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setRandomizedEncryptionRequired(true)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER).run {
            init(spec)
            generateKey()
        }
    }

    fun crypt(name: String, encrypt: Boolean, input: ByteArray): ByteArray =
        try {
            crypt(key(encrypt), name, encrypt, input)
        } finally {
            input.fill(0)
        }

    internal fun crypt(key: SecretKey, name: String, encrypt: Boolean, input: ByteArray): ByteArray {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        if (encrypt) {
            cipher.init(Cipher.ENCRYPT_MODE, key)
            check(cipher.iv.size == NONCE_SIZE)
        } else {
            require(input.size >= NONCE_SIZE + TAG_BITS / 8)
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, input, 0, NONCE_SIZE))
        }
        cipher.updateAAD("collie-credential-v1:$name".toByteArray(Charsets.UTF_8))
        return if (encrypt) cipher.iv + cipher.doFinal(input)
        else cipher.doFinal(input, NONCE_SIZE, input.size - NONCE_SIZE)
    }
}
