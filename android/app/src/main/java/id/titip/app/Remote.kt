package id.titip.app

import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import org.json.JSONArray
import org.json.JSONObject
import java.nio.ByteBuffer
import java.util.Base64
import java.util.concurrent.Executors

private const val ANSWER_MS = 14_000L
private const val FETCH_MS = 45_000L
private const val FRESH_MS = 10_000L
private const val SILENT = "The device does not answer. It may be offline, or need a newer Titip."

/** Asks other devices about their files. PROTOCOL.md describes the messages. Runs on the main thread. */
class Remote(
    private val question: (String, JSONObject) -> Unit, // directly if possible
    private val tell: (String, JSONObject) -> Unit,
    private val onChange: (Transfer) -> Unit,
) {
    private class Pending(val on: String, var until: Long, val done: (JSONObject) -> Unit)
    private class Wanted(val on: String, var transfer: Transfer, val open: Boolean, var news: Long)

    private val main = Handler(Looper.getMainLooper())
    private val pending = mutableMapOf<String, Pending>()
    private val wanted = mutableMapOf<String, Wanted>()
    private val check = Runnable { check() }
    private val now get() = System.currentTimeMillis()

    fun stop() {
        main.removeCallbacks(check)
        pending.clear()
        wanted.clear()
    }

    private fun check() {
        main.removeCallbacks(check)
        for ((req, p) in pending.filter { now > it.value.until }) {
            pending.remove(req)
            p.done(JSONObject().put("error", SILENT))
        }
        for ((id, w) in wanted.filter { it.value.transfer.waiting && now - it.value.news > FETCH_MS }) fail(id, w, SILENT)
        if (pending.isNotEmpty() || wanted.values.any { it.transfer.waiting }) main.postDelayed(check, 1000)
    }

    /** [done] gets the answer, which has `error` if there is none. */
    fun ask(on: String, ask: JSONObject, wait: Long = ANSWER_MS, done: (JSONObject) -> Unit): String {
        val req = randomBytes(16).toHex()
        pending[req] = Pending(on, now + wait, done)
        question(on, JSONObject().put("kind", "ask").put("req", req).put("ts", now).put("ask", ask))
        check()
        return req
    }

    /** Gets a file. It arrives like any other one. */
    fun fetch(on: String, path: String, size: Long, open: Boolean) {
        val t = Transfer(randomBytes(16).toHex(), path.substringAfterLast('/'), true, size, waiting = true)
        wanted[t.id] = Wanted(on, t, open, now)
        onChange(t)
        tell(on, JSONObject().put("kind", "fetch").put("file", t.id).put("path", path))
        check()
    }

    private fun fail(id: String, w: Wanted, why: String) {
        wanted.remove(id)
        onChange(w.transfer.copy(waiting = false, error = why))
    }

    fun receive(from: String, m: JSONObject) {
        when (m.getString("kind")) {
            "answer" -> {
                val req = m.getString("req")
                val p = pending[req]?.takeIf { it.on == from } ?: return
                if (m.optBoolean("done")) {
                    pending.remove(req)
                    p.done(m.getJSONObject("answer"))
                } else p.until = now + ANSWER_MS
            }
            "progress" -> m.getJSONObject("files").let { f ->
                for (id in f.keys()) wanted[id]?.takeIf { it.on == from }?.news = now
            }
            "refused" -> {
                val id = m.getString("file")
                wanted[id]?.takeIf { it.on == from }?.let { fail(id, it, m.getString("error")) }
            }
        }
    }

    /** What was asked for is always welcome. */
    fun isWanted(from: String, file: String) = wanted[file]?.on == from

    /** Returns whether the file should be opened now. */
    fun transferChanged(t: Transfer): Boolean {
        val w = wanted[t.id] ?: return false
        w.transfer = t
        w.news = now
        if (t.finished) wanted.remove(t.id)
        return t.finished && w.open
    }
}

data class Entry(val name: String, val dir: Boolean, val size: Long, val time: Long) {
    val base get() = name.substringAfterLast('/')
    private val ext get() = name.substringAfterLast('.', "").lowercase()
    val isImage get() = !dir && ext in IMAGES
    val isVideo get() = !dir && ext in VIDEOS
    val hasPicture get() = isImage || isVideo || (!dir && ext in OTHERS)
    /** The large preview is worth looking at. */
    val canPreview get() = isImage || isVideo

    private companion object {
        val IMAGES = "jpg jpeg png gif webp heic heif bmp avif tif tiff".split(" ").toSet()
        val VIDEOS = "mp4 mov m4v mkv webm 3gp".split(" ").toSet()
        val OTHERS = setOf("pdf", "mp3", "m4a", "flac")
    }
}

enum class Sort(val key: String, val text: String) { NAME("name", "Name"), TIME("time", "Date"), SIZE("size", "Size") }

/** What the file screen shows: the files of one other device. */
class Explorer(context: Context, val device: String, private val remote: Remote) {
    class Held(val move: Boolean, val paths: List<String>)
    class Note(val text: String, val undo: (() -> Unit)? = null)
    private class Seen(val entries: List<Entry>, val total: Int, val readonly: Boolean, val at: Long)

    private val prefs = context.getSharedPreferences("explorer", Context.MODE_PRIVATE)
    private val main = Handler(Looper.getMainLooper())
    private val decoding = Executors.newFixedThreadPool(2)

    var path by mutableStateOf("")
        private set
    var find by mutableStateOf<String?>(null) // null while not searching
        private set
    var entries by mutableStateOf(emptyList<Entry>())
        private set
    var total by mutableStateOf(0)
        private set
    var places by mutableStateOf(emptyList<Pair<String, String>>())
        private set
    var trash by mutableStateOf(0L)
        private set
    var readonly by mutableStateOf(true)
        private set
    var busy by mutableStateOf(false)
        private set
    var working by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var held by mutableStateOf<Held?>(null)
    var note by mutableStateOf<Note?>(null)
    /** The names of what is selected. */
    val picked = mutableStateListOf<String>()
    /** The entry in the large preview. */
    var looking by mutableStateOf<Entry?>(null)
    var sort by mutableStateOf(Sort.entries.find { it.name == prefs.getString("sort", null) } ?: Sort.NAME)
        private set
    var reverse by mutableStateOf(prefs.getBoolean("reverse", false))
        private set
    var icons by mutableStateOf(prefs.getBoolean("icons", false))
        private set

    private var req = ""
    private val seen = LinkedHashMap<String, Seen>()
    private val lists = mutableMapOf<String, LazyListState>()
    private val grids = mutableMapOf<String, LazyGridState>()
    private val here get() = "$path|$find|$sort|$reverse"
    val list get() = lists.getOrPut(here) { LazyListState() }
    val grid get() = grids.getOrPut(here) { LazyGridState() }

    fun stop() {
        main.removeCallbacksAndMessages(null)
        decoding.shutdownNow()
        req = "stopped"
    }

    fun full(e: Entry) = if (path.isEmpty()) e.name else "$path/${e.name}"

    fun go(to: String, search: String? = null) {
        path = to
        find = search
        picked.clear()
        looking = null
        show()
    }

    private fun show() {
        waiting.clear()
        val old = seen[here]
        entries = old?.entries.orEmpty()
        total = old?.total ?: 0
        old?.let { readonly = it.readonly }
        error = null
        // Show a folder that was open before at once, and only ask if that was a while ago.
        if (old != null && System.currentTimeMillis() - old.at < FRESH_MS) { req = ""; busy = false } else load(0)
    }

    /** Leaves the search, or the folder. Returns whether there was something to leave. */
    fun up(): Boolean {
        when {
            looking != null -> looking = null
            picked.isNotEmpty() -> picked.clear()
            find != null -> go(path)
            path.isNotEmpty() -> go(path.substringBeforeLast('/', ""))
            else -> return false
        }
        return true
    }

    fun load(from: Int) {
        busy = true
        val key = here
        var mine = ""
        mine = remote.ask(device, JSONObject().put("what", "list").put("path", path).put("find", find.orEmpty())
            .put("sort", sort.key).put("reverse", reverse).put("from", from)) { a ->
            if (mine != req) return@ask // another folder was opened in the meantime
            busy = false
            error = a.optString("error").ifEmpty { null }
            if (error != null) {
                entries = emptyList()
                picked.clear()
                seen.clear()
                return@ask
            }
            val got = a.getJSONArray("entries").let { l -> List(l.length()) { l.getJSONObject(it) } }.map {
                Entry(it.getString("name"), it.getBoolean("dir"), it.getLong("size"), it.getLong("time"))
            }
            val names = if (from > 0) entries.map { it.name }.toSet() else emptySet()
            entries = if (from > 0) entries + got.filter { it.name !in names } else got
            total = if (got.isEmpty()) entries.size else a.getInt("total")
            readonly = a.optBoolean("readonly")
            trash = a.optLong("trash")
            places = a.getJSONArray("places").let { l -> List(l.length()) { l.getJSONArray(it) } }
                .map { it.getString(0) to it.getString(1) }
            if (from == 0) picked.retainAll(got.map { it.name }.toSet())
            seen.remove(key)
            seen[key] = Seen(entries, total, readonly, System.currentTimeMillis())
            if (seen.size > 40) seen.remove(seen.keys.first())
        }
        req = mine
    }

    /** Also forgets the other folders, because a change can affect several. */
    fun refresh() {
        seen.clear()
        load(0)
    }

    fun more() { if (!busy && error == null && entries.isNotEmpty() && entries.size < total) load(entries.size) }

    fun arrange(by: Sort) {
        reverse = by == sort && !reverse
        sort = by
        prefs.edit().putString("sort", by.name).putBoolean("reverse", reverse).apply()
        show()
    }

    fun toggleIcons() {
        icons = !icons
        prefs.edit().putBoolean("icons", icons).apply()
    }

    fun pick(e: Entry) { if (!picked.remove(e.name)) picked += e.name }
    fun pickAll() { picked.clear(); picked += entries.map { it.name } }
    val chosen get() = entries.filter { it.name in picked }

    fun download(some: List<Entry>, open: Boolean = false) {
        val files = some.filter { !it.dir }
        for (e in files) remote.fetch(device, full(e), e.size, open && files.size == 1)
        val skipped = some.size - files.size
        note = Note(when {
            files.isEmpty() -> "Folders can only be downloaded to a computer so far"
            open -> "Getting “${files[0].base}” to open it"
            else -> "Downloading ${count(files.size, "file")} to Downloads" + if (skipped > 0) ". Folders are left out." else ""
        })
        picked.clear()
    }

    private fun change(op: String, paths: List<String> = emptyList(), to: String? = null, name: String? = null,
                       done: (JSONObject) -> String) {
        working = true
        val ask = JSONObject().put("what", "change").put("op", op).put("paths", JSONArray(paths))
        to?.let { ask.put("to", it) }
        name?.let { ask.put("name", it) }
        picked.clear()
        remote.ask(device, ask) { a ->
            working = false
            val bad = a.optString("error").ifEmpty { a.optString("problem") }
            val undo = a.optString("undo").ifEmpty { null }?.takeIf { a.optInt("done") > 0 }
            note = Note(bad.ifEmpty { done(a) }, undo?.let { batch ->
                { change("restore", paths.take(a.getInt("done")), batch) { "${count(it.getInt("done"))} put back" } }
            })
            refresh()
        }
    }

    fun delete(some: List<Entry>) = change("delete", some.map(::full)) { "${count(it.getInt("done"))} deleted" }
    fun rename(e: Entry, name: String) { if (name != e.base) change("rename", listOf(full(e)), name = name) { "Renamed to “${it.getString("name")}”" } }
    fun makeFolder(name: String) = change("folder", to = path, name = name) { "“${it.getString("name")}” created" }
    fun emptyTrash() = change("empty") { "The trash is empty" }
    fun hold(move: Boolean) { held = Held(move, chosen.map(::full)); picked.clear() }
    fun put() {
        val h = held ?: return
        held = null
        change(if (h.move) "move" else "copy", h.paths, path) { "${count(it.getInt("done"))} ${if (h.move) "moved" else "copied"}" }
    }

    // Small pictures: only for what is on the screen, a few at a time, and remembered.
    /** An empty value means that there is none. */
    val pictures = mutableStateMapOf<String, ImageBitmap?>()
    val large = mutableStateMapOf<String, ImageBitmap?>()
    private val order = ArrayDeque<String>()
    private val waiting = LinkedHashMap<String, String>() // keys and paths
    private var running = 0
    private val ask = Runnable { askForPictures() }

    fun key(e: Entry) = "${full(e)}|${e.time}"

    fun want(e: Entry) {
        val k = key(e)
        if (k in pictures || k in waiting) return
        waiting[k] = full(e)
        main.removeCallbacks(ask)
        main.postDelayed(ask, 60)
    }

    /** It has left the screen. */
    fun forget(e: Entry) { waiting.remove(key(e)) }

    private fun askForPictures() {
        while (running < 3 && waiting.isNotEmpty()) {
            val some = waiting.entries.take(6).map { it.key to it.value }
            for ((k, _) in some) waiting.remove(k)
            running++
            fetchPictures(some, 256) { found ->
                running--
                for ((k, b) in found) { pictures[k] = b; order += k }
                while (order.size > 500) pictures.remove(order.removeFirst())
                askForPictures()
            }
        }
    }

    fun look(e: Entry) {
        val k = key(e)
        if (k in large) return
        fetchPictures(listOf(k to full(e)), 1600) { found ->
            if (large.size > 6) large.clear()
            large[k] = found[k]
        }
    }

    /** [done] gets nothing for a picture that could not be asked for, so that it can be tried again. */
    private fun fetchPictures(some: List<Pair<String, String>>, size: Int, done: (Map<String, ImageBitmap?>) -> Unit) {
        remote.ask(device, JSONObject().put("what", "pictures").put("size", size)
            .put("paths", JSONArray(some.map { it.second }))) { a ->
            val all = a.optJSONObject("pictures")
            if (all == null) done(if (size > 256) some.associate { it.first to null } else emptyMap())
            else if (!decoding.isShutdown) decoding.execute {
                val found = some.associate { (k, p) -> k to decode(all.optString(p)) }
                main.post { done(found) }
            }
        }
    }

    private fun decode(s: String): ImageBitmap? = if (s.isEmpty()) null else try {
        val source = ImageDecoder.createSource(ByteBuffer.wrap(Base64.getDecoder().decode(s)))
        ImageDecoder.decodeBitmap(source) { d, _, _ -> d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE }
            .also(Bitmap::prepareToDraw).asImageBitmap()
    } catch (e: Exception) { null }

    init { go("") } // last, when everything above exists
}

fun count(n: Int, one: String = "item") = "$n $one${if (n == 1) "" else "s"}"
