package id.titip.app

import android.content.ContentValues
import android.content.Context
import android.media.MediaScannerConnection
import android.net.Network
import android.net.Uri
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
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
import java.io.FileInputStream
import java.io.FilterInputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.io.SequenceInputStream
import java.nio.ByteBuffer
import java.util.Enumeration
import java.util.concurrent.Callable
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

const val CHUNK = 1024 * 1024
/** For the relay. Directly, a file can have any size. */
const val MAX_FILE = 200L * CHUNK
private const val PARALLEL = 3
/** On the way to the relay, which is far away, if the line is fast enough. */
private const val PARALLEL_RELAY = 8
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
    val direct: Boolean? = null, // over the local network, once that is known
    val waiting: Boolean = false, // for the other device to send it
    val clip: Boolean = false, // a picture for the clipboard, which is not shown as a file
    val job: Boolean = false, // many transfers, which can be cancelled
    val note: String? = null, // what is worth knowing about a finished one
)

/** The file is no longer on the relay: expired, or removed by its sender. */
class Gone : IOException("The file is no longer available")
/** Every recipient has confirmed the file, although its upload has not ended. */
private class Taken : IOException("Every recipient has it")
class Refused(why: String) : IOException(why)
private class Cancelled : IOException("Cancelled")

/** What a file message is about: tell the recipients, or they were told early and the upload has ended or failed. */
enum class News { TELL, ENDED, FAILED }
typealias Announce = (message: JSONObject, to: List<String>, news: News) -> Unit

/** How many chunks to have on the way. On a slow line, many at once would each take too long. */
fun nextLimit(now: Int, most: Int, tookMs: Long) = when {
    tookMs < 1500 -> minOf(now + 1, most)
    tookMs < 6000 -> now
    else -> PARALLEL
}

fun chunkCount(size: Long) = maxOf(1, ((size + CHUNK - 1) / CHUNK).toInt())
/** Proves to a computer on the same network that a request comes from this phone. */
fun lanToken(pairKey: ByteArray, method: String, path: String) =
    Crypto.kdf(pairKey, "titip/v2/lan|$method|$path").toHex()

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
    /** A sealed message that came directly. */
    private val onMessage: (from: String, JSONObject) -> Unit,
    /** A computer nearby has come or gone, or reaches the relay or not. */
    private val onLink: () -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())
    @Volatile private var stopped = false

    /** [stop] interrupts what still runs. That must not end the app, whatever it was doing. */
    private fun pool(threads: Int) = Executors.newFixedThreadPool(threads, ::thread)

    private fun thread(work: Runnable) = Thread {
        // Not with a handler for the thread: Android would still report a crash.
        try { work.run() } catch (e: Throwable) { if (stopped) Log.i("Titip", "stopped while working: $e") else throw e }
    }

    private val jobs = pool(2)
    private val large = pool(2) // take long, so the others do not wait for them
    private val pictures = pool(2) // they do not wait for files
    private val bundles = pool(2) // and files do not wait for a large folder
    private val parts = pool(PARALLEL_RELAY * 2)
    private val http = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS).callTimeout(2, TimeUnit.MINUTES).build()

    fun stop() {
        stopped = true
        jobs.shutdownNow()
        large.shutdownNow()
        parts.shutdownNow()
        pictures.shutdownNow()
        bundles.shutdownNow()
        probes.shutdownNow()
        pings.shutdownNow()
        messages.shutdownNow()
        questions.shutdownNow()
        wifi.stop()
        main.removeCallbacks(offline)
        links.values.forEach { it.stop() }
        Thread { http.dispatcher.cancelAll(); http.connectionPool.evictAll() }.start()
    }

    private fun report(t: Transfer) { if (!t.clip) main.post { if (!stopped) onChange(t) } }

    /** Keeps the processor on while a transfer runs with the screen off. */
    private fun run(on: Executor = jobs, job: () -> Unit) = on.execute {
        val lock = context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "titip:file")
        lock.acquire((if (on === large) 6 * 60 else 30) * 60_000L)
        try { job() } finally { if (lock.isHeld) lock.release() }
    }

    /** Where file requests go: the relay, or a computer on the same network, with the key shared with it. */
    private class Route(val base: String, val key: ByteArray? = null, val device: String? = null, val ways: Ways? = null,
                        /** Waits about a minute for a network that comes back, because there is no other way. */
                        val patient: Boolean = false) {
        fun patient() = Route(base, key, device, ways, true)
    }

    private val cancelled = ConcurrentHashMap.newKeySet<String>()

    /** Stops a file that is on its way out. */
    fun cancel(id: String) { cancelled.add(id) }

    private fun failed(t: Transfer, e: Exception) =
        report(t.copy(error = if (t.id in cancelled) "Cancelled" else e.message ?: e.javaClass.simpleName))

    private val relay get() = Route(group.relay)
    private val usual = Ways(http, null)
    @Volatile private var beside: Pair<Network, Ways>? = null
    private val messages = pool(4)
    private val questions = pool(4)
    private val probes = pool(4) // a computer that is away does not hold up the others
    private val pings = ThreadPoolExecutor(12, 12, 10, TimeUnit.SECONDS, LinkedBlockingQueue(), ::thread).apply { allowCoreThreadTimeOut(true) }
    private class Used(val route: Route, val at: Long)
    private val used = ConcurrentHashMap<String, Used>() // direct ways that just worked
    private val addresses = ConcurrentHashMap<String, List<String>>()
    private class Known(val route: Route?, val at: Long, val until: Long)
    private val routes = ConcurrentHashMap<String, Known>()
    private val probing = ConcurrentHashMap<String, Any>()
    private val saved = context.getSharedPreferences("titip", Context.MODE_PRIVATE)
    private val links = mutableMapOf<String, Link>()
    private var online = true
    private val offline = Runnable { online = false; links.values.forEach { it.renew() }; onLink() }
    private val wifi = Wifi(context) {
        routes.clear()
        used.clear()
        links.values.forEach { it.renew() }
    }

    init {
        // Where the computers were last time. Without internet, they cannot say it again.
        val all = JSONObject(saved.getString("near", null) ?: "{}")
        for (d in group.peers) all.optJSONArray(d.id)?.let { a -> put(d.id, List(a.length()) { a.getString(it) }) }
    }

    /** The last messages that came directly. The relay may bring them again, perhaps after a restart. */
    var cameDirectly: List<String>
        get() = saved.getString("direct", null)?.split(' ').orEmpty()
        private set(v) { saved.edit().putString("direct", v.joinToString(" ")).apply() }
    fun remember(id: String) { cameDirectly = (cameDirectly + id).takeLast(100) }
    fun forgetMessage(id: String) { if (id in cameDirectly) cameDirectly = cameDirectly - id }

    /** Whether this phone reaches the relay. A short interruption does not count. */
    fun setOnline(on: Boolean) {
        main.removeCallbacks(offline)
        if (!on) { if (online) main.postDelayed(offline, 1500) }
        else if (!online) { online = true; links.values.forEach { it.renew() }; onLink() }
    }

    /** Without internet, but with a computer nearby. */
    val isLocal get() = !online && links.values.any { it.isOpen }
    fun isLinked(device: String) = links[device]?.isOpen == true
    /** Whether a computer nearby does not reach the relay. */
    fun isCutOff(device: String) = links[device]?.computerOnline == false
    fun wake() = links.values.forEach { it.wake() }

    private fun link(device: String) = links.getOrPut(device) {
        Link(main, { found ->
            probes.execute {
                val r = direct(device, 3000, true)
                main.post {
                    val ways = r?.ways
                    if (stopped) return@post
                    if (ways == null) found(null)
                    else found { text ->
                        (if (online && links[device]?.computerOnline != false) ways.link else ways.linkOffline)
                            .newCall(request(r, "POST", "link/${randomBytes(16).toHex()}", text.toByteArray()))
                    }
                }
            }
        }, { online }, { m -> onMessage(device, m) }, onLink)
    }

    /** Brings a sealed message to a computer nearby, whatever it is about. */
    fun deliver(device: String, id: String, message: String, done: (Boolean) -> Unit) {
        if (addresses[device].isNullOrEmpty()) return done(false)
        messages.execute {
            val ok = try {
                val way = direct(device)
                way != null && way.ways!!.files.newCall(request(way, "POST", "deliver/$id", message.toByteArray())).execute().use { it.isSuccessful }
            } catch (e: IOException) {
                forget(device)
                false
            }
            main.post { if (!stopped) done(ok) }
        }
    }

    /** Where a computer says it can be reached directly. */
    fun setAddresses(device: String, urls: List<String>) {
        put(device, urls)
        saved.edit().putString("near", JSONObject(addresses.mapValues { JSONArray(it.value) }).toString()).apply()
    }

    private fun put(device: String, urls: List<String>) {
        addresses[device] = urls.filter { it.matches(Regex("http://[0-9.]+:[0-9]+")) }.take(4)
        forget(device)
        // Also lets the first answer already go directly.
        if (urls.isNotEmpty()) link(device).renew() else links.remove(device)?.let { it.stop(); onLink() }
    }

    private fun request(route: Route, method: String, path: String, body: ByteArray? = null): Request {
        val token = if (route.key == null) group.token else lanToken(route.key, method, path)
        return Request.Builder()
            .url("${route.base}/v1/rooms/${group.room}/files/$path?device=${group.device}")
            .header("Authorization", "Bearer $token")
            .method(method, body?.toRequestBody()).build()
    }

    /** The way to a computer on this network, if it answers and is the one it should be. */
    private fun direct(device: String, maxAge: Long = Long.MAX_VALUE, background: Boolean = false): Route? = synchronized(probing.getOrPut(device) { Any() }) {
        val now = SystemClock.elapsedRealtime()
        // A busy connection may answer too late, but its use shows that it works.
        used[device]?.takeIf { now - it.at < 3000 }?.let { return it.route }
        routes[device]?.takeIf { now < it.until && now - it.at <= maxAge }?.let { return it.route }
        val peer = group.peers.find { it.id == device } ?: return null
        val key = Crypto.pairKey(group.private, peer.pub)
        val net = wifi.beside
        val other = net?.let { n -> (beside?.takeIf { it.first == n } ?: (n to Ways(http, n)).also { beside = it }).second }
        // Not for the addresses of a VPN.
        val tries = addresses[device].orEmpty().filter { wifi.canBeNear(it.removePrefix("http://").substringBefore(':')) }.flatMap { a ->
            listOfNotNull(other.takeIf { !a.startsWith("http://100.") }, usual).map { Route(a, key, device, it) }
        }
        val found = best(tries.map { r -> {
            val nonce = randomBytes(16).toHex()
            r.ways!!.ping.newCall(request(r, "GET", "ping/$nonce")).execute().use {
                it.isSuccessful && it.body.string() == lanToken(key, "PONG", nonce)
            }
        } }, pings)?.let { tries[it] }
        if (found != null) used[device] = Used(found, now)
        // A search in the background finds nothing while a computer is away, and must not keep a file from trying.
        if (found != null || !background) routes[device] = Known(found, now, now + if (found != null) 30_000 else 10_000)
        found
    }

    /** A way that is known to work: it just did, or the computer holds a request of this phone. */
    private fun way(device: String): Route? = used[device]?.takeIf { SystemClock.elapsedRealtime() - it.at < 30_000 || isLinked(device) }?.route

    private fun forget(device: String) {
        used.remove(device)
        routes.remove(device)
    }

    /**
     * Sends a sealed message directly if the way there is known to work. Otherwise calls [other] at
     * once, and tries the way for the next time.
     */
    fun sendNear(device: String, id: String, message: String, other: () -> Unit) {
        val way = way(device)
        if (way == null) {
            other()
            if (!addresses[device].isNullOrEmpty()) checkNear(device) {}
            return
        }
        messages.execute {
            try {
                way.ways!!.ping.newCall(request(way, "POST", "message/$id", message.toByteArray())).execute()
                    .use { if (!it.isSuccessful) throw IOException("${it.code}") }
            } catch (e: IOException) {
                forget(device)
                main.post { if (!stopped) other() }
            }
        }
    }

    /**
     * Asks a sealed question directly if the way there is known to work. Otherwise, or if there is
     * no answer in time, calls [other]. A [quick] question is not worth waiting long for.
     */
    fun askNear(device: String, id: String, message: String, quick: Boolean, answer: (String) -> Unit, other: () -> Unit) {
        val way = way(device)
        if (way == null) {
            other()
            if (!addresses[device].isNullOrEmpty()) checkNear(device) {}
            return
        }
        questions.execute {
            try {
                val a = way.ways!!.ask.newCall(request(way, "POST", "ask/$id", message.toByteArray()))
                    .apply { if (quick) timeout().timeout(1500, TimeUnit.MILLISECONDS) }.execute().use {
                    if (!it.isSuccessful) throw IOException("${it.code}")
                    it.body.string()
                }
                used[device] = Used(way, SystemClock.elapsedRealtime())
                main.post { if (!stopped) answer(a) }
            } catch (e: IOException) {
                Log.i("Titip", "no direct answer: $e")
                main.post { if (!stopped) other() }
            }
        }
    }

    /** Finds out whether a device can be reached directly now. */
    fun checkNear(device: String, done: (Boolean) -> Unit) = probes.execute {
        val near = direct(device, 3000) != null
        main.post { if (!stopped) done(near) }
    }

    /** Repeats a request while the network or the relay has a problem. */
    private fun call(route: Route, method: String, path: String, body: ByteArray? = null): ByteArray {
        val req = request(route, method, path, body)
        val (client, tries) = if (route.ways == null) http to TRIES else route.ways.files to if (route.patient) TRIES else 2
        var attempt = 0
        while (true) {
            val error = try {
                client.newCall(req).execute().use { r ->
                    when {
                        r.isSuccessful -> return r.body.bytes().also {
                            route.device?.let { d -> used[d] = Used(route, SystemClock.elapsedRealtime()) }
                        }
                        r.code == 404 -> throw Gone()
                        r.code == 410 -> throw Taken()
                        r.code in 400..499 || r.code == 507 -> throw Refused(r.body.string())
                        // The sender is still uploading. The relay ends this when nothing arrives any more.
                        r.code == 503 && r.body.string() == "not here yet" -> null
                        else -> IOException("The relay answered ${r.code}")
                    }
                }
            } catch (e: Gone) { throw e } catch (e: Refused) { throw e } catch (e: Taken) { throw e } catch (e: IOException) { e }
            if (error == null) {
                if (stopped) throw IOException("Stopped")
                Thread.sleep(200)
                continue
            }
            if (stopped || path.substringBefore('/') in cancelled || ++attempt >= tries)
                throw if (route.patient) IOException("The direct connection was lost") else error
            Thread.sleep(minOf(500L shl attempt, 15_000L))
        }
    }

    /** Both also delete files by themselves after a day, so a failure does not matter. */
    private fun delete(route: Route, id: String) {
        try { call(route, "DELETE", id) } catch (e: Exception) { Log.i("Titip", "cannot delete a file: $e") }
    }

    /** Lets the relay forget a file that this phone does not want. */
    fun discard(id: String) {
        if (id.matches(Regex("[0-9a-f]{32}"))) run { delete(relay, id) }
    }

    /**
     * Runs a few requests at once, and more of them while they are quick. [start] prepares each in order,
     * and [result] gets what they return in the same order.
     */
    private fun <T> inOrder(route: Route, count: Int, start: (Int) -> () -> T, result: (T) -> Unit) {
        val most = if (route.key == null) PARALLEL_RELAY else PARALLEL
        val running = ArrayDeque<Future<Pair<T, Long>>>()
        var next = 0
        var limit = PARALLEL
        try {
            while (next < count || running.isNotEmpty()) {
                while (next < count && running.size < limit) {
                    val job = start(next++)
                    running.addLast(parts.submit(Callable {
                        val began = SystemClock.elapsedRealtime()
                        job() to SystemClock.elapsedRealtime() - began
                    }))
                }
                val (r, took) = running.removeFirst().get()
                result(r)
                limit = nextLimit(limit, most, took)
            }
        } catch (e: ExecutionException) {
            throw e.cause ?: e
        } finally {
            running.forEach { it.cancel(true) }
        }
    }

    /**
     * Sends a shared file. [opened] is called once the file is open: until then, the activity that
     * received it must stay, because the permission to read it ends with the activity.
     */
    fun send(uri: Uri, to: List<String>, opened: () -> Unit, announce: Announce) = run {
        var t = Transfer(randomBytes(16).toHex(), "file", false, 0)
        var copy: File? = null
        var openedDone = false
        var later = false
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
            var first = true
            fun send() = input.use {
                upload(t, to, announce) {
                    // The permission to open it again may be gone by now, so go back to its start.
                    if (first) first = false else (input as FileInputStream).channel.position(0)
                    object : FilterInputStream(input) { override fun close() {} }
                }
            }
            if (size <= MAX_FILE) send()
            else {
                report(t)
                run(large) { try { send() } catch (e: Exception) { failed(t, e) } finally { copy?.delete() } }
                later = true
            }
        } catch (e: Exception) {
            failed(t, e)
        } finally {
            opened()
            if (!later) copy?.delete()
        }
    }

    /** Sends a file that a computer asked for, under the id it chose. */
    fun send(file: File, id: String, to: List<String>, announce: Announce) = run {
        val t = Transfer(id, file.name, false, file.length())
        try {
            upload(t, to, announce) { file.inputStream() }
        } catch (e: Exception) {
            failed(t, e)
        }
    }

    /** Sends a picture for the clipboard. [done] gets the message about it, or null if that did not work. */
    fun sendPicture(f: File, id: String, to: List<String>, done: (JSONObject?) -> Unit) = run(pictures) {
        try {
            upload(Transfer(id, f.name, false, f.length(), clip = true), to, { m, _, _ -> done(m) }) { f.inputStream() }
        } catch (e: Exception) {
            Log.w("Titip", "a picture was not sent: $e")
            main.post { if (!stopped) done(null) }
        }
    }

    /**
     * Fetches a picture for the clipboard into [dir]: from the computer that offers it, or from the relay.
     * [done] gets null if it was here already. [failed] is told whether it is worth another try.
     */
    fun receivePicture(from: String, m: JSONObject, dir: File, done: (File?) -> Unit, failed: (Boolean) -> Unit) {
        val offer = m.optBoolean("offer")
        val t = Transfer(m.getString("file"), "picture", true, m.getLong("size"), clip = true)
        if (!t.id.matches(Regex("[0-9a-f]{32}")) || t.size !in 0..MAX_IMAGE) return failed(false)
        run(pictures) {
            alone(t.id) {
                try {
                    if (isDone(t.id)) main.post { if (!stopped) done(null) }
                    else {
                        val route = if (offer) direct(from) ?: throw IOException("Not near") else relay
                        val part = File(dir, "${t.id}.part")
                        val file = File(dir, t.id + if (m.getString("format") == "image/jpeg") ".jpg" else ".png")
                        try {
                            save(route, m, t) { _, download -> download(part.outputStream()); part.renameTo(file); null }
                        } finally { part.delete() }
                        Log.i("Titip", if (offer) "picture over the local network" else "picture through the relay")
                        main.post { if (!stopped) done(file) }
                    }
                } catch (e: Exception) {
                    if (offer) forget(from)
                    Log.i("Titip", "no picture: $e")
                    main.post { if (!stopped) failed(e !is Gone) }
                    return@alone
                }
                if (!offer) delete(relay, t.id)
            }
        }
    }

    /** A part of a file, and its place in the question. */
    class Part(val item: Int, val file: File, val offset: Long, val length: Long)

    /** Sends parts of several files as one, each after its number. */
    fun sendBundle(name: String, parts: List<Part>, id: String, to: List<String>,
                   announce: Announce) = run {
        val t = Transfer(id, name, false, parts.sumOf { 4 + it.length }, bundle = true)
        try {
            upload(t, to, announce) {
                val streams = parts.asSequence().flatMap { p -> // opened one after the other
                    sequenceOf(ByteBuffer.allocate(4).putInt(p.item).array().inputStream(), PartStream(p))
                }.iterator()
                SequenceInputStream(object : Enumeration<InputStream> {
                    override fun hasMoreElements() = streams.hasNext()
                    override fun nextElement() = streams.next()
                })
            }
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

    /** Sends directly if the only recipient is near, and otherwise, or if that fails, through the relay. */
    private fun upload(t: Transfer, to: List<String>, announce: Announce,
                       open: () -> InputStream) {
        if (t.size > MAX_FILE) return uploadLarge(t, to, announce, open)
        report(t)
        val near = to.singleOrNull()?.let(::direct)
        if (near != null) {
            try {
                return upload(near, t, to, announce, open())
            } catch (e: IOException) {
                Log.i("Titip", "not possible directly: $e")
                forget(to.single())
                if (stopped || t.id in cancelled) throw e
            }
        }
        upload(relay, t, to, announce, open())
    }

    /** Too large for the relay, so each recipient gets it directly, one after the other, or not at all. */
    private fun uploadLarge(start: Transfer, to: List<String>, announce: Announce, open: () -> InputStream) {
        val all = to.mapIndexed { i, d -> d to if (i == 0) start else start.copy(id = randomBytes(16).toHex()) }
        all.forEach { (_, t) -> report(t) }
        for ((device, t) in all) {
            val name = group.peers.find { it.id == device }?.name ?: "The other device"
            try {
                used.remove(device) // look now, instead of trying long at an address that worked before
                val route = direct(device, maxAge = 0) ?: throw Refused("“$name” is not reachable directly. Files over 200 MB only go to a computer on the same network")
                try {
                    upload(route.patient(), t, listOf(device), announce, open())
                } catch (e: Refused) {
                    // Older versions refuse the size without a reason.
                    throw if (e.message.isNullOrEmpty()) Refused("“$name” did not take it. It may be full, or need the newest Titip") else e
                }
            } catch (e: Exception) {
                Log.i("Titip", "a large file was not sent: $e")
                forget(device)
                if (stopped) throw e
                failed(t, e)
            }
        }
    }

    private fun upload(route: Route, start: Transfer, to: List<String>,
                       announce: Announce, source: InputStream): Unit = source.use { input ->
        var t = start.copy(direct = route.key != null)
        val size = t.size
        val key = randomBytes(32)
        report(t)
        val message = JSONObject().put("kind", "file").put("file", t.id).put("name", t.name)
            .put("size", size).put("key", key.toB64Url())
        if (t.bundle) message.put("bundle", true)
        if (route.key != null) message.put("lan", true)
        fun tell(news: News) = main.post { if (!stopped) announce(message, to, news) }
        val said = call(route, "POST", t.id, JSONObject().put("to", JSONArray(to)).put("size", size).toString().toByteArray())
        // The recipients can already begin to fetch it. A picture only becomes the clipboard once it is there.
        val early = String(said) == "early" && chunkCount(size) > PARALLEL && !t.clip
        if (early) tell(News.TELL)
        try {
            inOrder(route, chunkCount(size), { n ->
                if (t.id in cancelled) throw Cancelled()
                val want = minOf(CHUNK.toLong(), size - n.toLong() * CHUNK).toInt()
                val data = input.readNBytes(want)
                if (data.size != want) throw IOException("The file changed")
                val put = { call(route, "PUT", "${t.id}/$n", Crypto.sealBytes(key, aad(t.id, n), data)); want }
                put
            }) { sent ->
                t = t.copy(done = t.done + sent)
                report(t)
            }
            if (input.read() != -1) throw IOException("The file changed")
        } catch (e: Taken) {
            Log.i("Titip", "every recipient has it already")
        } catch (e: Exception) {
            if (early) tell(News.FAILED)
            if (!stopped) delete(route, t.id)
            throw e
        }
        tell(if (early) News.ENDED else News.TELL)
        report(t.copy(done = size, finished = true))
    }

    private fun copyLimited(from: InputStream, to: OutputStream): Long {
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        val max = maxOf(MAX_FILE, context.cacheDir.usableSpace - 500L * CHUNK)
        while (true) {
            val n = from.read(buffer)
            if (n < 0) return total
            total += n
            if (total > max) throw Refused("There is not enough free space to prepare it")
            to.write(buffer, 0, n)
        }
    }

    private val received = ArrayDeque<String>() // files that must not be saved a second time
    private val saving = ConcurrentHashMap<String, Any>()

    private fun isDone(id: String) = synchronized(received) { id in received }

    /** Lets only one job at a time save the same file: it can come directly and through the relay. */
    private fun <T> alone(id: String, job: () -> T): T = synchronized(saving.computeIfAbsent(id) { Any() }) { job() }

    private fun incoming(m: JSONObject, folder: File?) = Transfer(m.getString("file"), safeName(m.getString("name")),
        true, m.getLong("size"), folder = folder?.name ?: "Downloads")

    /**
     * Saves a file in [folder], or in Downloads if that is null.
     * [failed] is called if it should be tried again later.
     */
    fun receive(message: JSONObject, folder: File?, failed: () -> Unit) {
        val t = incoming(message, folder)
        if (!t.id.matches(Regex("[0-9a-f]{32}"))) return
        if (!isDone(t.id)) report(t)
        run {
            alone(t.id) {
                try {
                    if (!isDone(t.id)) save(relay, message, t, keep(folder))
                } catch (e: Exception) {
                    report(t.copy(error = e.message ?: e.javaClass.simpleName))
                    if (e !is Gone) main.post(failed)
                    return@alone
                }
                delete(relay, t.id) // tells the relay that this phone has it
            }
        }
    }

    /** Fetches a file from a computer on this network, and says whether that worked. */
    fun receiveDirectly(from: String, message: JSONObject, folder: File?, answer: (Boolean) -> Unit) {
        val t = incoming(message, folder)
        if (!t.id.matches(Regex("[0-9a-f]{32}"))) return
        val isLarge = t.size > MAX_FILE
        run(if (isLarge) large else jobs) {
            val ok = alone(t.id) {
                try {
                    if (!isDone(t.id)) {
                        val route = direct(from) ?: return@alone false
                        val space = (folder ?: Environment.getExternalStorageDirectory()).usableSpace
                        if (isLarge && space < t.size) throw Refused("There is not enough free space")
                        save(if (isLarge) route.patient() else route, message, t, keep(folder))
                    }
                    true
                } catch (e: Exception) {
                    Log.i("Titip", "not possible directly: $e")
                    forget(from)
                    // Until it comes through the relay, unless it cannot.
                    report(t.copy(error = if (e is Gone || (isLarge && e is Refused)) e.message else "The direct connection was lost"))
                    false
                }
            }
            main.post { if (!stopped) answer(ok) }
        }
    }

    /**
     * Fetches parts of a folder into [part], directly [from] a computer or otherwise from the relay, and uses it.
     * [done] gets the reason if that did not work.
     */
    fun receiveBundle(from: String?, m: JSONObject, part: () -> File, use: (File) -> Unit, done: (String?) -> Unit) = run(bundles) {
        val t = incoming(m, null).copy(bundle = true)
        val why = try {
            val file = part()
            try {
                save(from?.let { direct(it) ?: throw IOException("The direct connection was lost") } ?: relay, m, t) { _, download ->
                    download(file.outputStream())
                    use(file)
                    null
                }
            } finally { file.delete() }
            null
        } catch (e: Exception) {
            Log.i("Titip", "parts of a folder did not come: $e")
            if (from != null) forget(from)
            e.message ?: e.javaClass.simpleName
        }
        if (from == null) delete(relay, t.id)
        main.post { if (!stopped) done(why) }
    }

    private fun keep(folder: File?): (Transfer, (OutputStream) -> Unit) -> Uri? =
        { t, download -> if (folder != null) saveIn(folder, t, download) else saveInDownloads(t, download) }

    private fun save(route: Route, message: JSONObject, start: Transfer, keep: (Transfer, (OutputStream) -> Unit) -> Uri?) {
        var t = start.copy(direct = route.key != null)
        if (t.size < 0 || (t.size > MAX_FILE && route.key == null)) throw Refused("Larger than 200 MB")
        val key = key32(message.getString("key"))
        report(t)
        fun download(out: OutputStream) = out.use {
            inOrder(route, chunkCount(t.size), { n -> { Crypto.openBytes(key, aad(t.id, n), call(route, "GET", "${t.id}/$n")) } }) { d ->
                it.write(d)
                t = t.copy(done = t.done + d.size)
                report(t)
            }
            if (t.done != t.size) throw Refused("The file is incomplete")
        }
        val uri = keep(t, ::download)
        synchronized(received) { received.addLast(t.id); if (received.size > 1000) received.removeFirst() }
        report(t.copy(finished = true, uri = uri))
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
