package id.titip.app

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import okhttp3.Call
import okhttp3.Callback
import java.io.IOException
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
/** When the relay has not confirmed a message after this, it also goes directly. */
private const val UNCONFIRMED_MS = 3000L
private const val REMOVED = 4001
/** A notification that could not be sent for this long is no news any more. */
private const val NOTE_MS = 600_000L
private const val LOOK_MS = 20_000L
private const val TAG = "Titip"

enum class Status(val text: String) {
    CONNECTING("Connecting…"),
    CONNECTED("Connected"),
    OFFLINE("Offline, retrying…"),
    /** Only the app knows this: the relay cannot be reached, but a computer nearby can. */
    LOCAL("Local network only"),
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
    private val onClip: (id: String, from: String, JSONObject) -> Unit,
    /** A picture for the clipboard. [wanted] is false if it must not be put there. The last argument is as for files. */
    private val onImage: (id: String, from: String, JSONObject, wanted: Boolean, () -> Unit) -> Unit,
    /** The last argument is called if the file could not be fetched, to have it announced again. */
    private val onFile: (from: String, JSONObject, () -> Unit) -> Unit,
    /** Another device asks for something, or offers it. */
    private val onAsk: (from: String, JSONObject) -> Unit,
    private val near: Files,
) {
    private class Frame(val id: String, val text: String, val done: (Boolean) -> Unit, val body: String, val keys: JSONObject?) {
        val since = SystemClock.elapsedRealtime()
        /** The devices that got it directly, and those it is on its way to. */
        val got = mutableSetOf<String>()
        val trying = mutableSetOf<String>()
    }

    private val main = Handler(Looper.getMainLooper())
    private val http = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .build()
    private val seen = ArrayDeque(near.cameDirectly + listOfNotNull(lastSeen))
    /** Frames the relay has not accepted yet. A newer one for the same purpose replaces an older one. */
    private val outbox = mutableMapOf<String, Frame>()
    private var ws: WebSocket? = null
    private var session = 0 // callbacks of older connections are ignored
    private var failures = 0
    private var current = false // all stored messages have arrived
    private var left: (() -> Unit)? = null // set while leaving the group
    private val retry = Runnable { connect() }
    private val checkFailed = Runnable { connect() }
    private val quiet = KeepAlive()
    private var heard = 0L
    /** Runs only while the phone is awake for another reason, and costs nothing until the connection was quiet for long. */
    private val look = object : Runnable {
        override fun run() {
            if (!online) return
            if (!quiet.asked && SystemClock.elapsedRealtime() - heard >= quiet.every) {
                quiet.ask()
                check(10_000)
            }
            main.postDelayed(this, LOOK_MS)
        }
    }
    private val unsent = Runnable { if (online && outbox.isNotEmpty()) check() }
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
        fun ifCurrent(f: () -> Unit) = main.post { if (session == mine) f() }
        ws = http.newWebSocket(req, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                ifCurrent {
                    failures = 0
                    heard = SystemClock.elapsedRealtime()
                    main.postDelayed(look, LOOK_MS)
                    status = if (group.invite == null) Status.CONNECTED else Status.JOINING
                    // The answer comes after all stored messages. A text must wait for that, because one
                    // of them can say that a device does not share the clipboard any more.
                    current = false
                    webSocket.send("ping")
                    outbox.entries.removeAll { (p, f) -> p.startsWith("note-") && SystemClock.elapsedRealtime() - f.since > NOTE_MS }
                    outbox.forEach { (purpose, f) -> if (purpose != "clip") webSocket.send(f.text) }
                    askToJoin()
                    if (group.invite == null && (group.untold.isNotEmpty() || group.told != group.roster)) tellChanges()
                }
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                ifCurrent { receive(text) }
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                ifCurrent { lost("closed by relay: $code", code == REMOVED) }
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                ifCurrent { lost(t.toString(), response?.code == 401) }
            }
        })
    }

    fun stop() {
        drop()
        main.removeCallbacks(direct)
        main.removeCallbacks(unsent)
        // Closing an encrypted connection writes to the network, which the main thread must not do.
        Thread {
            http.connectionPool.evictAll()
            http.dispatcher.executorService.shutdown()
        }.start()
    }

    private val direct = Runnable { goDirect() }

    /**
     * Sends messages to computers nearby when they may not come through the relay. They keep their
     * ids, so a computer that gets one both ways ignores the second one.
     */
    fun goDirect() {
        val now = SystemClock.elapsedRealtime()
        for ((purpose, f) in outbox.toList()) for (to in f.keys?.keys()?.asSequence()?.toList().orEmpty()) {
            if (to in f.got || to in f.trying) continue
            if (online && now - f.since < UNCONFIRMED_MS && !near.isCutOff(to)) continue
            f.trying += to
            near.deliver(to, f.id, sealed(f.body, f.keys!!.getString(to))) { ok ->
                f.trying -= to
                if (ok && outbox[purpose] === f) delivered(purpose, f, to)
                else if (!ok && near.isLinked(to)) { main.removeCallbacks(direct); main.postDelayed(direct, 3000) }
            }
        }
    }

    private fun delivered(purpose: String, f: Frame, to: String) {
        f.got += to
        if (purpose.startsWith("roster-")) return // the relay keeps it for devices that come later
        if (f.got.size == 1) f.done(true)
        if (f.keys!!.keys().asSequence().all { it in f.got }) outbox.remove(purpose)
    }

    private fun sealed(body: String, key: String) = JSONObject().put("body", body).put("key", key).toString()

    /** The phone uses another network now. A connection stays on the network it was opened on. */
    fun moved() { quiet.reset(); connect() }

    /** The phone wakes up, which happens often. */
    fun awake() { if (!online || SystemClock.elapsedRealtime() - heard > 60_000) check() }

    /** Finds out quickly whether the connection survived. */
    fun check(patience: Long = 5000) {
        if (!online) return connect()
        main.removeCallbacks(checkFailed)
        main.postDelayed(checkFailed, patience)
        ws?.send("ping")
    }

    /** What is being sent to the shared clipboard. */
    private class Sending(val plain: JSONObject, val onSent: (Boolean) -> Unit)
    private var clip: Sending? = null

    private fun sendClip(c: Sending) {
        val to = group.peers.map { it.id }.filter { group.perm(it).clipboard }
        if (to.isEmpty()) return c.onSent(false)
        sendMessage("clip", CLIP_TTL_S, c.plain, {
            clip = null
            c.onSent(it)
        }, to)
    }

    /** A text that has not been sent yet was encrypted for the devices that shared the clipboard before. */
    private fun renewClip() {
        if (outbox.remove("clip") != null) clip?.let(::sendClip)
    }

    /** Only the newest unsent clip is kept, as on the relay. */
    fun send(clip: JSONObject, onSent: (Boolean) -> Unit) {
        this.clip = Sending(clip, onSent).also(::sendClip)
        check() // reconnects if the connection is down or dead
    }

    /** To one device, whether or not it is part of the shared clipboard. */
    fun sendTo(to: String, clip: JSONObject, onSent: (Boolean) -> Unit) {
        sendMessage("one-${group.device.take(13)}-${to.take(13)}", CLIP_TTL_S, clip.put("one", true), onSent, listOf(to))
        check()
    }

    fun remove(id: String) {
        if (group.isGuest || group.peers.none { it.id == id }) return
        group.remove(id)
        tellChanges()
    }

    private fun sendRoster() {
        val roster = group.roster
        sendMessage("roster-${group.device}", ROSTER_TTL_S, JSONObject().put("kind", "roster")
            .put("v", group.version).put("devices", group.devicesJson()).put("removed", JSONArray(group.removed)),
            { ok -> if (ok) { group.told = roster; save() } })
    }

    /** Tells the relay and the others what has changed. Repeated after a restart until it is confirmed. */
    private fun tellChanges() {
        save()
        renewClip()
        if (!group.isGuest) for (id in group.untold) {
            val d = group.devices.find { it.id == id }
            // Refused changes are not tried again either.
            val done = { _: Boolean -> group.untold -= id; save() }
            outbox.remove("approve-$id")
            if (d == null) queue("remove-$id", JSONObject().put("t", "remove").put("device", id), done = done)
            else queue("approve-$id", JSONObject().put("t", "approve").put("device", id)
                .put("guest", d.guest).put("clip", d.clip), done = done)
        }
        if (group.told != group.roster) sendRoster()
        onChange()
    }

    /** Changes whether a device belongs to somebody else. */
    fun setGuest(id: String, guest: Boolean) {
        if (group.isGuest || group.peers.none { it.id == id && it.guest != guest }) return
        group.edit(id) { it.copy(guest = guest, clip = !guest) }
        tellChanges()
    }

    fun allowFiles(id: String, on: Boolean) {
        group.allowFiles(id, on)
        save()
        onChange()
    }

    fun shareClipboard(id: String, on: Boolean) {
        group.shareClipboard(id, on)
        tellChanges()
    }

    /** Announces a file on the relay, or takes that back if it could not be sent yet. */
    fun sendFile(message: JSONObject, to: List<String>, news: News) {
        val slot = "file-" + message.getString("file").take(27)
        when (news) {
            News.TELL -> sendMessage(slot, FILE_TTL_S, message, to = to)
            News.FAILED -> outbox.remove(slot)
            News.ENDED -> {}
        }
    }

    /** Sends a message that only matters now, to one device. */
    fun tell(to: String, message: JSONObject) {
        val id = randomBytes(16).toHex()
        val (body, keys) = Crypto.sealMessage(group, id, message, listOf(to))
        tell(id, body, keys)
    }

    /** Tells computers about a notification. Repeated until it has arrived at the relay, unless there is newer news or it takes too long. */
    fun note(to: List<String>, about: String, message: JSONObject) {
        val known = to.filter { d -> group.peers.any { it.id == d } }
        if (known.isEmpty()) return
        val id = randomBytes(16).toHex()
        val (body, keys) = Crypto.sealMessage(group, id, message, known)
        queue("note-$about", JSONObject().put("t", "msg").put("body", body).put("keys", keys), id)
    }

    /** The same, but directly if possible: [near] gets the message, and what to do if it cannot send it. */
    fun tellNear(to: String, message: JSONObject, near: (id: String, sealed: String, other: () -> Unit) -> Unit) {
        val id = randomBytes(16).toHex()
        val (body, keys) = Crypto.sealMessage(group, id, message, listOf(to))
        near(id, sealed(body, keys.getString(to))) { tell(id, body, keys) }
    }

    /** Opens a sealed message that came directly. */
    fun open(from: String, text: String): JSONObject? = try {
        val m = JSONObject(text)
        Crypto.openMessage(group, m.getString("id"), from, m.getString("body"), m.getString("key"))
    } catch (e: Exception) {
        Log.w(TAG, "ignored an answer: ${e.javaClass.simpleName}")
        null
    }

    /** Directly to a computer nearby, because without internet it takes a while to notice that the relay is gone. */
    private fun tell(id: String, body: String, keys: JSONObject) {
        val to = keys.keys().next()
        if (near.isLinked(to)) near.deliver(to, id, sealed(body, keys.getString(to))) { if (!it) tellRelay(id, body, keys) }
        else tellRelay(id, body, keys)
    }

    private fun tellRelay(id: String, body: String, keys: JSONObject) {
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
            .put("v", group.version + 1).put("devices", rest)
            .put("removed", JSONArray(group.removed + group.device)))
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
        val f = Frame(id, frame.put("id", id).toString(), done, frame.optString("body"), frame.optJSONObject("keys"))
        outbox[purpose] = f
        goDirect()
        main.postDelayed(direct, UNCONFIRMED_MS + 100)
        // Perhaps the connection is gone, and nobody has noticed.
        main.removeCallbacks(unsent)
        main.postDelayed(unsent, 8000)
        if (online && (current || purpose != "clip")) ws?.send(f.text)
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
        main.removeCallbacks(look)
        quiet.lost()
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
        if (!rejected) goDirect()
        val base = if (rejected) 300_000L else minOf(500L shl minOf(failures, 7), 60_000L)
        failures++
        main.postDelayed(retry, base / 2 + Random.nextLong(base / 2))
    }

    private fun receive(text: String) {
        main.removeCallbacks(checkFailed)
        heard = SystemClock.elapsedRealtime()
        quiet.answered()
        if (text == "pong") {
            if (!current) {
                current = true
                outbox["clip"]?.let { ws?.send(it.text) }
            }
            return
        }
        try {
            val m = JSONObject(text)
            val id = m.optString("id")
            when (val t = m.optString("t")) {
                "ack", "err" -> outbox.entries.find { it.value.id == id }?.let {
                    outbox.remove(it.key)
                    if (it.value.got.isEmpty() || it.key.startsWith("roster-")) it.value.done(t == "ack")
                }
                "msg" -> take(m)
            }
        } catch (e: Exception) {
            Log.w(TAG, "ignored a message: ${e.javaClass.simpleName}")
        }
    }

    /** A sealed message, through the relay or directly. */
    fun take(m: JSONObject, direct: Boolean = false) {
        try {
            val id = m.getString("id")
            if (id in seen) return
            val p = Crypto.openMessage(group, id, m.getString("from"),
                m.getString("body"), m.getString("key"))
            // Questions are never stored, and [Browse] remembers those that change something.
            if (p.getString("kind") !in listOf("ask", "answer", "progress", "check", "route", "relay")) {
                seen.addLast(id)
                if (direct) near.remember(id)
            }
            if (seen.size > 1000) seen.removeFirst()
            when (p.getString("kind")) {
                "clip", "image" -> {
                    val age = System.currentTimeMillis() - p.getLong("ts")
                    // Somebody else's device cannot put a text here by itself.
                    val from = m.getString("from")
                    val perm = group.perm(from)
                    val wanted = (perm.clipboard || (p.optBoolean("one") && !perm.guest)) && age <= CLIP_TTL_S * 1000
                    if (p.getString("kind") == "image") onImage(id, from, p, wanted) { seen.remove(id); near.forgetMessage(id) }
                    else if (wanted) onClip(id, from, p)
                }
                "ask", "answer", "progress", "refused", "fetch", "lan", "offer", "check", "route" -> onAsk(m.getString("from"), p)
                "file" -> onFile(m.getString("from"), p) { seen.remove(id); near.forgetMessage(id) }
                "roster" -> adopt(m.getString("from"), p)
                "relay" -> move(m.getString("from"), Group.address(p.getString("url")))
            }
        } catch (e: Exception) {
            Log.w(TAG, "ignored a message: ${e.javaClass.simpleName}")
        }
    }

    /**
     * The relay has another address. It is used only if the server there knows this phone, and if it cannot be asked
     * now, the message comes again with the next connection.
     */
    private fun move(from: String, url: String) {
        if (url == group.relay || group.peers.none { it.id == from && !it.guest }) return
        val req = Request.Builder().url("$url/v1/rooms/${group.room}/files/${randomBytes(16).toHex()}?device=${group.device}")
            .header("Authorization", "Bearer ${group.token}").build()
        val mine = session
        http.newBuilder().followRedirects(false).callTimeout(15, TimeUnit.SECONDS).build().newCall(req).enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) { Log.i(TAG, "the new address of the relay does not answer") }
            override fun onResponse(call: Call, response: Response) {
                // A file that does not exist. Only a member is told that.
                val ok = response.use { it.code == 404 && try { it.body.string() == "no such file" } catch (e: IOException) { false } }
                main.post {
                    if (!ok || session != mine || url == group.relay) return@post
                    group.relay = url
                    save()
                    Log.i(TAG, "the relay has another address")
                    connect()
                }
            }
        })
    }

    private fun adopt(from: String, p: JSONObject) {
        val devices = Group.parseDevices(p.getJSONArray("devices"))
        if (group.peers.any { it.id == from && it.guest }) {
            // A guest only speaks for itself: it can leave, or change its name.
            val new = devices.find { it.id == from }
            if (new == null) group.merge(emptyList(), setOf(from))
            else {
                val name = new.name.filter { !it.isISOControl() }.take(40).trim()
                // Every member does the same, so the entries stay equal.
                group.devices = group.devices.map {
                    if (it.id == from && it.name != name && new.rev > it.rev) it.copy(name = name, rev = it.rev + 1) else it
                }
            }
            save()
            return onChange()
        }
        if (group.invite != null) {
            // The first one replaces the little that is known about the inviting device.
            if (devices.none { it.id == group.device }) return
            group.version = p.getLong("v")
            group.devices = devices
            group.removed = Group.strings(p.optJSONArray("removed"))
            group.told = group.roster
            group.invite = null
            save()
            main.removeCallbacks(join)
            status = Status.CONNECTED
            return
        }
        val removed = when {
            p.has("removed") -> Group.strings(p.getJSONArray("removed"))
            p.getLong("v") <= group.version -> return
            else -> group.peers.map { it.id }.toSet() - devices.map { it.id }.toSet() // from before rosters were merged
        }
        val before = group.roster
        val theirs = Group.rosterId(devices, removed)
        group.merge(devices, removed)
        group.version = maxOf(group.version, p.getLong("v"))
        val now = group.roster
        if (now == theirs) group.told = now // the sender has told everybody
        else if (now != group.told && !group.isGuest) sendRoster() // the sender did not know everything
        save()
        if (now != before) {
            renewClip()
            onChange()
        }
    }
}
