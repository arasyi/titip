package id.titip.app

import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.EOFException
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.RandomAccessFile
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write

/** Files from this size on are cut up, too. */
const val BATCH = 48L * CHUNK
private const val BATCH_FILES = 300
private const val AT_ONCE = 2
private const val MAX_TRIES = 20
private const val SPARE = 200L * CHUNK

/**
 * Downloads a folder, or a file that is too large for one transfer. It is cut into batches, which arrive as bundles,
 * and are put together in a hidden folder. Belongs to the main thread, except where it says so.
 */
class FolderJob(val on: String, path: String, private val dir: File, large: Entry? = null, val open: Boolean = false) {
    private class Item(val path: String, val size: Long, val time: Long) { var got = 0L }
    /** Part of a file: its index, and which bytes. */
    private class Piece(val item: Int, val offset: Long, val length: Long)
    private class Batch(val pieces: List<Piece>) { var tries = 0; var notBefore = 0L }
    /** [news] is when the other device was last heard of, or null once the bundle is being fetched. */
    private class Running(val batch: Batch, var news: Long?) { var sent = 0L; var came = 0L }
    class Target(val file: File, val offset: Long, val length: Long)

    val id = randomBytes(16).toHex()
    val name = path.substringAfterLast('/')
    private val single = large != null
    /** The folder on the other device that all paths start from. */
    val base = if (single) path.substringBeforeLast('/', "") else path
    /** Whether the last bundle came over the local network. */
    var direct: Boolean? = null
    var listing = !single
        private set
    private var listed = 0
    private val work = File(dir, ".$id.titip")
    private val folders = mutableListOf<String>()
    private val items = mutableListOf<Item>()
    private val todo = ArrayDeque<Batch>()
    private val running = mutableMapOf<String, Running>()
    /** Shared by the batches, so that one can begin while another is unpacked. Only [end] needs it alone. */
    private val lock = ReentrantReadWriteLock()
    private var ended = false // under the lock

    init {
        if (large != null) {
            items += Item(name, large.size, large.time)
            plan()
        }
    }

    val size get() = items.sumOf { it.size }
    val done get() = minOf(size, items.sumOf { it.got } + running.values.sumOf { it.sent + it.came } / 2)
    val isComplete get() = !listing && todo.isEmpty() && running.isEmpty()

    fun shown(waiting: Boolean = listing) = Transfer(id, safeName(name), true, size, done, direct = direct, waiting = waiting, job = true)

    private fun plan() {
        // Android makes room by itself when other apps only keep things for later, but not always enough.
        if (dir.usableSpace < size + SPARE) throw IOException("There is not enough space on this phone")
        var pieces = mutableListOf<Piece>()
        var bytes = 0L
        fun close() { todo += Batch(pieces); pieces = mutableListOf(); bytes = 0 }
        items.forEachIndexed { i, f ->
            var offset = 0L
            do {
                val n = minOf(f.size - offset, BATCH - bytes)
                pieces += Piece(i, offset, n)
                offset += n
                bytes += n
                if (bytes >= BATCH || pieces.size >= BATCH_FILES) close()
            } while (offset < f.size)
        }
        if (pieces.isNotEmpty()) close()
    }

    /** Takes one page of the list. Returns where the next one starts, or null after the last. */
    fun list(a: JSONObject): Int? {
        if (a.has("error")) throw IOException(a.getString("error"))
        val files = a.getJSONArray("files")
        for (i in 0 until files.length()) files.getJSONArray(i).let { f ->
            local(f.getString(0)) // refuses what is not a plain path
            if (f.getLong(1) < 0) folders += f.getString(0) else items += Item(f.getString(0), f.getLong(1), f.getLong(2))
        }
        listed += files.length()
        if (files.length() > 0 && listed < a.getInt("total")) return listed
        listing = false
        plan()
        return null
    }

    /** The next batch to ask for: a new file id, and what goes into it. */
    fun next(now: Long): Pair<String, JSONArray>? {
        if (listing || running.size >= AT_ONCE) return null
        val b = todo.firstOrNull { it.notBefore <= now } ?: return null
        todo.remove(b)
        val file = randomBytes(16).toHex()
        running[file] = Running(b, now)
        return file to JSONArray(b.pieces.map { p -> items[p.item].let { JSONArray(listOf(it.path, it.size, p.offset, p.length)) } })
    }

    fun has(file: String) = file in running

    fun sent(file: String, bytes: Long, now: Long) { running[file]?.takeIf { it.news != null }?.let { it.sent = bytes; it.news = now } }
    fun came(file: String, bytes: Long) { running[file]?.came = bytes }

    /** The bundle can be fetched: where to keep it, and where its parts go. */
    fun arrived(file: String): Pair<File, List<Target>>? {
        val r = running[file]?.takeIf { it.news != null } ?: return null
        r.news = null
        r.sent = r.batch.pieces.sumOf { it.length }
        return File(work, file) to r.batch.pieces.map { Target(File(File(work, "files"), local(items[it.item].path)), it.offset, it.length) }
    }

    /** The bundle did not come directly after all, so the other device puts it on the relay. */
    fun lost(file: String, now: Long) { running[file]?.let { it.news = now; it.sent = 0; it.came = 0 } }

    /** [got] are the parts that were in the bundle. The other device leaves out files that have changed. */
    fun unpacked(file: String, got: List<Int>) {
        val r = running.remove(file) ?: return
        for (i in got) r.batch.pieces[i].let { items[it.item].got += it.length }
    }

    /** Puts a batch back. Returns false when it was tried too often; [weight] is how much this time counts. */
    fun failed(file: String, weight: Int, now: Long): Boolean {
        val b = running.remove(file)?.batch ?: return true
        b.tries += weight
        b.notBefore = now + minOf(3000L * b.tries, 30_000)
        todo.addFirst(b)
        return b.tries < MAX_TRIES
    }

    /** Batches that the other device has not said anything about for a while. */
    fun silent(now: Long, after: Long) = running.filterValues { r -> r.news?.let { now - it > after } == true }.keys.toList()

    /** On any thread: does something in the hidden folder, unless that is gone. */
    fun <T> working(what: () -> T): T = lock.read {
        if (ended) throw IOException("cancelled")
        work.mkdirs()
        if (!work.isDirectory) throw IOException("Cannot save to Downloads")
        what()
    }

    /** On any thread: moves the result to its final place. Returns that, and how many files are missing. */
    fun finish(): Pair<File, Int> = working {
        val files = File(work, "files")
        files.mkdirs()
        for (f in folders) File(files, local(f)).mkdirs()
        var missing = 0
        for (i in items) File(files, local(i.path)).let {
            if (i.got == i.size && it.exists()) it.setLastModified(i.time) else { missing++; it.delete() }
        }
        if (single && missing > 0) throw IOException("The file has changed or is gone")
        val to = if (single) freeName(dir, safeName(name)) else {
            val plain = safeName(name)
            (1..999).map { File(dir, if (it == 1) plain else "$plain ($it)") }.firstOrNull { !it.exists() } ?: throw IOException("Too many folders are called $plain")
        }
        if (!(if (single) File(files, local(name)) else files).renameTo(to)) {
            if (single) to.delete() // only its name was reserved
            throw IOException("Cannot save to Downloads")
        }
        to to missing
    }

    /** On any thread: removes what is unfinished. */
    fun end() = lock.write { ended = true; work.deleteRecursively(); Unit }

    companion object {
        /** Where a path from another device goes below the hidden folder. */
        fun local(path: String) = path.split('/').joinToString("/") { p ->
            if (p.isEmpty() || p == "." || p == "..") throw IOException("Cannot save $path")
            p.map { if (it.isISOControl() || it in "\\<>:\"|?*") '_' else it }.joinToString("")
        }

        /** Writes the parts in a bundle to their files. Returns which parts there were. */
        fun unpack(bundle: InputStream, to: List<Target>): List<Int> = BufferedInputStream(bundle, 1 shl 16).use { s ->
            val got = mutableListOf<Int>()
            val buffer = ByteArray(1 shl 16)
            while (true) {
                var i = s.read()
                if (i < 0) break
                repeat(3) { i = (i shl 8) or s.read().also { b -> if (b < 0) throw EOFException("a damaged bundle") } }
                val t = to.getOrNull(i)?.takeIf { i !in got } ?: throw IOException("a damaged bundle")
                t.file.parentFile!!.mkdirs()
                RandomAccessFile(t.file, "rw").use { f ->
                    f.seek(t.offset)
                    var left = t.length
                    while (left > 0) {
                        val n = s.read(buffer, 0, minOf(left, buffer.size.toLong()).toInt())
                        if (n < 0) throw EOFException("an incomplete bundle")
                        f.write(buffer, 0, n)
                        left -= n
                    }
                }
                got += i
            }
            got
        }

        /** Removes what an earlier run left unfinished. */
        fun clean(dir: File, before: Long) = dir.listFiles { f -> f.isDirectory && f.lastModified() < before && f.name.matches(Regex("\\.[0-9a-f]{32}\\.titip")) }
            ?.forEach { it.deleteRecursively() }
    }
}
