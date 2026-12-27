package id.titip.app

import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test
import java.io.File

class ProtocolTest {
    /** The Mac app checks the same file. */
    @Test
    fun sharedVectors() {
        val v = JSONObject(File("../../test-vectors.json").readText())
        fun s(k: String) = v.getString(k)
        fun k(n: String) = key32(s(n))
        assertArrayEquals(k("pair_key"), Crypto.pairKey(k("private_a"), k("public_b")))
        assertArrayEquals(k("pair_key"), Crypto.pairKey(k("private_b"), k("public_a")))
        assertEquals(s("invite_token"), Crypto.kdf(k("invite"), "titip/v2/invite-token").toHex())
        assertArrayEquals(k("invite_key"), Crypto.kdf(k("invite"), "titip/v2/invite-key"))
        val nonce = s("nonce").chunked(2).map { it.toInt(16).toByte() }.toByteArray()
        val plain = s("plain").toByteArray()
        assertEquals(s("sealed"), Crypto.seal(k("pair_key"), s("aad"), plain, nonce))
        assertArrayEquals(plain, Crypto.open(k("pair_key"), s("aad"), s("sealed")))
        assertThrows(Exception::class.java) { Crypto.open(k("pair_key"), "other", s("sealed")) }
    }

    private val code = "titip://pair?relay=https%3A%2F%2Fx.example%2F&room=r&device=d" +
        "&pub=${"A".repeat(43)}&invite=${"A".repeat(43)}"

    @Test
    fun pairingCode() {
        val g = Group.fromPairing(" $code\n", "Phone")
        assertEquals("https://x.example", g.relay)
        assertEquals(listOf("d"), g.peers.map { it.id })
        for (bad in listOf("hello", "a b", "titip://pair", code.replace("https", "http"),
            code.replace("invite=AAAA", "invite="))) {
            assertThrows(IllegalArgumentException::class.java) { Group.fromPairing(bad, "Phone") }
        }
    }

    @Test
    fun onlyMembersCanReadAndWrite() {
        val a = Group.parse(Group.fromPairing(code, "A").json())
        val b = Group.fromPairing(a.pairingCode(randomBytes(32)), "B")
        a.devices = listOf(a.me, b.me)
        a.invite = null
        assertNull(Group.parse(a.json()).invite)
        val (body, keys) = Crypto.sealMessage(a, "id", JSONObject().put("text", "héllo"))
        val k = keys.getString(b.device)
        assertEquals("héllo", Crypto.openMessage(b, "id", a.device, body, k).getString("text"))
        b.devices = listOf(b.me)
        assertThrows(Exception::class.java) { Crypto.openMessage(b, "id", a.device, body, k) }
    }

    @Test
    fun fileNamesStayInsideTheFolder() {
        for ((given, want) in listOf("a.txt" to "a.txt", "../../etc/passwd" to "passwd", "C:\\x\\y.pdf" to "y.pdf",
            ".bashrc" to "bashrc", ".." to "file", "" to "file", "a\nb?.txt" to "a_b_.txt", "x/" to "file")) {
            assertEquals(want, safeName(given))
        }
        assertEquals(listOf(1, 1, 1, 2), listOf(0L, 1L, CHUNK.toLong(), CHUNK + 1L).map(::chunkCount))
    }
}
