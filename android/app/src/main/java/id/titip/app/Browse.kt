package id.titip.app

import android.content.Context
import android.graphics.Bitmap
import android.media.MediaScannerConnection
import android.media.ThumbnailUtils
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.util.Size
import android.webkit.MimeTypeMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.nio.file.Files.readAttributes
import java.nio.file.StandardCopyOption.COPY_ATTRIBUTES
import java.nio.file.attribute.BasicFileAttributes
import java.util.Base64
import java.util.concurrent.Executors

private const val PAGE = 1000
private const val NEWS_MS = 2000L
private const val MAX_PREVIEW = 600_000 // bytes; with its encoding it must fit in one message
private const val MAX_AGE_MS = 120_000L
private const val KEEP_DELETED_MS = 7L * 24 * 3600 * 1000
private const val TRASH = ".Titip Trash"
private val PLACES = listOf("Camera" to "DCIM/Camera", "Screenshots" to "DCIM/Screenshots",
    "Screenshots" to "Pictures/Screenshots", "Downloads" to "Download", "Documents" to "Documents")

/** The file or folder at a path inside [root]. Throws if the path leads out of it. */
fun inside(root: File, path: String): File {
    val base = root.canonicalFile
    val f = File(base, path).canonicalFile
    if (f != base && !f.path.startsWith(base.path + File.separator)) throw IOException("Not in the phone's storage")
    return f
}

/** Changes to the files below [root]. Nothing that exists is ever replaced. */
class Storage(private val root: File, private val now: () -> Long = System::currentTimeMillis) {
    private val base = root.canonicalFile
    private val trash = File(base, TRASH)

    /** Something the user may change: not the storage itself, nor what belongs to Android or the trash. */
    private fun item(path: String): File {
        val f = inside(base, path)
        val top = f.relativeTo(base).path.substringBefore(File.separatorChar)
        if (top.isEmpty() || top.equals("Android", true) || top.equals(TRASH, true)) {
            throw IOException("This folder is managed by Android")
        }
        if (!f.exists()) throw IOException("${f.name} does not exist any more")
        return f
    }

    private fun folder(path: String): File {
        val f = if (inside(base, path) == base) base else item(path)
        if (!f.isDirectory) throw IOException("This folder does not exist any more")
        return f
    }

    private fun newName(s: String): String {
        val name = s.trim()
        if (name.isEmpty()) throw IOException("Enter a name")
        if (name.startsWith(".")) throw IOException("A name that starts with a dot would hide it")
        if (name.any { it.isISOControl() || it in "/\\:*?\"<>|" }) throw IOException("A name cannot contain / \\ : * ? \" < > |")
        if (name.toByteArray().size > 240) throw IOException("This name is too long")
        return name
    }

    private fun free(folder: File, name: String, isDir: Boolean): File {
        val dot = if (isDir) name.length else name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
        return generateSequence(1) { it + 1 }
            .map { File(folder, if (it == 1) name else "${name.take(dot)} ($it)${name.drop(dot)}") }
            .first { !it.exists() }
    }

    private fun move(from: File, to: File) {
        to.parentFile?.mkdirs()
        if (!from.renameTo(to)) throw IOException("Cannot move ${from.name}")
    }

    fun makeFolder(parent: String, name: String): File {
        val f = File(folder(parent), newName(name))
        if (f.exists()) throw IOException("${f.name} already exists")
        if (!f.mkdir()) throw IOException("Cannot make a folder here")
        return f
    }

    fun rename(path: String, name: String): File {
        val f = item(path)
        val to = File(f.parentFile, newName(name))
        // The storage ignores case, so a name that differs only in case is the file itself.
        if (to.exists() && !to.name.equals(f.name, true)) throw IOException("${to.name} already exists")
        if (to.name != f.name) move(f, to)
        return to
    }

    private fun into(f: File, folder: File) {
        if (folder == f || folder.path.startsWith(f.path + File.separator)) {
            throw IOException("${f.name} cannot be put inside itself")
        }
    }

    fun move(path: String, folder: String): File {
        val (f, dir) = item(path) to folder(folder)
        into(f, dir)
        if (f.parentFile == dir) return f
        return free(dir, f.name, f.isDirectory).also { move(f, it) }
    }

    fun copy(path: String, folder: String): File {
        val (f, dir) = item(path) to folder(folder)
        into(f, dir)
        val to = free(dir, f.name, f.isDirectory)
        try {
            for (x in f.walkTopDown()) {
                val y = if (x == f) to else File(to, x.relativeTo(f).path)
                if (x.isDirectory) y.mkdir() else java.nio.file.Files.copy(x.toPath(), y.toPath(), COPY_ATTRIBUTES)
            }
        } catch (e: Exception) {
            to.deleteRecursively()
            throw IOException("Cannot copy ${f.name}: ${e.message}")
        }
        return to
    }

    /** Names one deletion, so that it can be undone. */
    fun newBatch(): String {
        purge()
        return now().toString()
    }

    fun delete(path: String, batch: String) {
        val f = item(path)
        move(f, File(File(trash, batch), f.relativeTo(base).path))
    }

    fun restore(path: String, batch: String): File {
        if (!batch.matches(Regex("[0-9]{1,16}"))) throw IOException("Nothing to undo")
        val kept = File(trash, batch)
        val f = inside(kept, path)
        if (f == kept.canonicalFile || !f.exists()) throw IOException("${f.name} is no longer in the trash")
        val to = File(base, f.relativeTo(kept.canonicalFile).path)
        return free(to.parentFile!!, to.name, f.isDirectory).also { move(f, it) }
    }

    fun trashSize() = trash.walkTopDown().filter { it.isFile }.sumOf { it.length() }

    fun emptyTrash() { trash.deleteRecursively() }

    /** Forgets what was deleted a week ago. */
    fun purge() {
        for (f in trash.listFiles().orEmpty()) {
            val at = f.name.toLongOrNull() ?: continue
            if (now() - at > KEEP_DELETED_MS || f.walkTopDown().none { it.isFile }) f.deleteRecursively()
        }
    }
}

/** Answers devices that may see this phone's files. PROTOCOL.md describes the messages. */
class Browse(
    private val context: Context,
    private val files: Files,
    private val allowed: (String) -> Boolean,
    private val readonly: (String) -> Boolean,
    private val tell: (String, JSONObject) -> Unit, // on the main thread
    private val announce: (JSONObject, List<String>) -> Unit,
) {
    private class Asked(val by: String, var done: Long = 0, var direct: Boolean? = null)

    private val main = Handler(Looper.getMainLooper())
    private val lists = Executors.newSingleThreadExecutor()
    private val changes = Executors.newSingleThreadExecutor()
    private val pictures = Executors.newFixedThreadPool(4)
    private val asked = mutableMapOf<String, Asked>()
    private val working = mutableMapOf<String, String>() // questions, and who asked
    private val changed = ArrayDeque<String>() // changes that must not be made twice
    @Volatile private var newestList = ""
    private val news = object : Runnable {
        override fun run() {
            // Also sent without progress: what waits for its turn must not look lost.
            for ((by, list) in asked.entries.groupBy { it.value.by }) {
                tell(by, JSONObject().put("kind", "progress")
                    .put("files", JSONObject(list.associate { it.key to it.value.done }))
                    .put("lan", JSONObject(list.filter { it.value.direct != null }.associate { it.key to it.value.direct })))
            }
            for ((req, by) in working) tell(by, answer(req, false))
            if (asked.isNotEmpty() || working.isNotEmpty()) main.postDelayed(this, NEWS_MS)
        }
    }

    private val root: File get() = Environment.getExternalStorageDirectory()
    private val storage by lazy { Storage(root) }

    fun stop() {
        main.removeCallbacks(news)
        asked.clear()
        working.clear()
        newestList = ""
        for (e in listOf(lists, changes, pictures)) e.shutdownNow()
    }

    private fun follow() {
        main.removeCallbacks(news)
        main.postDelayed(news, NEWS_MS)
    }

    /** Where a device wants a file to be saved, or null for Downloads. */
    fun folder(from: String, path: String?): File? {
        if (path == null || refusal(from) != null || readonly(from)) return null
        return try { inside(root, path).takeIf { it.isDirectory } } catch (e: IOException) { null }
    }

    private fun refusal(from: String) = when {
        !allowed(from) -> "This device may not see the phone's files yet. Open Titip on the phone, and turn on Browse files in the settings of this device."
        !Environment.isExternalStorageManager() -> "Titip needs the All files access permission. Open Titip on the phone and turn on Browse files again."
        else -> null
    }

    private fun answer(req: String, done: Boolean, a: JSONObject = JSONObject()) =
        JSONObject().put("kind", "answer").put("req", req).put("done", done).put("answer", a)

    fun receive(from: String, m: JSONObject) {
        if (m.getString("kind") == "fetch") return fetch(from, m)
        val req = m.getString("req")
        val ask = m.getJSONObject("ask")
        val what = ask.getString("what")
        fun error(s: String) = tell(from, answer(req, true, JSONObject().put("error", s)))
        refusal(from)?.let { return error(it) }
        if (what == "change") {
            if (readonly(from)) return error("This device may only look at these files")
            // The relay could deliver a message again, and deleting twice can hit a newer file.
            if (req in changed) return
            if (Math.abs(System.currentTimeMillis() - m.getLong("ts")) > MAX_AGE_MS) {
                return tell(from, answer(req, true, JSONObject().put("now", System.currentTimeMillis())
                    .put("error", "Nothing was changed, because the clocks of the two devices differ.")))
            }
            changed.addLast(req)
            if (changed.size > 1000) changed.removeFirst()
        }
        if (what == "list") newestList = req
        val only = readonly(from)
        working[req] = from
        follow()
        val worker = when (what) { "change" -> changes; "pictures" -> pictures; else -> lists }
        worker.execute {
            val a = try {
                when (what) {
                    "list" -> list(req, ask).put("readonly", only).apply { if (only) put("trash", 0) }
                    "tree" -> tree(ask)
                    "pictures" -> pictures(ask)
                    "change" -> change(ask)
                    else -> throw IOException("Update Titip on the phone")
                }
            } catch (e: Exception) {
                JSONObject().put("error", e.message ?: "Cannot do this")
            }
            main.post { if (working.remove(req) != null) tell(from, answer(req, true, a)) }
        }
    }

    private class Found(val name: String, a: BasicFileAttributes) {
        val dir = a.isDirectory
        val size = if (dir) 0 else a.size()
        val time = a.lastModifiedTime().toMillis()
    }

    private fun entry(f: File, name: String) = try {
        Found(name, readAttributes(f.toPath(), BasicFileAttributes::class.java))
    } catch (e: IOException) { null } // deleted in the meantime

    private fun list(req: String, m: JSONObject): JSONObject {
        val dir = inside(root, m.getString("path"))
        if (!dir.isDirectory) throw IOException("This folder does not exist any more")
        val find = m.optString("find").trim()
        val shown = if (find.isEmpty()) {
            (dir.listFiles() ?: throw IOException("Android does not let apps open this folder"))
                .filter { !it.name.startsWith(".") }.mapNotNull { entry(it, it.name) }
        } else {
            // A newer question ends the search.
            dir.walkTopDown().onEnter { it == dir || !it.name.startsWith(".") }
                .takeWhile { newestList == req }
                .filter { it != dir && !it.name.startsWith(".") && it.name.contains(find, true) }
                .mapNotNull { entry(it, it.relativeTo(dir).path) }.toList()
        }
        val byName = compareBy(String.CASE_INSENSITIVE_ORDER, Found::name)
        var order = when (m.optString("sort")) {
            "time" -> compareByDescending(Found::time).then(byName)
            "size" -> compareByDescending(Found::size).then(byName)
            else -> byName
        }
        if (m.optBoolean("reverse")) order = order.reversed()
        val sorted = shown.sortedWith(compareByDescending(Found::dir).then(order))
        val start = m.optInt("from").coerceIn(0, sorted.size)
        return JSONObject().put("total", sorted.size)
            .put("entries", JSONArray(sorted.drop(start).take(PAGE).map {
                JSONObject().put("name", it.name).put("dir", it.dir).put("size", it.size).put("time", maxOf(0, it.time))
            }))
            .put("places", JSONArray(PLACES.filter { File(root, it.second).isDirectory }
                .map { JSONArray(listOf(it.first, it.second)) }))
            .put("trash", storage.trashSize())
    }

    private var tree = "" to emptyList<JSONArray>()

    /** Everything in a folder, for downloading it: path, size (-1 for a folder) and time. */
    private fun tree(m: JSONObject): JSONObject {
        val path = m.getString("path")
        val start = m.optInt("from")
        if (start == 0 || tree.first != path) {
            val dir = inside(root, path)
            if (!dir.isDirectory) throw IOException("This folder does not exist any more")
            tree = path to dir.walkTopDown().onEnter { it == dir || !it.name.startsWith(".") }
                .filter { it != dir && !it.name.startsWith(".") }
                .mapNotNull { f -> entry(f, f.relativeTo(dir).path) }
                .map { JSONArray(listOf(it.name, if (it.dir) -1 else it.size, maxOf(0, it.time))) }.toList()
        }
        val all = tree.second
        val page = JSONArray()
        var length = 0 // the answer must fit in one message
        for (i in start until all.size) {
            length += all[i].toString().toByteArray().size
            if (length > 400_000) break
            page.put(all[i])
        }
        return JSONObject().put("total", all.size).put("files", page)
    }

    private fun pictures(m: JSONObject): JSONObject {
        val size = m.getInt("size").coerceIn(64, 1600)
        val paths = m.getJSONArray("paths")
        val out = JSONObject()
        for (i in 0 until minOf(paths.length(), 12)) {
            val path = paths.getString(i)
            try {
                out.put(path, Base64.getEncoder().encodeToString(picture(inside(root, path), size)))
            } catch (e: Exception) { // damaged, or not a picture after all
                out.put(path, "")
            }
        }
        return JSONObject().put("pictures", out)
    }

    private fun picture(f: File, size: Int): ByteArray {
        val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(f.extension.lowercase()).orEmpty()
        val s = Size(size, size)
        val b = when (type.substringBefore('/')) {
            "image" -> ThumbnailUtils.createImageThumbnail(f, s, null)
            "video" -> ThumbnailUtils.createVideoThumbnail(f, s, null)
            "audio" -> ThumbnailUtils.createAudioThumbnail(f, s, null)
            else -> throw IOException("not a picture")
        }
        try {
            for (quality in listOf(78, 55, 30)) {
                val out = ByteArrayOutputStream()
                b.compress(Bitmap.CompressFormat.JPEG, quality, out)
                if (out.size() <= MAX_PREVIEW) return out.toByteArray()
            }
            throw IOException("too large")
        } finally {
            b.recycle()
        }
    }

    private fun change(m: JSONObject): JSONObject {
        val op = m.getString("op")
        val list = m.optJSONArray("paths") ?: JSONArray()
        val paths = List(list.length()) { list.getString(it) }
        val to = m.optString("to")
        val out = JSONObject()
        val made = mutableListOf<File>()
        var done = 0
        try {
            when (op) {
                "folder" -> made += storage.makeFolder(to, m.getString("name"))
                "rename" -> made += storage.rename(paths.single(), m.getString("name"))
                "empty" -> storage.emptyTrash()
                "delete" -> {
                    val batch = storage.newBatch()
                    out.put("undo", batch)
                    for (p in paths) { storage.delete(p, batch); done++ }
                }
                "move" -> for (p in paths) { made += storage.move(p, to); done++ }
                "copy" -> for (p in paths) { made += storage.copy(p, to); done++ }
                "restore" -> for (p in paths) { made += storage.restore(p, to); done++ }
                else -> throw IOException("Update Titip on the phone")
            }
        } catch (e: IOException) {
            // What was already done stays, and can still be undone.
            out.put("problem", e.message)
        }
        // Tells Gallery and other apps. Android itself notices files that are gone.
        val scan = made.asSequence().flatMap { it.walkTopDown() }.filter { it.isFile }.take(5000).map { it.path }.toList()
        if (scan.isNotEmpty()) MediaScannerConnection.scanFile(context, scan.toTypedArray(), null, null)
        return out.put("done", done).put("name", made.firstOrNull()?.name)
    }

    /** The parts that can still be read as they were listed. */
    private fun parts(dir: File, items: JSONArray): List<Files.Part> = (0 until items.length()).mapNotNull { i ->
        val a = items.getJSONArray(i)
        val f = inside(dir, a.getString(0))
        val (size, offset, length) = listOf(a.getLong(1), a.getLong(2), a.getLong(3))
        if (f.isFile && f.canRead() && f.length() == size && offset >= 0 && length in 0..size - offset) {
            Files.Part(i, f, offset, length)
        } else null
    }

    private fun fetch(from: String, m: JSONObject) {
        val id = m.getString("file")
        val path = m.getString("path")
        if (!id.matches(Regex("[0-9a-f]{32}")) || id in asked) return
        val error = refusal(from) ?: try {
            val f = inside(root, path)
            val items = m.optJSONArray("items")
            if (items != null) {
                val name = if (items.length() > 0 && items.getJSONArray(0).getLong(3) < items.getJSONArray(0).getLong(1))
                    items.getJSONArray(0).getString(0).substringAfterLast('/') else f.name
                asked[id] = Asked(from)
                files.sendBundle(name, parts(f, items), id, listOf(from), announce)
                return follow()
            }
            if (f.isFile) {
                asked[id] = Asked(from)
                files.send(f, id, listOf(from), announce)
                return follow()
            }
            "This file does not exist any more"
        } catch (e: IOException) {
            e.message
        }
        refuse(from, id, error)
    }

    private fun refuse(to: String, id: String, error: String?) =
        tell(to, JSONObject().put("kind", "refused").put("file", id).put("error", error ?: "Cannot read this file"))

    fun transferChanged(t: Transfer) {
        val a = asked[t.id] ?: return
        a.done = t.done
        a.direct = t.direct
        if (t.error != null) refuse(a.by, t.id, t.error)
        if (t.error != null || t.finished) asked.remove(t.id)
    }
}
