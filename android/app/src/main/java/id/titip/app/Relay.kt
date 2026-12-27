package id.titip.app

import android.os.Handler
import android.os.Looper
import android.util.Log
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.TimeUnit
import kotlin.random.Random

const val MAX_TEXT_BYTES = 256 * 1024
private const val CLIP_TTL_S = 3600L
private const val FILE_TTL_S = 24L * 3600
private const val ROSTER_TTL_S = 90L * 24 * 3600
private const val REMOVED = 4001
private const val TAG = "Titip"

enum class Status(val text: String) {
    CONNECTING("Connecting…"),
    CONNECTED("Connected"),
    OFFLINE("Offline, retrying…"),
    REJECTED("Not in a group any more"),
    BAD_CODE("Pairing code not valid"),
    JOINING("Waiting for the other device…"),
}

/** The relay connection. Everything runs on the main thread; OkHttp callbacks are posted to it. */
class Relay(
    private val group: Group,
    lastSeen: String?,
    private val save: () -> Unit,
    private val onChange: () -> Unit,
    private val onClip: (id: String, text: String) -> Unit,
    /** The last argument is called if the file could not be fetched, to have it announced again. */
    private val onFile: (from: String, JSONObject, () -> Unit) -> Unit,
    /** Another device asks for something, or offers it. */
    private val onAsk: (from: String, JSONObject) -> Unit,
) {
    private class Frame(val id: String, val text: String, val done: (Boolean) -> Unit)

    private val main = Handler(Looper.getMainLooper())
    private val http = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .pingInterval(50, TimeUnit.SECONDS)
        .build()
    private val seen = ArrayDeque(listOfNotNull(lastSeen))
    /** Frames the relay has not accepted yet. A newer one for the same purpose replaces an older one. */
    private val outbox = mutableMapOf<String, Frame>()
    private var ws: WebSocket? = null
    private var session = 0 // callbacks of older connections are ignored
    private var failures = 0
    private var left: (() -> Unit)? = null // set while leaving the group
    private val retry = Runnable { connect() }
    private val checkFailed = Runnable { connect() }
    private val join = Runnable { askToJoin() }

    var status = Status.CONNECTING
        private set(v) {
            field = v
            onChange()
        }

    private val online get() = status == Status.CONNECTED || status == Status.JOINING

    /** Drops any current connection and connects now. */
    fun connect() {
        val mine = drop()
        status = Status.CONNECTING
        val req = Request.Builder()
            .url("${group.relay}/v1/rooms/${group.room}/ws?device=${group.device}")
            .header("Authorization", "Bearer ${group.token}")
            .apply {
                group.invite?.let {
                    header("X-Invite", Crypto.kdf(it, "titip/v2/invite-token").toHex())
                }
            }
            .build()
        fun current(f: () -> Unit) = main.post { if (session == mine) f() }
        ws = http.newWebSocket(req, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                current {
                    failures = 0
                    status = if (group.invite == null) Status.CONNECTED else Status.JOINING
                    outbox.values.forEach { webSocket.send(it.text) }
                    askToJoin()
                }
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                current { receive(text) }
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                current { lost("closed by relay: $code", code == REMOVED) }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                current { lost(t.toString(), response?.code == 401) }
            }
        })
    }

    fun stop() {
        drop()
        // Closing an encrypted connection writes to the network, which the main thread must not do.
        Thread {
            http.connectionPool.evictAll()
            http.dispatcher.executorService.shutdown()
        }.start()
    }

    /** Call when the phone wakes up: finds out quickly whether the connection survived. */
    fun check() {
        if (!online) return connect()
        main.removeCallbacks(checkFailed)
        main.postDelayed(checkFailed, 5000)
        ws?.send("ping")
    }

    /** Only the newest unsent text is kept, as on the relay. */
    fun send(text: String, onSent: (Boolean) -> Unit) {
        val to = group.peers.map { it.id }.filter { group.perm(it).clipboard }
        sendMessage("clip", CLIP_TTL_S, JSONObject().put("kind", "clip")
            .put("ts", System.currentTimeMillis()).put("text", text), onSent, to)
        check() // reconnects if the connection is down or dead
    }

    fun remove(id: String) {
        if (group.isGuest) return
        group.devices = group.devices.filter { it.id != id }
        group.version++
        save()
        outbox.remove("clip") // was also encrypted for the removed device
        queue("remove-$id", JSONObject().put("t", "remove").put("device", id))
        sendRoster()
        onChange()
    }

    private fun sendRoster() = sendMessage("roster-${group.device}", ROSTER_TTL_S, JSONObject().put("kind", "roster")
        .put("v", group.version).put("devices", group.devicesJson()))

    /** Changes whether a device belongs to somebody else. */
    fun setGuest(id: String, guest: Boolean) {
        if (group.isGuest || group.peers.none { it.id == id && it.guest != guest }) return
        group.devices = group.devices.map { if (it.id == id) it.copy(guest = guest) else it }
        group.version++
        save()
        outbox.remove("clip") // may be encrypted for it
        queue("approve-$id", JSONObject().put("t", "approve").put("device", id).put("guest", guest))
        sendRoster()
        onChange()
    }

    fun setPerm(id: String, perm: Perm) {
        group.perms = group.perms + (id to perm)
        save()
        outbox.remove("clip")
        onChange()
    }

    /** Announces a file that has been uploaded. */
    fun sendFile(message: JSONObject, to: List<String>) =
        sendMessage("file-" + message.getString("file").take(27), FILE_TTL_S, message, to = to)

    /** Sends a message that only matters now, to one device. */
    fun tell(to: String, message: JSONObject) {
        val id = randomBytes(16).toHex()
        val (body, keys) = Crypto.sealMessage(group, id, message, listOf(to))
        tell(id, body, keys)
    }

    /** The same, but directly if possible: [near] gets the message, and what to do if it cannot send it. */
    fun tellNear(to: String, message: JSONObject, near: (id: String, sealed: String, other: () -> Unit) -> Unit) {
        val id = randomBytes(16).toHex()
        val (body, keys) = Crypto.sealMessage(group, id, message, listOf(to))
        near(id, JSONObject().put("body", body).put("key", keys.getString(to)).toString()) { tell(id, body, keys) }
    }

    private fun tell(id: String, body: String, keys: JSONObject) {
        if (online) ws?.send(JSONObject().put("t", "msg").put("id", id)
            .put("body", body).put("keys", keys).toString())
    }

    /** Tells the group that this phone leaves it, as far as there is a connection. */
    fun leave(done: () -> Unit) {
        if (status != Status.CONNECTED) return done()
        left = done
        outbox.clear()
        val rest = JSONArray(group.peers.map { it.json() })
        sendMessage("roster-${group.device}", ROSTER_TTL_S, JSONObject().put("kind", "roster")
            .put("v", group.version + 1).put("devices", rest))
        queue("leave", JSONObject().put("t", "remove").put("device", group.device))
        main.postDelayed({ left?.let { left = null; it() } }, 3000)
    }

    private fun sendMessage(slot: String, ttl: Long, plain: JSONObject, done: (Boolean) -> Unit = {},
                            to: List<String>? = null) {
        val id = randomBytes(16).toHex()
        val (body, keys) = Crypto.sealMessage(group, id, plain, to)
        queue(slot, JSONObject().put("t", "msg").put("slot", slot).put("ttl", ttl)
            .put("body", body).put("keys", keys), id, done)
    }

    private fun queue(purpose: String, frame: JSONObject, id: String = randomBytes(16).toHex(),
                      done: (Boolean) -> Unit = {}) {
        val f = Frame(id, frame.put("id", id).toString(), done)
        outbox[purpose] = f
        if (online) ws?.send(f.text)
    }

    /** Repeated until the inviting device answers with a roster. */
    private fun askToJoin() {
        val invite = group.invite ?: return
        val id = randomBytes(16).toHex()
        val plain = JSONObject().put("kind", "join").put("name", group.me.name)
            .put("pub", group.me.pub.toB64Url())
        val body = Crypto.seal(Crypto.kdf(invite, "titip/v2/invite-key"),
            "v2|$id|${group.device}", plain.toString().toByteArray())
        ws?.send(JSONObject().put("t", "msg").put("id", id).put("body", body)
            .put("keys", JSONObject().put(group.peers.first().id, "join")).toString())
        main.postDelayed(join, 5000)
    }

    private fun drop(): Int {
        main.removeCallbacks(retry)
        main.removeCallbacks(checkFailed)
        main.removeCallbacks(join)
        ws?.cancel()
        ws = null
        return ++session
    }

    private fun lost(why: String, rejected: Boolean) {
        Log.i(TAG, "offline: $why")
        drop()
        left?.let { left = null; return it() }
        status = when {
            !rejected -> Status.OFFLINE
            group.invite != null -> Status.BAD_CODE
            else -> Status.REJECTED
        }
        val base = if (rejected) 300_000L else minOf(500L shl minOf(failures, 7), 60_000L)
        failures++
        main.postDelayed(retry, base / 2 + Random.nextLong(base / 2))
    }

    private fun receive(text: String) {
        main.removeCallbacks(checkFailed)
        if (text == "pong") return
        try {
            val m = JSONObject(text)
            val id = m.optString("id")
            when (val t = m.optString("t")) {
                "ack", "err" -> outbox.entries.find { it.value.id == id }?.let {
                    outbox.remove(it.key)
                    it.value.done(t == "ack")
                }
                "msg" -> {
                    if (id in seen) return
                    val p = Crypto.openMessage(group, id, m.getString("from"),
                        m.getString("body"), m.getString("key"))
                    // Questions are never stored, and [Browse] remembers those that change something.
                    if (p.getString("kind") !in listOf("ask", "check", "route")) seen.addLast(id)
                    if (seen.size > 1000) seen.removeFirst()
                    when (p.getString("kind")) {
                        "clip" -> {
                            val age = System.currentTimeMillis() - p.getLong("ts")
                            if (group.perm(m.getString("from")).clipboard && age <= CLIP_TTL_S * 1000) onClip(id, p.getString("text"))
                        }
                        "ask", "fetch", "lan", "offer", "check", "route" -> onAsk(m.getString("from"), p)
                        "file" -> onFile(m.getString("from"), p) { seen.remove(id) }
                        "roster" -> adopt(m.getString("from"), p)
                    }
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "ignored a message: ${e.javaClass.simpleName}")
        }
    }

    private fun adopt(from: String, p: JSONObject) {
        val devices = Group.parseDevices(p.getJSONArray("devices"))
        if (group.peers.any { it.id == from && it.guest }) {
            // A guest only speaks for itself: it can leave, or change its name.
            val new = devices.find { it.id == from }
            group.devices = group.devices.mapNotNull {
                if (it.id != from) it
                else new?.let { n -> it.copy(name = n.name.filter { c -> !c.isISOControl() }.take(40).trim()) }
            }
            save()
            return onChange()
        }
        // A roster without this device means it was removed; the relay reports that.
        if (p.getLong("v") <= group.version || devices.none { it.id == group.device }) return
        group.version = p.getLong("v")
        group.devices = devices
        group.invite = null
        save()
        main.removeCallbacks(join)
        status = Status.CONNECTED
    }
}
