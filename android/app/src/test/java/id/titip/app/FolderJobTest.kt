package id.titip.app

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.file.Files as Disk

class FolderJobTest {
    private fun part(i: Int, data: ByteArray) = ByteBuffer.allocate(4).putInt(i).array() + data

    @Test fun folderIsPutTogether() {
        val dir = Disk.createTempDirectory("titip").toFile()
        File(dir, "Trip").mkdir()
        val big = ByteArray((BATCH + 5).toInt()) { (it % 251).toByte() }
        val j = FolderJob("pc", "Docs/Trip", dir)
        fun page(vararg f: List<Any>) = JSONObject().put("total", 5).put("files", JSONArray(f.map { JSONArray(it) }))
        assertEquals(2, j.list(page(listOf("a", -1, 0), listOf("a/b.txt", 3, 1_600_000_000_000))))
        assertEquals(null, j.next(0))
        assertEquals(null, j.list(page(listOf("empty", -1, 0), listOf("big", big.size, 0), listOf("gone.txt", 4, 0))))
        val (one, ask) = j.next(0)!!
        val (two, rest) = j.next(0)!!
        assertEquals(null, j.next(0))
        assertEquals("""[["a/b.txt",3,0,3],["big",${big.size},0,${BATCH - 3}]]""", ask.toString())
        assertEquals("""[["big",${big.size},${BATCH - 3},8],["gone.txt",4,0,4]]""", rest.toString())
        // The second one comes first, and the first one only after another try.
        fun take(file: String, data: ByteArray) {
            val (_, to) = j.arrived(file)!!
            assertEquals(null, j.arrived(file))
            j.unpacked(file, j.working { FolderJob.unpack(data.inputStream(), to) })
        }
        take(two, part(0, big.copyOfRange((BATCH - 3).toInt(), big.size)))
        assertTrue(j.failed(one, 1, 0))
        assertEquals(null, j.next(10))
        val again = j.next(60_000)!!.first
        assertFalse(j.isComplete)
        take(again, part(0, "abc".toByteArray()) + part(1, big.copyOf((BATCH - 3).toInt())))
        assertTrue(j.isComplete)
        val (at, missing) = j.finish()
        j.end()
        assertEquals(File(dir, "Trip (2)") to 1, at to missing)
        assertEquals("abc", File(at, "a/b.txt").readText())
        assertEquals(1_600_000_000_000, File(at, "a/b.txt").lastModified())
        assertTrue(File(at, "big").readBytes().contentEquals(big) && File(at, "empty").isDirectory && !File(at, "gone.txt").exists())
        assertEquals(setOf("Trip", "Trip (2)"), dir.list()!!.toSet())
        assertThrows(IOException::class.java) { j.working { } }
        dir.deleteRecursively()
    }

    @Test fun badPathsAndBundlesAreRefused() {
        for (p in listOf("../x", "a//b", "/etc", "a/..", "")) assertThrows(p, IOException::class.java) { FolderJob.local(p) }
        assertEquals("a/b_c", FolderJob.local("a/b:c"))
        val to = listOf(FolderJob.Target(File.createTempFile("titip", null), 0, 4))
        for (bad in listOf(part(1, ByteArray(4)), part(0, ByteArray(3)), part(0, ByteArray(4)) + part(0, ByteArray(4)), ByteArray(2)))
            assertThrows(IOException::class.java) { FolderJob.unpack(bad.inputStream(), to) }
        to[0].file.delete()
    }
}
