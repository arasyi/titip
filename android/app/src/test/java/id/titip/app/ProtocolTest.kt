package id.titip.app

import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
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
        assertEquals(listOf(4, 8, 5, 3), listOf(3 to 400L, 8 to 400L, 5 to 2000L, 8 to 7000L).map { (n, ms) -> nextLimit(n, 8, ms) })
        assertEquals(listOf(1, 1, 1, 2), listOf(0L, 1L, CHUNK.toLong(), CHUNK + 1L).map(::chunkCount))
    }

    @Test
    fun browsingStaysInsideTheStorage() {
        val base = java.nio.file.Files.createTempDirectory("titip").toFile()
        val root = java.io.File(base, "0").apply { mkdir() }
        java.io.File(base, "01").mkdir()
        java.io.File(root, "DCIM").mkdir()
        java.nio.file.Files.createSymbolicLink(java.io.File(root, "link").toPath(), base.toPath())
        assertEquals(root.canonicalFile, inside(root, ""))
        assertEquals("DCIM", inside(root, "DCIM").name)
        assertEquals("DCIM", inside(root, "/DCIM/../DCIM").name)
        for (bad in listOf("..", "../01", "DCIM/../../01", "link", "link/01")) {
            assertThrows(java.io.IOException::class.java) { inside(root, bad) }
        }
        assertEquals("a.txt", freeName(root, "a.txt").name)
        assertEquals("a (2).txt", freeName(root, "a.txt").name)
        base.deleteRecursively()
    }

    @Test
    fun changesNeverReplaceAndCanBeUndone() {
        val root = java.nio.file.Files.createTempDirectory("titip").toFile()
        var now = 1_000_000L
        val s = Storage(root) { now }
        fun put(p: String, text: String) = File(root, p).apply { parentFile!!.mkdirs(); writeText(text) }
        fun read(p: String) = File(root, p).readText()
        fun refused(f: () -> Any?) { assertThrows(java.io.IOException::class.java) { f() } }
        put("a/x.txt", "1"); put("b/x.txt", "2"); put("a/sub/y.txt", "3"); put("Android/data/z", "4")

        s.copy("a/x.txt", "b"); assertEquals("1", read("b/x (2).txt")); assertEquals("2", read("b/x.txt"))
        s.move("a/x.txt", "b"); assertEquals("1", read("b/x (3).txt")); assertEquals(false, File(root, "a/x.txt").exists())
        s.move("b/x.txt", "b"); assertEquals("2", read("b/x.txt"))
        s.copy("a", ""); assertEquals("3", read("a (2)/sub/y.txt"))
        s.rename("b/x.txt", "new.txt"); assertEquals("2", read("b/new.txt"))
        refused { s.rename("b/new.txt", "x (2).txt") }
        for (bad in listOf("", " ", ".x", "a/b", "../c", "a:b")) refused { s.rename("b/new.txt", bad) }
        refused { s.move("a", "a/sub") }
        refused { s.copy("a", "a") }
        for (bad in listOf("", ".", "..", "Android", "android/data", "Android/data/z", ".Titip Trash", "none")) {
            refused { s.delete(bad, "1") }
            refused { s.move(bad, "b") }
        }
        refused { s.copy("b/new.txt", "Android/data") }
        s.makeFolder("b", "c"); refused { s.makeFolder("b", "c") }

        val batch = s.newBatch()
        s.delete("b/new.txt", batch); s.delete("a", batch)
        assertEquals(false, File(root, "a").exists())
        assertEquals(2L, s.trashSize())
        put("b/new.txt", "newer")
        s.restore("b/new.txt", batch); s.restore("a", batch)
        assertEquals("newer", read("b/new.txt")); assertEquals("2", read("b/new (2).txt")); assertEquals("3", read("a/sub/y.txt"))
        refused { s.restore("../../b", batch) }
        refused { s.restore("a", "..") }

        val old = s.newBatch(); s.delete("a", old)
        now += 8L * 24 * 3600 * 1000
        s.purge(); assertEquals(0L, s.trashSize())
        root.deleteRecursively()
    }

    @Test
    fun guestsGetLessByDefault() {
        val key = ByteArray(32) { 1 }
        val g = Group("https://x", "r", "me", "t", key, null, 1,
            listOf(Device("me", "Me", key), Device("a", "A", key), Device("b", "B", key, true)))
        assertTrue(g.perm("a").clipboard && g.perm("a").files)
        assertTrue(!g.perm("b").clipboard && g.perm("b").files)
        assertTrue(!g.perm("unknown").clipboard && !g.perm("unknown").files)
        g.allowFiles("a", false)
        assertTrue(g.shareClipboard("b", true) && g.version == 2L)
        val same = Group.parse(g.json())
        assertTrue(same.devices[2].guest && same.perm("b").clipboard && !same.perm("a").files && same.perm("a").clipboard)
        // Turning the clipboard off is for all devices, so it is in the roster.
        assertTrue(same.shareClipboard("a", false) && !same.perm("a").clipboard)
        val other = Group("https://x", "r", "b", "t", key, null, 1, Group.parseDevices(same.devicesJson()))
        assertTrue(!other.perm("a").clipboard && other.perm("me").clipboard)
        // A guest only decides for itself.
        assertTrue(!other.shareClipboard("me", false) && !other.perm("me").clipboard && other.devices[0].clip)
    }

    @Test
    fun changesMadeAtTheSameTimeAreMerged() {
        val key = ByteArray(32) { 1 }
        val all = listOf("a", "b", "c").map { Device(it, it, key) }
        val a = Group("https://x", "r", "a", "t", key, null, 1, all)
        val b = Group("https://x", "r", "b", "t", key, null, 1, all + Device("d", "d", key))
        a.shareClipboard("c", false)
        b.edit("c") { it.copy(guest = true, clip = false) }
        val old = a.devices
        a.merge(b.devices, b.removed)
        b.merge(old, emptySet())
        assertEquals(a.roster, b.roster)
        assertTrue(a.devices.size == 4 && a.devices[2].guest && !b.perm("c").clipboard)
        // An old roster does not bring a removed device back.
        b.remove("c")
        b.merge(old, emptySet())
        a.merge(b.devices, b.removed)
        assertEquals(a.roster, b.roster)
        val saved = Group.parse(a.json())
        assertTrue(saved.devices.size == 3 && saved.roster == a.roster && saved.untold == setOf("c"))
    }

    @Test fun knowsAnAddressOfARelay() {
        org.junit.Assert.assertEquals("https://a.example", Group.address(" https://a.example/ "))
        for (bad in listOf("http://a.example", "https://", "a.example", ""))
            try { Group.address(bad); org.junit.Assert.fail(bad) } catch (e: IllegalArgumentException) { }
        // The same as on computers.
        org.junit.Assert.assertEquals("38612c96", Group.addressId("https://a.example"))
    }
}
