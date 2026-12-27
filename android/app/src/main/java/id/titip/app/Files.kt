package id.titip.app

import android.content.ContentValues
import android.content.Context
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
import java.util.concurrent.Callable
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
        var announced = false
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
            if (size > MAX_FILE) throw Refused("Larger than 200 MB")
            report(t)
            val key = randomBytes(32)
            call("POST", t.id, JSONObject().put("to", JSONArray(to)).put("size", size).toString().toByteArray())
            announced = true
            input.use {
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
            }
            val message = JSONObject().put("kind", "file").put("file", t.id).put("name", t.name)
                .put("size", size).put("key", key.toB64Url())
            main.post { if (!stopped) announce(message, to) }
            report(t.copy(done = size, finished = true))
        } catch (e: Exception) {
            if (announced && !stopped) delete(t.id)
            report(t.copy(error = e.message ?: e.javaClass.simpleName))
        } finally {
            opened()
            copy?.delete()
        }
    }

    private fun copyLimited(from: InputStream, to: java.io.OutputStream): Long {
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

    /** Saves a file in Downloads. [failed] is called if it should be tried again later. */
    fun receive(message: JSONObject, failed: () -> Unit) {
        val id = message.getString("file")
        if (!id.matches(Regex("[0-9a-f]{32}"))) return
        val key = key32(message.getString("key"))
        val size = message.getLong("size")
        var t = Transfer(id, safeName(message.getString("name")), true, size)
        report(t)
        run {
            val files = context.contentResolver
            var uri: Uri? = null
            try {
                if (size !in 0..MAX_FILE) throw Refused("Larger than 200 MB")
                val type = MimeTypeMap.getSingleton()
                    .getMimeTypeFromExtension(t.name.substringAfterLast('.', "").lowercase())
                uri = files.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, ContentValues().apply {
                    put(MediaStore.Downloads.DISPLAY_NAME, t.name)
                    put(MediaStore.Downloads.MIME_TYPE, type ?: "application/octet-stream")
                    put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
                    put(MediaStore.Downloads.IS_PENDING, 1) // hidden until it is complete
                }) ?: throw IOException("Cannot save to Downloads")
                files.openOutputStream(uri)!!.use { out ->
                    for (group in (0 until chunkCount(size)).chunked(PARALLEL)) {
                        together(group.map { n -> { Crypto.openBytes(key, aad(id, n), call("GET", "$id/$n")) } })
                            .forEach { out.write(it); t = t.copy(done = t.done + it.size) }
                        report(t)
                    }
                }
                if (t.done != size) throw Refused("The file is incomplete")
                files.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
                report(t.copy(finished = true, uri = uri))
            } catch (e: Exception) {
                uri?.let { files.delete(it, null, null) }
                report(t.copy(error = e.message ?: e.javaClass.simpleName))
                if (e !is Gone) main.post(failed)
                return@run
            }
            delete(id) // tells the relay that this phone has it
        }
    }
}
