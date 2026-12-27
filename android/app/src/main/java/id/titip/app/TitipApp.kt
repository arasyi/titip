package id.titip.app

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import org.json.JSONObject

/** Holds the pairing and the one relay connection, shared by the service and the activities. */
class TitipApp : Application() {
    private val prefs by lazy { getSharedPreferences("titip", MODE_PRIVATE) }
    private val main = Handler(Looper.getMainLooper())
    private val listeners = mutableSetOf<() -> Unit>()
    private val ui by lazy { getSharedPreferences("ui", MODE_PRIVATE) }

    /** Whether the Quick Settings tile is in use, so the app can stop suggesting it. */
    var tileAdded: Boolean
        get() = ui.getBoolean("tile", false)
        set(v) { ui.edit().putBoolean("tile", v).apply(); changed() }
    var relay: Relay? = null
        private set
    private var files: Files? = null
    private var browse: Browse? = null

    /** The computers that may see this phone's files. */
    var browsers: Set<String>
        get() = prefs.getStringSet("browsers", null).orEmpty().toSet()
        set(v) { prefs.edit().putStringSet("browsers", v).apply(); changed() }

    /** Allowing it ends when the device turns out to belong to somebody else. */
    private fun mayBrowse(device: String) =
        device in browsers && prefs.getStringSet("guests", null).orEmpty().contains(device) == isGuest(device)

    private fun isGuest(device: String) = group?.peers?.any { it.id == device && it.guest } == true

    fun allowBrowsing(device: String, on: Boolean) {
        val guests = prefs.getStringSet("guests", null).orEmpty()
        prefs.edit().putStringSet("guests", if (isGuest(device)) guests + device else guests - device).apply()
        browsers = if (on) browsers + device else browsers - device
    }

    val allowedBrowsers get() = browsers.filter(::mayBrowse).toSet()

    /** A device that manages this phone's files can always add some. */
    private fun accepts(from: String, m: JSONObject) =
        group?.perm(from)?.files == true || (m.has("dir") && mayBrowse(from))

    /** The devices that files can be sent to. */
    val fileTargets get() = group?.takeIf { it.invite == null }?.let { g -> g.peers.filter { g.perm(it.id).files } }.orEmpty()

    /** How files get to another device now. */
    enum class Way(val text: String) { LAN("Local network"), RELAY("Cloudflare"), OFFLINE("Not connected") }

    /** Only kept current while [watching]. */
    var ways = emptyMap<String, Way>()
        private set
    private val unanswered = mutableSetOf<String>()
    private var wasConnected = false
    private var watching = false
    private val checkWays = Runnable { checkWays() }
    private val noAnswer = Runnable {
        if (relay?.status == Status.CONNECTED) unanswered.toList().forEach { setWay(it, Way.OFFLINE) }
    }

    /** Asks the other devices how they are connected, again and again while a screen shows it. */
    fun watch(on: Boolean) {
        watching = on
        checkWays()
    }

    private fun checkWays() {
        main.removeCallbacks(checkWays)
        main.removeCallbacks(noAnswer)
        if (!watching) return unanswered.clear()
        if (relay?.status == Status.CONNECTED) {
            for (d in group?.peers.orEmpty()) {
                unanswered += d.id
                relay?.tell(d.id, JSONObject().put("kind", "check"))
            }
            main.postDelayed(noAnswer, 8000)
        }
        main.postDelayed(checkWays, 15_000)
    }

    private fun setWay(device: String, way: Way) {
        unanswered -= device
        if (ways[device] == way) return
        ways = ways + (device to way)
        changed()
    }

    private fun connectionChanged() {
        val connected = relay?.status == Status.CONNECTED
        if (connected && !wasConnected) checkWays()
        wasConnected = connected
        changed()
    }

    /** Newest first. */
    var transfers = emptyList<Transfer>()
        private set

    var group: Group? = null
        private set

    override fun onCreate() {
        super.onCreate()
        Notifications.createChannels(this)
        group = prefs.getString("group", null)?.let(Group::parse)
    }

    /** Leaves the group, and tells the other devices if possible. */
    fun unpair() { relay?.leave { pair(null) } ?: pair(null) }

    /** Pairs with a new group, or unpairs if null. Call from the foreground. */
    fun pair(g: Group?) {
        relay?.stop()
        relay = null
        files?.stop()
        files = null
        browse?.stop()
        browse = null
        transfers = emptyList()
        ways = emptyMap()
        unanswered.clear()
        wasConnected = false
        stopService(Intent(this, SyncService::class.java))
        group = g
        prefs.edit().clear().putString("group", g?.json()).apply()
        if (g != null) start() else changed()
    }

    val statusText get() = relay?.status?.text ?: "Not paired"

    /** Connects if paired. Call from the foreground, or from a receiver that may start services. */
    fun start() {
        val g = group ?: return
        if (relay == null) {
            val save = { prefs.edit().putString("group", g.json()).apply() }
            val f = Files(this, g, ::transferChanged).also { files = it }
            val b = Browse(this, f, ::mayBrowse, { to, m ->
                if (m.getString("kind") == "answer" && m.optBoolean("done")) {
                    relay?.tellNear(to, m) { id, sealed, other -> f.sendNear(to, id, sealed, other) }
                } else relay?.tell(to, m)
            }, { m, ids -> relay?.sendFile(m, ids) })
                .also { browse = it }
            relay = Relay(g, prefs.getString("last-seen", null), save, ::connectionChanged, ::receive, { from, m, again ->
                if (!accepts(from, m)) f.discard(m.getString("file"))
                else f.receive(m, b.folder(from, m.optString("dir").takeIf { m.has("dir") }), again)
            }, { from, m ->
                when (m.getString("kind")) {
                    "lan" -> m.getJSONArray("urls").let { a -> f.setAddresses(from, List(a.length()) { a.getString(it) }) }
                    // This phone does not accept connections, so only its own view counts.
                    "check" -> f.checkNear(from) { near ->
                        relay?.tell(from, JSONObject().put("kind", "route").put("lan", near).put("phone", true))
                    }
                    "route" -> f.checkNear(from) { near -> setWay(from, if (near) Way.LAN else Way.RELAY) }
                    "offer" -> if (accepts(from, m)) f.receiveDirectly(from, m, b.folder(from, m.optString("dir").takeIf { m.has("dir") })) { ok ->
                        relay?.tell(from, JSONObject().put("kind", "offered").put("file", m.getString("file")).put("ok", ok))
                    }
                    else -> b.receive(from, m)
                }
            })
                .also { it.connect() }
        }
        startForegroundService(Intent(this, SyncService::class.java))
    }

    fun observe(f: () -> Unit) { listeners += f; f() }
    fun forget(f: () -> Unit) { listeners -= f }
    private fun changed() = listeners.toList().forEach { it() }

    private fun receive(id: String, text: String) {
        getSystemService(ClipboardManager::class.java)
            .setPrimaryClip(ClipData.newPlainText("Titip", text))
        prefs.edit().putString("last-seen", id).apply()
    }

    private fun transferChanged(t: Transfer) {
        // Of the many parts of a folder, only the newest is worth showing.
        if (t.bundle) transfers = transfers.filter { it.id == t.id || !(it.bundle && it.name == t.name && it.finished) }
        transfers = if (transfers.any { it.id == t.id }) transfers.map { if (it.id == t.id) t else it }
            else (listOf(t) + transfers).take(30)
        browse?.transferChanged(t)
        Notifications.show(this, t)
        changed()
    }

    /** Sends files to one device, or to all others. [opened] is called when they can be read. */
    fun sendFiles(uris: List<Uri>, to: String?, opened: () -> Unit = {}) {
        start()
        val f = files
        val targets = fileTargets.map { it.id }
            .filter { to == null || it == to }
        if (f == null || targets.isEmpty() || uris.isEmpty()) {
            toast(if (uris.isEmpty()) "Nothing to send" else "No device to send to")
            return opened()
        }
        var left = uris.size
        for (u in uris) f.send(u, targets, { if (--left == 0) opened() }) { m, ids -> relay?.sendFile(m, ids) }
    }

    fun send(text: String?) {
        if (text.isNullOrEmpty()) return toast("No text to send")
        if (text.toByteArray().size > MAX_TEXT_BYTES) return toast("Too large to send")
        start()
        val r = relay ?: return toast("Pair Titip with your computer first")
        if (group?.let { g -> g.peers.any { g.perm(it.id).clipboard } } != true) return toast("No device shares the clipboard with this phone")
        val slow = Runnable { toast("Offline: will send when connected") }
        main.postDelayed(slow, 4000)
        r.send(text) { ok ->
            main.removeCallbacks(slow)
            toast(if (ok) "Sent" else "The relay refused it")
        }
    }

    fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()
}
