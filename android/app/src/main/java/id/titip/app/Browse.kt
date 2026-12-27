package id.titip.app

import android.os.Environment
import android.os.Handler
import android.os.Looper
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.util.concurrent.Executors

private const val PAGE = 1000
private const val NEWS_MS = 2000L
private val PLACES = listOf("Camera" to "DCIM/Camera", "Screenshots" to "DCIM/Screenshots",
    "Screenshots" to "Pictures/Screenshots", "Downloads" to "Download", "Documents" to "Documents")

/** The file or folder at a path inside [root]. Throws if the path leads out of it. */
fun inside(root: File, path: String): File {
    val base = root.canonicalFile
    val f = File(base, path).canonicalFile
    if (f != base && !f.path.startsWith(base.path + File.separator)) throw IOException("Not in the phone's storage")
    return f
}

/** Answers computers that may see this phone's files. PROTOCOL.md describes the messages. */
class Browse(
    private val files: Files,
    private val allowed: (String) -> Boolean,
    private val tell: (String, JSONObject) -> Unit, // on the main thread
    private val announce: (JSONObject, List<String>) -> Unit,
) {
    private class Asked(val by: String, var done: Long = 0)

    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor()
    private val asked = mutableMapOf<String, Asked>()
    private val news = object : Runnable {
        override fun run() {
            // Also sent without progress: files that wait for their turn must not look lost.
            for ((by, list) in asked.entries.groupBy { it.value.by }) {
                tell(by, JSONObject().put("kind", "progress")
                    .put("files", JSONObject(list.associate { it.key to it.value.done })))
            }
            if (asked.isNotEmpty()) main.postDelayed(this, NEWS_MS)
        }
    }

    fun stop() {
        main.removeCallbacks(news)
        asked.clear()
        worker.shutdownNow()
    }

    /** Where a computer wants a file to be saved, or null for Downloads. */
    fun folder(from: String, path: String?): File? {
        if (path == null || refusal(from) != null) return null
        return try { inside(root, path).takeIf { it.isDirectory } } catch (e: IOException) { null }
    }

    private val root: File get() = Environment.getExternalStorageDirectory()

    private fun refusal(from: String) = when {
        !allowed(from) -> "This computer may not see the phone's files yet. Open Titip on the phone and turn it on under File access."
        !Environment.isExternalStorageManager() -> "Titip needs the All files access permission. Open Titip on the phone and turn on File access again."
        else -> null
    }

    fun receive(from: String, m: JSONObject) = when (m.getString("kind")) {
        "browse" -> list(from, m)
        else -> fetch(from, m.getString("file"), m.getString("path"))
    }

    private fun list(from: String, m: JSONObject) {
        val answer = JSONObject().put("kind", "listing").put("req", m.getString("req"))
        refusal(from)?.let { return tell(from, answer.put("error", it)) }
        worker.execute {
            try {
                val dir = inside(root, m.getString("path"))
                if (!dir.isDirectory) throw IOException("This folder does not exist any more")
                val all = dir.listFiles() ?: throw IOException("Android does not let apps open this folder")
                class E(f: File) { val name = f.name; val dir = f.isDirectory; val size = f.length(); val time = f.lastModified() }
                val byName = compareBy(String.CASE_INSENSITIVE_ORDER, E::name)
                val order = if (m.optString("sort") == "time") compareByDescending(E::time).then(byName) else byName
                val shown = all.filter { !it.name.startsWith(".") }.map(::E)
                val sorted = shown.filter { it.dir }.sortedWith(byName) + shown.filter { !it.dir }.sortedWith(order)
                val start = m.optInt("from").coerceIn(0, sorted.size)
                answer.put("total", sorted.size)
                    .put("entries", JSONArray(sorted.drop(start).take(PAGE).map {
                        JSONObject().put("name", it.name).put("dir", it.dir).put("size", it.size)
                            .put("time", maxOf(0, it.time))
                    }))
                    .put("places", JSONArray(PLACES.filter { File(root, it.second).isDirectory }
                        .map { JSONArray(listOf(it.first, it.second)) }))
            } catch (e: Exception) {
                answer.put("error", e.message ?: "Cannot open this folder")
            }
            main.post { tell(from, answer) }
        }
    }

    private fun fetch(from: String, id: String, path: String) {
        if (!id.matches(Regex("[0-9a-f]{32}")) || id in asked) return
        val error = refusal(from) ?: try {
            val f = inside(root, path)
            if (f.isFile) {
                asked[id] = Asked(from)
                files.send(f, id, listOf(from), announce)
                main.removeCallbacks(news)
                main.post(news)
                return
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
        if (t.error != null) refuse(a.by, t.id, t.error)
        if (t.error != null || t.finished) asked.remove(t.id)
    }
}
