package app.sillon.player

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Small secrets, encrypted with AES-256-GCM by a key that never leaves the Android keystore. The
 * name of a secret is authenticated with it, so that files cannot be swapped.
 */
class SecretVault(context: Context) {
    private val directory = File(context.noBackupFilesDir, "vault")

    fun save(name: String, value: ByteArray): Boolean {
        val target = file(name)
        // Never the name of a secret: they do not end with a tilde.
        val temporary = File(directory, "$name~")
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, key())
            cipher.updateAAD(name.toByteArray())
            val sealed = cipher.iv + cipher.doFinal(value)
            directory.mkdirs()
            // Written aside then renamed: a crash never leaves half a secret.
            temporary.writeBytes(sealed)
            temporary.renameTo(target)
        } catch (_: GeneralSecurityException) {
            false
        } catch (_: IOException) {
            false
        } finally {
            temporary.delete()
            value.fill(0)
        }
    }

    /** `null` when absent or unreadable (the keystore was reset): the user signs in again. */
    fun load(name: String): ByteArray? =
        try {
            val sealed = file(name).readBytes()
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(TAG_BITS, sealed, 0, IV_BYTES))
            cipher.updateAAD(name.toByteArray())
            cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
        } catch (_: GeneralSecurityException) {
            null
        } catch (_: IOException) {
            null
        } catch (_: IllegalArgumentException) {
            // Shorter than an IV: truncated file.
            null
        }

    fun delete(name: String): Boolean = file(name).delete()

    private fun file(name: String): File {
        require(NAMES.matches(name)) { "invalid secret name" }
        return File(directory, name)
    }

    @Synchronized
    private fun key(): SecretKey {
        val store = KeyStore.getInstance(PROVIDER).apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val spec =
            KeyGenParameterSpec
                .Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(KEY_BITS)
                .build()
        return KeyGenerator
            .getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
            .apply { init(spec) }
            .generateKey()
    }

    private companion object {
        const val PROVIDER = "AndroidKeyStore"
        const val ALIAS = "sillon-secrets"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val KEY_BITS = 256
        const val TAG_BITS = 128
        const val IV_BYTES = 12

        /** Never a path. Read by the tests of the Rust side, which hold the real names. */
        val NAMES = Regex("""[a-zA-Z0-9_-]+(\.[a-zA-Z0-9_-]+)*""")
    }
}
