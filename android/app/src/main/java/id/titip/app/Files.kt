package id.titip.app

import android.content.ContentValues
import android.content.Context
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Log
import android.webkit.MimeTypeMap
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.io.SequenceInputStream
import java.nio.ByteBuffer
import java.util.Enumeration
import java.util.concurrent.Callable
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

const val CHUNK = 1024 * 1024
const val MAX_FILE = 200L * CHUNK
private const val PARALLEL = 3
private const val TRIES = 9

data class Transfer(
    val id: String,
    val name: String,
    val incoming: Boolean,
    val size: Long,
    val done: Long = 0,
    val finished: Boolean = false,
    val error: String? = null,
    val uri: Uri? = null, // of a received file
    val folder: String = "Downloads", // where it was saved
    val bundle: Boolean = false, // one of many parts of a folder
)

/** The file is no longer on the relay: expired, or removed by its sender. */
class Gone : IOException("The file is no longer available")
class Refused(why: String) : IOException(why)

fun chunkCount(size: Long) = maxOf(1, ((size + CHUNK - 1) / CHUNK).toInt())
private fun aad(file: String, n: Int) = "v2|file|$file|$n"

/** The last part of the name, without anything that could leave the folder or hide the file. */
fun safeName(name: String): String {
    val last = name.substringAfterLast('/').substringAfterLast('\\')
    val clean = last.map { if (it.isISOControl() || it in "<>:\"|?*") '_' else it }.joinToString("")
        .trim().trimStart('.').trimEnd('.')
    val ext = clean.substringAfterLast('.', "").takeIf { it.length in 1..16 }?.let { ".$it" }.orEmpty()
    val stem = clean.removeSuffix(ext).take(80).ifEmpty { "file" }
    return stem + ext
}

/** Encrypted file transfer through the relay. PROTOCOL.md describes the format. */
class Files(
    private val context: Context,
    private val group: Group,
    private val onChange: (Transfer) -> Unit, // on the main thread
) {
    private val main = Handler(Looper.getMainLooper())
    private val jobs = Executors.newFixedThreadPool(2)
    private val parts = Executors.newFixedThreadPool(PARALLEL * 2)
    private val http = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS).callTimeout(2, TimeUnit.MINUTES).build()
    @Volatile private var stopped = false

    fun stop() {
        stopped = true
        jobs.shutdownNow()
        parts.shutdownNow()
        Thread { http.dispatcher.cancelAll(); http.connectionPool.evictAll() }.start()
    }

    private fun report(t: Transfer) = main.post { if (!stopped) onChange(t) }

    /** Keeps the processor on while a transfer runs with the screen off. */
    private fun run(job: () -> Unit) = jobs.execute {
        val lock = context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "titip:file")
        lock.acquire(30 * 60_000L)
        try { job() } finally { if (lock.isHeld) lock.release() }
    }

    /** Repeats a request while the network or the relay has a problem. */
    private fun call(method: String, path: String, body: ByteArray? = null): ByteArray {
        val req = Request.Builder()
            .url("${group.relay}/v1/rooms/${group.room}/files/$path?device=${group.device}")
            .header("Authorization", "Bearer ${group.token}")
            .method(method, body?.toRequestBody()).build()
        var attempt = 0
        while (true) {
            val error = try {
                http.newCall(req).execute().use { r ->
                    when {
                        r.isSuccessful -> return r.body.bytes()
                        r.code == 404 -> throw Gone()
                        r.code in 400..499 || r.code == 507 -> throw Refused(r.body.string())
                        else -> IOException("The relay answered ${r.code}")
                    }
                }
            } catch (e: Gone) { throw e } catch (e: Refused) { throw e } catch (e: IOException) { e }
            if (stopped || ++attempt >= TRIES) throw error
            Thread.sleep(minOf(500L shl attempt, 15_000L))
        }
    }

    /** The relay also deletes files by itself after a day, so a failure does not matter. */
    private fun delete(id: String) {
        try { call("DELETE", id) } catch (e: Exception) { Log.i("Titip", "cannot delete a file: $e") }
    }

    /** Runs a few requests at once and returns their results in order. */
    private fun <T> together(jobs: List<() -> T>): List<T> {
        val running = jobs.map { parts.submit(Callable { it() }) }
        try {
            return running.map { it.get() }
        } catch (e: ExecutionException) {
            running.forEach { it.cancel(true) }
            throw e.cause ?: e
        }
    }

    /**
     * Sends a shared file. [opened] is called once the file is open: until then, the activity that
     * received it must stay, because the permission to read it ends with the activity.
     */
    fun send(uri: Uri, to: List<String>, opened: () -> Unit, announce: (JSONObject, List<String>) -> Unit) = run {
        var t = Transfer(randomBytes(16).toHex(), "file", false, 0)
        var copy: File? = null
        var openedDone = false
        fun opened() { if (!openedDone) { openedDone = true; main.post(opened) } }
        try {
            // Never read this app's own files for another app.
            require(uri.scheme == "content" && uri.authority?.startsWith(context.packageName) != true) {
                "This cannot be sent"
            }
            var size = -1L
            context.contentResolver.query(uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use {
                if (it.moveToFirst()) {
                    t = t.copy(name = it.getString(0) ?: "file")
                    if (!it.isNull(1)) size = it.getLong(1)
                }
            }
            var input: InputStream = context.contentResolver.openInputStream(uri) ?: throw IOException("Cannot read it")
            if (size < 0) { // some apps do not tell the size
                copy = File.createTempFile("send", null, context.cacheDir)
                size = input.use { i -> copy.outputStream().use { copyLimited(i, it) } }
                input = copy.inputStream()
            }
            opened()
            t = t.copy(size = size)
            upload(t, input, to, announce)
        } catch (e: Exception) {
            report(t.copy(error = e.message ?: e.javaClass.simpleName))
        } finally {
            opened()
            copy?.delete()
        }
    }

    /** Sends a file that a computer asked for, under the id it chose. */
    fun send(file: File, id: String, to: List<String>, announce: (JSONObject, List<String>) -> Unit) = run {
        val t = Transfer(id, file.name, false, file.length())
        try {
            upload(t, file.inputStream(), to, announce)
        } catch (e: Exception) {
            report(t.copy(error = e.message ?: e.javaClass.simpleName))
        }
    }

    /** A part of a file, and its place in the question. */
    class Part(val item: Int, val file: File, val offset: Long, val length: Long)

    /** Sends parts of several files as one, each after its number. */
    fun sendBundle(name: String, parts: List<Part>, id: String, to: List<String>,
                   announce: (JSONObject, List<String>) -> Unit) = run {
        val t = Transfer(id, name, false, parts.sumOf { 4 + it.length }, bundle = true)
        try {
            val streams = parts.asSequence().flatMap { p -> // opened one after the other
                sequenceOf(ByteBuffer.allocate(4).putInt(p.item).array().inputStream(), PartStream(p))
            }.iterator()
            upload(t, SequenceInputStream(object : Enumeration<InputStream> {
                override fun hasMoreElements() = streams.hasNext()
                override fun nextElement() = streams.next()
            }), to, announce)
        } catch (e: Exception) {
            report(t.copy(error = e.message ?: e.javaClass.simpleName))
        }
    }

    private class PartStream(p: Part) : InputStream() {
        private val file = p.file.inputStream().apply { channel.position(p.offset) }
        private var left = p.length
        override fun read(): Int = ByteArray(1).let { if (read(it, 0, 1) < 0) -1 else it[0].toInt() and 255 }
        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (left == 0L) return -1
            val n = file.read(b, off, minOf(len.toLong(), left).toInt())
            if (n > 0) left -= n
            return n
        }
        override fun close() = file.close()
    }

    private fun upload(start: Transfer, input: InputStream, to: List<String>,
                       announce: (JSONObject, List<String>) -> Unit) = input.use {
        var t = start
        val size = t.size
        if (size > MAX_FILE) throw Refused("Larger than 200 MB")
        report(t)
        val key = randomBytes(32)
        call("POST", t.id, JSONObject().put("to", JSONArray(to)).put("size", size).toString().toByteArray())
        try {
            for (group in (0 until chunkCount(size)).chunked(PARALLEL)) {
                // Read in order, upload side by side.
                val data = group.map { n ->
                    val want = minOf(CHUNK.toLong(), size - n.toLong() * CHUNK).toInt()
                    n to it.readNBytes(want).also { d -> if (d.size != want) throw IOException("The file changed") }
                }
                together(data.map { (n, d) -> { call("PUT", "${t.id}/$n", Crypto.sealBytes(key, aad(t.id, n), d)) } })
                t = t.copy(done = t.done + data.sumOf { (_, d) -> d.size })
                report(t)
            }
            if (it.read() != -1) throw IOException("The file changed")
        } catch (e: Exception) {
            if (!stopped) delete(t.id)
            throw e
        }
        val message = JSONObject().put("kind", "file").put("file", t.id).put("name", t.name)
            .put("size", size).put("key", key.toB64Url())
        if (t.bundle) message.put("bundle", true)
        main.post { if (!stopped) announce(message, to) }
        report(t.copy(done = size, finished = true))
    }

    private fun copyLimited(from: InputStream, to: OutputStream): Long {
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val n = from.read(buffer)
            if (n < 0) return total
            total += n
            if (total > MAX_FILE) throw Refused("Larger than 200 MB")
            to.write(buffer, 0, n)
        }
    }

    /**
     * Saves a file in [folder], or in Downloads if that is null.
     * [failed] is called if it should be tried again later.
     */
    fun receive(message: JSONObject, folder: File?, failed: () -> Unit) {
        val id = message.getString("file")
        if (!id.matches(Regex("[0-9a-f]{32}"))) return
        val key = key32(message.getString("key"))
        var t = Transfer(id, safeName(message.getString("name")), true, message.getLong("size"),
            folder = folder?.name ?: "Downloads")
        report(t)
        fun download(out: OutputStream) = out.use {
            for (group in (0 until chunkCount(t.size)).chunked(PARALLEL)) {
                together(group.map { n -> { Crypto.openBytes(key, aad(id, n), call("GET", "$id/$n")) } })
                    .forEach { d -> it.write(d); t = t.copy(done = t.done + d.size) }
                report(t)
            }
            if (t.done != t.size) throw Refused("The file is incomplete")
        }
        run {
            try {
                if (t.size !in 0..MAX_FILE) throw Refused("Larger than 200 MB")
                val uri = if (folder != null) saveIn(folder, t, ::download) else saveInDownloads(t, ::download)
                report(t.copy(finished = true, uri = uri))
            } catch (e: Exception) {
                report(t.copy(error = e.message ?: e.javaClass.simpleName))
                if (e !is Gone) main.post(failed)
                return@run
            }
            delete(id) // tells the relay that this phone has it
        }
    }

    private fun mimeType(name: String) = MimeTypeMap.getSingleton()
        .getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())

    private fun saveInDownloads(t: Transfer, download: (OutputStream) -> Unit): Uri {
        val store = context.contentResolver
        val uri = store.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, t.name)
            put(MediaStore.Downloads.MIME_TYPE, mimeType(t.name) ?: "application/octet-stream")
            put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
            put(MediaStore.Downloads.IS_PENDING, 1) // hidden until it is complete
        }) ?: throw IOException("Cannot save to Downloads")
        try {
            download(store.openOutputStream(uri) ?: throw IOException("Cannot save to Downloads"))
            store.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
            return uri
        } catch (e: Exception) {
            store.delete(uri, null, null)
            throw e
        }
    }

    private fun saveIn(folder: File, t: Transfer, download: (OutputStream) -> Unit): Uri? {
        val part = File(folder, ".${t.id}.titip")
        try {
            download(part.outputStream())
            val to = freeName(folder, t.name)
            if (!part.renameTo(to)) throw IOException("Cannot save in ${folder.name}")
            // Makes it show up in Gallery and other apps, and gives other apps a way to open it.
            var uri: Uri? = null
            val scanned = CountDownLatch(1)
            MediaScannerConnection.scanFile(context, arrayOf(to.path), null) { _, u -> uri = u; scanned.countDown() }
            scanned.await(5, TimeUnit.SECONDS)
            return uri
        } finally {
            part.delete() // does nothing after the rename
        }
    }
}

/** Reserves a name that is not taken yet, because an existing file must never be replaced. */
fun freeName(folder: File, name: String): File {
    val dot = name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
    for (i in 1..999) {
        val f = File(folder, if (i == 1) name else "${name.take(dot)} ($i)${name.drop(dot)}")
        if (f.createNewFile()) return f
    }
    throw IOException("Too many files are called $name")
}
