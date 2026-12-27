package id.titip.app

import org.json.JSONObject
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.SecureRandom
import java.security.spec.PKCS8EncodedKeySpec
import java.security.spec.X509EncodedKeySpec
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

fun randomBytes(n: Int) = ByteArray(n).also { SecureRandom().nextBytes(it) }
fun ByteArray.toHex() = joinToString("") { "%02x".format(it) }
fun ByteArray.toB64Url(): String = Base64.getUrlEncoder().withoutPadding().encodeToString(this)
fun key32(s: String): ByteArray =
    Base64.getUrlDecoder().decode(s).also { require(it.size == 32) { "A key must have 32 bytes" } }

/** Message sealing. PROTOCOL.md describes the format. */
object Crypto {
    // The fixed DER bytes in front of a raw X25519 key in PKCS#8 and X.509 form.
    private val PRIVATE_PREFIX = "302e020100300506032b656e04220420".hex()
    private val PUBLIC_PREFIX = "302a300506032b656e032100".hex()
    private fun String.hex() = chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    /** Raw private and public key. */
    fun newKeyPair(): Pair<ByteArray, ByteArray> {
        val p = KeyPairGenerator.getInstance("X25519").generateKeyPair()
        return p.private.encoded.takeLast(32).toByteArray() to
            p.public.encoded.takeLast(32).toByteArray()
    }

    private fun hmac(key: ByteArray, data: ByteArray): ByteArray =
        Mac.getInstance("HmacSHA256").run { init(SecretKeySpec(key, "HmacSHA256")); doFinal(data) }

    /** HKDF-SHA256 with an empty salt. 32 bytes need only the first block. */
    fun kdf(secret: ByteArray, info: String) =
        hmac(hmac(ByteArray(32), secret), info.toByteArray() + 1.toByte())

    fun pairKey(private: ByteArray, public: ByteArray): ByteArray {
        val f = KeyFactory.getInstance("X25519")
        val dh = KeyAgreement.getInstance("X25519").run {
            init(f.generatePrivate(PKCS8EncodedKeySpec(PRIVATE_PREFIX + private)))
            doPhase(f.generatePublic(X509EncodedKeySpec(PUBLIC_PREFIX + public)), true)
            generateSecret()
        }
        return kdf(dh, "titip/v2/pair")
    }

    private fun cipher(mode: Int, key: ByteArray, nonce: ByteArray, aad: String) =
        Cipher.getInstance("AES/GCM/NoPadding").apply {
            init(mode, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
            updateAAD(aad.toByteArray())
        }

    fun sealBytes(key: ByteArray, aad: String, msg: ByteArray, nonce: ByteArray = randomBytes(12)) =
        nonce + cipher(Cipher.ENCRYPT_MODE, key, nonce, aad).doFinal(msg)

    /** Throws if the message was sealed with another key or for another purpose. */
    fun openBytes(key: ByteArray, aad: String, raw: ByteArray): ByteArray {
        require(raw.size >= 28) { "message too short" }
        return cipher(Cipher.DECRYPT_MODE, key, raw.copyOf(12), aad).doFinal(raw, 12, raw.size - 12)
    }

    fun seal(key: ByteArray, aad: String, msg: ByteArray, nonce: ByteArray = randomBytes(12)): String =
        Base64.getEncoder().encodeToString(sealBytes(key, aad, msg, nonce))

    fun open(key: ByteArray, aad: String, sealed: String): ByteArray =
        openBytes(key, aad, Base64.getDecoder().decode(sealed))

    /** Returns the body and one wrapped key for each other member, or only for those in [to]. */
    fun sealMessage(g: Group, id: String, plain: JSONObject, to: List<String>? = null): Pair<String, JSONObject> {
        val content = randomBytes(32)
        val keys = JSONObject()
        for (d in g.peers) if (to == null || d.id in to) keys.put(d.id,
            seal(pairKey(g.private, d.pub), "v2|$id|${g.device}|${d.id}", content))
        return seal(content, "v2|$id|${g.device}", plain.toString().toByteArray()) to keys
    }

    fun openMessage(g: Group, id: String, from: String, body: String, key: String): JSONObject {
        val sender = requireNotNull(g.peers.find { it.id == from }) { "sender is not in this group" }
        val content = open(pairKey(g.private, sender.pub), "v2|$id|$from|${g.device}", key)
        return JSONObject(String(open(content, "v2|$id|$from", body)))
    }
}
