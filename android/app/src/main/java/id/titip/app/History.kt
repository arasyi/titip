package id.titip.app

import android.content.Context
import android.graphics.BitmapFactory
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.MessageDigest

/** The largest picture for the clipboard. */
const val MAX_IMAGE = 20L * CHUNK
private const val KEEP = 20
/** A picture that is still being sent may be used for this long. */
private const val UNUSED_MS = 3600_000L

/** A picture in the folder of the history. */
data class Picture(val file: String, val width: Int, val height: Int, val size: Long, val hash: String) {
    val format get() = if (file.endsWith(".png")) "image/png" else "image/jpeg"

    companion object {
        /** Reads the size of a picture, or gives nothing if it is something else. */
        fun read(f: File): Picture? {
            val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(f.path, o)
            if (o.outWidth <= 0 || o.outMimeType !in listOf("image/png", "image/jpeg") || f.length() > MAX_IMAGE) return null
            val hash = MessageDigest.getInstance("SHA-256")
            f.inputStream().use { i -> val b = ByteArray(64 * 1024); while (true) { val n = i.read(b); if (n < 0) break; hash.update(b, 0, n) } }
            return Picture(f.name, o.outWidth, o.outHeight, f.length(), hash.digest().toHex())
        }
    }
}

/** A text or a picture, and the name of the device it came from, or nothing if it was sent from here. */
data class Clip(val id: String, val at: Long, val from: String, val text: String?, val picture: Picture?) {
    fun same(o: Clip) = text == o.text && picture?.hash == o.picture?.hash
}

/** What was sent and received last. It stays on this phone. Use it on the main thread. */
class History(context: Context, on: Boolean) {
    val dir = File(context.filesDir, "clips").apply { mkdirs() }
    private val list = File(dir, "history.json")
    var on = on
        private set
    var items = emptyList<Clip>()
        private set

    /** The picture that is on the clipboard now. Other apps still have to be able to read it. */
    var current: String? = null

    init {
        if (on) try {
            if (list.exists()) items = JSONArray(list.readText()).let { a -> List(a.length()) { parse(a.getJSONObject(it)) } }
        } catch (e: Exception) { Log.w("Titip", "cannot read the history: $e") }
    }

    /** Turning it off also forgets what is there. */
    fun set(on: Boolean) {
        this.on = on
        if (!on) clear()
    }

    /** Puts something on top. What is there already moves up. */
    fun add(from: String, text: String?, picture: Picture?) {
        if (on) {
            var c = Clip(randomBytes(8).toHex(), System.currentTimeMillis(), from, text, picture)
            // Sending something on does not change where it came from.
            if (from.isEmpty()) items.find { it.same(c) }?.let { c = c.copy(from = it.from) }
            items = (listOf(c) + items.filter { !it.same(c) }).take(KEEP)
            save()
        }
        sweep(UNUSED_MS)
    }

    fun remove(id: String) {
        items.find { it.id == id }?.picture?.takeIf { it.file != current }?.let { File(dir, it.file).delete() }
        items = items.filter { it.id != id }
        save()
    }

    fun clear() {
        items = emptyList()
        save()
        sweep(0)
    }

    private fun save() { try {
        val part = File(dir, "history.tmp")
        part.writeText(JSONArray(items.map(::json)).toString())
        if (!part.renameTo(list)) Log.w("Titip", "cannot save the history")
    } catch (e: Exception) { Log.w("Titip", "cannot save the history: $e") } }

    /** Deletes pictures that nothing refers to. */
    fun sweep(age: Long) {
        val used = items.mapNotNull { it.picture?.file } + listOfNotNull(current, list.name)
        val now = System.currentTimeMillis()
        for (f in dir.listFiles().orEmpty()) {
            val old = now - f.lastModified()
            // One that is just arriving is not from the past.
            if (f.name !in used && old >= age && !(f.name.endsWith(".part") && old < UNUSED_MS)) f.delete()
        }
    }

    private fun json(c: Clip) = JSONObject().put("id", c.id).put("at", c.at).put("from", c.from).apply {
        c.text?.let { put("text", it) }
        c.picture?.let { put("picture", JSONObject().put("file", it.file).put("width", it.width).put("height", it.height)
            .put("size", it.size).put("hash", it.hash)) }
    }

    private fun parse(o: JSONObject) = Clip(o.getString("id"), o.getLong("at"), o.getString("from"),
        if (o.has("text")) o.getString("text") else null, o.optJSONObject("picture")?.let {
            Picture(it.getString("file"), it.getInt("width"), it.getInt("height"), it.getLong("size"), it.getString("hash")) })
}
