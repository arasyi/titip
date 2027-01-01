package id.titip.app

import java.util.concurrent.TimeUnit
import java.util.concurrent.CountDownLatch
import android.provider.DocumentsContract
import android.media.MediaScannerConnection
import android.os.Environment
import android.app.Application
import android.app.UiModeManager
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.BatteryManager
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.util.Log
import android.widget.Toast
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.FileProvider
import org.json.JSONObject
import java.io.File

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

    /** Light, dark, or like the phone. Android remembers it for the app, too, and applies it everywhere in it. */
    var theme: Theme
        get() = Theme.entries.getOrElse(ui.getInt("theme", 0)) { Theme.AUTO }
        set(v) {
            ui.edit().putInt("theme", v.ordinal).apply()
            getSystemService(UiModeManager::class.java).setApplicationNightMode(v.mode)
            changed()
        }
    enum class Theme(val text: String, val mode: Int) {
        AUTO("Automatic", UiModeManager.MODE_NIGHT_AUTO), LIGHT("Light", UiModeManager.MODE_NIGHT_NO), DARK("Dark", UiModeManager.MODE_NIGHT_YES)
    }
    var relay: Relay? = null
        private set
    private var files: Files? = null
    private var browse: Browse? = null
    private var remote: Remote? = null

    val updates by lazy { Updates(this, ::changed, ::toast) }

    val history by lazy {
        History(this, ui.getBoolean("history", true)).apply { current = ui.getString("on-clipboard", null); sweep(0) }
    }

    /** What another device says about itself. */
    data class About(val battery: Int?, val plugged: Boolean, val ring: Boolean, val ringing: Boolean,
        /** A computer that can show notifications. */
        val notes: Boolean)
    var abouts = emptyMap<String, About>()
        private set

    val notes by lazy { Notes(this, { if (relay == null) emptyList() else noteTargets }) { to, id, m -> relay?.note(to, id, m) } }

    /** The computers that the user has chosen. Only my own ones count, and none if this phone is a guest. */
    val noteTargets get() = group?.takeIf { !it.isGuest && it.invite == null }?.peers.orEmpty().map { it.id }
        .filter { it in prefs.getStringSet("note-to", null).orEmpty() && !isGuest(it) }

    fun showNotes(device: String, on: Boolean) {
        val now = prefs.getStringSet("note-to", null).orEmpty()
        if (!on) notes.stop(device)
        prefs.edit().putStringSet("note-to", if (on) now + device else now - device).apply()
        sayHow(device)
        changed()
    }

    /** Whether the list of apps is on the screen. */
    var showSources by mutableStateOf(false)
    fun allowSource(source: String, on: Boolean) { notes.allow(source, on); changed() }
    fun allowOtherSources(on: Boolean) { notes.allowOthers(on); changed() }

    /** A computer asks for the notifications again when this has changed, because it can have missed some. */
    private var notesSince = System.currentTimeMillis()

    fun noteAccessChanged() {
        notesSince = System.currentTimeMillis()
        if (reachesOthers) noteTargets.forEach(::sayHow)
        changed()
    }

    /** A computer pressed a button of a notification, answered or dismissed it. */
    private fun note(from: String, m: JSONObject) {
        val late = kotlin.math.abs(System.currentTimeMillis() - m.getLong("ts")) > 120_000
        val answer = when {
            from !in noteTargets -> JSONObject().put("error", "This phone does not show its notifications there.")
            m.getJSONObject("ask").optString("do") == "list" -> notes.list(from)
            late -> JSONObject().put("error", "Nothing was done, because the clocks of the two devices differ.").put("now", System.currentTimeMillis())
            else -> notes.act(m.getString("req"), m.getJSONObject("ask"))
        }
        relay?.tell(from, JSONObject().put("kind", "answer").put("req", m.getString("req")).put("done", true).put("answer", answer))
    }

    val ringer by lazy { Ringer(this) { tellRinging(); changed() } }
    /** The devices that want to know when this phone stops ringing. */
    private val ringers = mutableSetOf<String>()

    private fun tellRinging() {
        ringers.forEach(::sayHow)
        if (ringer.by == null) ringers.clear()
    }

    /** Another device looks for this phone. Only my own ones may do that. */
    private fun ring(from: String, m: JSONObject) {
        val late = kotlin.math.abs(System.currentTimeMillis() - m.getLong("ts")) > 120_000
        val answer = JSONObject()
        when {
            isGuest(from) || group?.isGuest == true -> answer.put("error", "This phone belongs to somebody else, so it does not ring for this device.")
            late -> answer.put("error", "It does not ring, because the clocks of the two devices differ.").put("now", System.currentTimeMillis())
            else -> {
                ringers += from
                if (m.getJSONObject("ask").optBoolean("on", true)) ringer.start(nameOf(from)) else ringer.stop()
                answer.put("ringing", ringer.by != null)
            }
        }
        relay?.tell(from, JSONObject().put("kind", "answer").put("req", m.getString("req")).put("done", true).put("answer", answer))
    }

    /** Lets another phone ring, or stops it. */
    fun ringOther(device: String, on: Boolean) {
        remote?.ask(device, JSONObject().put("what", "ring").put("on", on)) { a -> a.optString("error").ifEmpty { null }?.let(::toast) }
    }

    /** Tells a device how it is connected to this phone, and how this phone is. This phone does not accept connections, so only its own view counts. */
    private fun sayHow(to: String) {
        files?.checkNear(to) { near ->
            val m = JSONObject().put("kind", "route").put("lan", near).put("phone", true)
            group?.let { m.put("at", Group.addressId(it.relay)) }
            if (!isGuest(to) && group?.isGuest == false) {
                val b = registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
                val (level, of) = (b?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1) to (b?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100)
                if (level >= 0 && of > 0) m.put("battery", level * 100 / of).put("plugged", (b?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0) != 0)
                if (to in noteTargets && notes.listener != null) m.put("notes", true).put("since", notesSince)
                m.put("ring", true).put("ringing", ringer.by != null)
            }
            relay?.tell(to, m)
        }
    }

    /** Whether the history is on the screen. */
    var showHistory by mutableStateOf(false)

    fun keepHistory(on: Boolean) { ui.edit().putBoolean("history", on).apply(); history.set(on); changed() }
    fun forget(c: Clip) { history.remove(c.id); changed() }
    fun clearHistory() { history.clear(); changed() }

    /** The open file screen. Kept here, so that it survives a rotation. */
    var explorer by mutableStateOf<Explorer?>(null)
        private set

    fun explore(device: String?) {
        explorer?.stop()
        explorer = device?.let { d -> remote?.let { Explorer(this, d, it) } }
    }

    /** The open remote control. */
    var control by mutableStateOf<Control?>(null)
        private set

    fun control(device: String?) {
        control?.stop()
        control = device?.let { d -> remote?.let { Control(d, it) { ways[d] } } }
    }

    /** Devices that have keys to press. They say so when they answer. */
    val computers get() = prefs.getStringSet("computers", null).orEmpty().toSet()

    /** A file that the user wants to see as soon as it is here. */
    var toOpen: Transfer? = null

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
        if (on && device !in browsers) setReadonly(device, isGuest(device))
        browsers = if (on) browsers + device else browsers - device
    }

    /** Browsing devices that cannot change anything. */
    val lookers get() = prefs.getStringSet("readonly", null).orEmpty().toSet()

    fun setReadonly(device: String, on: Boolean) {
        prefs.edit().putStringSet("readonly", if (on) lookers + device else lookers - device).apply()
        changed()
    }

    val allowedBrowsers get() = browsers.filter(::mayBrowse).toSet()

    /** A device that manages this phone's files can always add some. */
    private fun accepts(from: String, m: JSONObject) =
        group?.perm(from)?.files == true || (m.has("dir") && mayBrowse(from) && from !in lookers) ||
            remote?.isWanted(from, m.optString("file")) == true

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
        if (reachesOthers) unanswered.toList().forEach { setWay(it, Way.OFFLINE) }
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
        if (reachesOthers) {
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

    private fun answered(from: String, m: JSONObject) {
        remote?.receive(from, m)
        if (watching && ways[from] == Way.OFFLINE && from !in unanswered) checkWays() // it is back
    }

    /** The state of the connection. */
    val status: Status? get() = relay?.status?.let {
        if ((it == Status.OFFLINE || it == Status.CONNECTING) && files?.isLocal == true) Status.LOCAL else it
    }

    /** Whether there is a way to other devices. */
    private val reachesOthers get() = status == Status.CONNECTED || status == Status.LOCAL

    private fun connectionChanged() {
        if (relay?.status == Status.CONNECTED) { updates.checkDaily(); remote?.connected() }
        relay?.let { files?.setOnline(it.status == Status.CONNECTED || it.status == Status.JOINING) }
        reachChanged()
    }

    private fun reachChanged() {
        val reaches = reachesOthers
        if (reaches && !wasConnected) {
            checkWays()
            if (notes.listener != null) noteAccessChanged()
        }
        wasConnected = reaches
        changed()
    }

    /** A computer nearby has come or gone, or its internet has. */
    private fun linkChanged() {
        val r = relay ?: return
        // If it has lost the internet, so has this phone, perhaps, and does not know it yet.
        if (r.status == Status.CONNECTED && group?.peers?.any { files?.isCutOff(it.id) == true } == true) r.check()
        r.goDirect()
        reachChanged()
    }

    /** The phone wakes up, or its network has changed. */
    fun wake() { files?.wake() }

    /** Newest first. */
    var transfers = emptyList<Transfer>()
        private set

    var group: Group? = null
        private set

    override fun onCreate() {
        super.onCreate()
        Notifications.createChannels(this)
        group = prefs.getString("group", null)?.let(Group::parse)
        ringer // makes alarms as loud as before, if Titip was ended while it rang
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
        explore(null)
        control(null)
        remote?.stop()
        remote = null
        toOpen = null
        transfers = emptyList()
        ways = emptyMap()
        abouts = emptyMap()
        ringer.stop()
        unanswered.clear()
        wasConnected = false
        stopService(Intent(this, SyncService::class.java))
        group = g
        prefs.edit().clear().putString("group", g?.json()).apply()
        if (g != null) start() else changed()
    }

    val statusText get() = status?.text ?: "Not paired"

    /** Connects if paired. Call from the foreground, or from a receiver that may start services. */
    fun start() {
        val g = group ?: return
        if (relay == null) {
            val save = { prefs.edit().putString("group", g.json()).apply() }
            val f = Files(this, g, ::transferChanged, { from, m -> relay?.take(m.put("from", from), true) }, ::linkChanged).also { files = it }
            val b = Browse(this, f, ::mayBrowse, { it in lookers }, { to, m ->
                if (m.getString("kind") == "answer" && m.optBoolean("done")) {
                    relay?.tellNear(to, m) { id, sealed, other -> f.sendNear(to, id, sealed, other) }
                } else relay?.tell(to, m)
            }, { m, ids, news -> relay?.sendFile(m, ids, news) })
                .also { browse = it }
            Remote({ to, m ->
                relay?.tellNear(to, m) { id, sealed, other ->
                    val quick = m.optJSONObject("ask")?.optString("what") == "control"
                    f.askNear(to, id, sealed, quick, { a -> relay?.open(to, a)?.let { answered(to, it) } ?: other() }, other)
                }
            }, { to, m -> relay?.tell(to, m) }, ::transferChanged,
                Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), { publish(it) }).also { remote = it }
            relay = Relay(g, prefs.getString("last-seen", null), save, ::connectionChanged, ::receive, ::receivePicture, { from, m, again ->
                if (!accepts(from, m)) f.discard(m.getString("file"))
                else if (m.optBoolean("bundle") || remote?.isPart(from, m.getString("file")) == true) remote?.bundle(from, m, f, false) { }
                else f.receive(m, b.folder(from, m.optString("dir").takeIf { m.has("dir") }), again)
            }, { from, m ->
                when (m.getString("kind")) {
                    "lan" -> m.getJSONArray("urls").let { a -> f.setAddresses(from, List(a.length()) { a.getString(it) }) }
                    "check" -> sayHow(from)
                    "route" -> {
                        if (m.optBoolean("control") != from in computers) {
                            prefs.edit().putStringSet("computers", if (from in computers) computers - from else computers + from).apply()
                            changed()
                        }
                        val about = About(m.optInt("battery", -1).takeIf { it in 0..100 }, m.optBoolean("plugged"), m.optBoolean("ring"), m.optBoolean("ringing"), m.optBoolean("notes"))
                        if (abouts[from] != about) { abouts = abouts + (from to about); changed() }
                        f.checkNear(from) { near -> setWay(from, if (near) Way.LAN else Way.RELAY) }
                    }
                    "offer" -> if (accepts(from, m)) {
                        val answer = { ok: Boolean -> relay?.tell(from, JSONObject().put("kind", "offered").put("file", m.getString("file")).put("ok", ok)); Unit }
                        if (m.optBoolean("bundle") || remote?.isPart(from, m.getString("file")) == true) remote?.bundle(from, m, f, true, answer)
                        else f.receiveDirectly(from, m, b.folder(from, m.optString("dir").takeIf { m.has("dir") }), answer)
                    }
                    "answer", "progress", "refused" -> answered(from, m)
                    else -> when (m.optJSONObject("ask")?.optString("what")) {
                        "ring" -> ring(from, m)
                        "note" -> note(from, m)
                        else -> b.receive(from, m)
                    }
                }
            }, f)
                .also { it.connect() }
        }
        startForegroundService(Intent(this, SyncService::class.java))
    }

    fun observe(f: () -> Unit) { listeners += f; f() }
    fun forget(f: () -> Unit) { listeners -= f }
    private fun changed() = listeners.toList().forEach { it() }

    /** When the newest clip of each device was copied. A picture can take longer than what came after it. */
    private val latest = mutableMapOf<String, Long>()

    private fun isNewest(from: String, at: Long) = (at >= (latest[from] ?: 0)).also { if (it) latest[from] = at }

    private fun nameOf(device: String) = group?.peers?.find { it.id == device }?.name.orEmpty()

    private fun lastSeen(id: String) = prefs.edit().putString("last-seen", id).apply()

    private fun receive(id: String, from: String, m: JSONObject) {
        lastSeen(id)
        val (text, secret) = m.getString("text") to m.optBoolean("secret")
        if (isNewest(from, m.getLong("ts"))) copy(text, secret)
        if (!secret) history.add(nameOf(from), text, null)
        changed()
    }

    private fun receivePicture(id: String, from: String, m: JSONObject, wanted: Boolean, again: () -> Unit) {
        val offer = m.optBoolean("offer")
        fun answer(ok: Boolean) {
            if (offer) relay?.tell(from, JSONObject().put("kind", "offered").put("file", m.getString("file")).put("ok", ok))
        }
        val f = files
        if (!wanted || f == null) return answer(false)
        f.receivePicture(from, m, history.dir, { file ->
            answer(true)
            if (!offer) lastSeen(id) // the relay has another id for it than the offer had
            val p = file?.let(Picture::read) ?: return@receivePicture
            if (isNewest(from, m.getLong("ts"))) copy(p)
            history.add(nameOf(from), null, p)
            changed()
        }) { retry ->
            answer(false)
            if (retry && !offer) again()
        }
    }

    private fun copy(text: String, secret: Boolean = false) {
        val c = ClipData.newPlainText("Titip", text)
        // Keyboards and the preview of Android then do not show it.
        if (secret) c.description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
        onClipboard(null)
        getSystemService(ClipboardManager::class.java).setPrimaryClip(c)
    }

    private fun copy(p: Picture) {
        val uri = FileProvider.getUriForFile(this, "$packageName.clips", File(history.dir, p.file))
        onClipboard(p.file)
        getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newUri(contentResolver, "Titip", uri))
    }

    /** Remembers which picture other apps may still paste, also after a restart. */
    private fun onClipboard(file: String?) {
        history.current = file
        ui.edit().putString("on-clipboard", file).apply()
    }

    /** Puts something from the history on the clipboard again. */
    fun copyAgain(c: Clip) {
        if (c.text != null) copy(c.text) else c.picture?.let(::copy)
        history.add(c.from, c.text, c.picture)
        changed()
    }

    /** Makes a downloaded file or folder show up in other apps. Takes a moment. */
    private fun publish(f: File): Uri? {
        var uri: Uri? = null
        val scanned = CountDownLatch(1)
        MediaScannerConnection.scanFile(this, arrayOf(f.path), null) { _, u -> uri = u; scanned.countDown() }
        if (f.isDirectory) return DocumentsContract.buildDocumentUri(FOLDERS, "primary:${Environment.DIRECTORY_DOWNLOADS}/${f.name}")
        scanned.await(5, TimeUnit.SECONDS)
        return uri
    }

    fun cancel(t: Transfer) { if (t.job) remote?.cancel(t.id) else files?.cancel(t.id) }

    private fun transferChanged(t: Transfer) {
        if (t.bundle && t.incoming) return remote?.bundleChanged(t) ?: Unit
        // Of the many parts of a folder, only the newest is worth showing.
        if (t.bundle) transfers = transfers.filter { it.id == t.id || !(it.bundle && it.name == t.name && it.finished) }
        transfers = if (transfers.any { it.id == t.id }) transfers.map { if (it.id == t.id) t else it }
            else (listOf(t) + transfers).take(30)
        browse?.transferChanged(t)
        if (remote?.transferChanged(t) == true && explorer != null) toOpen = t
        Notifications.show(this, t)
        changed()
    }

    /**
     * Sends files to one device, or to all others, and there to the folder [dir] if it is given.
     * [opened] is called when they can be read.
     */
    fun sendFiles(uris: List<Uri>, to: String?, dir: String? = null, opened: () -> Unit = {}) {
        start()
        val f = files
        val targets = if (to != null && dir != null) listOf(to)
            else fileTargets.map { it.id }.filter { to == null || it == to }
        if (f == null || targets.isEmpty() || uris.isEmpty()) {
            toast(if (uris.isEmpty()) "Nothing to send" else "No device to send to")
            return opened()
        }
        var left = uris.size
        for (u in uris) f.send(u, targets, { if (--left == 0) opened() }) { m, ids, news ->
            relay?.sendFile(if (dir != null) m.put("dir", dir) else m, ids, news)
            // The other device needs a moment to fetch it; then show it.
            if (dir != null) for (ms in listOf(1500L, 5000L)) main.postDelayed({ explorer?.takeIf { it.device == to && it.picked.isEmpty() }?.refresh() }, ms)
        }
    }

    /** The devices that get a text by itself. */
    val clipTargets get() = group?.takeIf { it.invite == null }?.let { g -> g.peers.filter { g.perm(it.id).clipboard } }.orEmpty()

    /** Sends a text to the devices that share the clipboard, or to one device. Private ones are not kept anywhere. */
    fun send(text: String?, to: String? = null, secret: Boolean = false) {
        if (text.isNullOrEmpty()) return toast("Nothing to send")
        if (text.toByteArray().size > MAX_TEXT_BYTES) return toast("Too large to send")
        val r = sender(to) ?: return
        if (!secret) { history.add("", text, null); changed() }
        if (to == null) newClip()
        val m = JSONObject().put("kind", "clip").put("ts", System.currentTimeMillis()).put("text", text)
        if (secret) m.put("secret", true)
        val done = sent("Offline: will send when connected")
        if (to == null) r.send(m, done) else r.sendTo(to, m, done)
    }

    /** The same for a picture from the folder of the history. */
    fun send(p: Picture, to: String? = null, secret: Boolean = false) {
        val r = sender(to) ?: return
        val f = files ?: return
        if (!secret) { history.add("", null, p); changed() }
        val id = randomBytes(16).toHex()
        if (to == null) newClip()
        val (turn, at) = clips to System.currentTimeMillis()
        val done = sent("Still sending the picture…")
        f.sendPicture(File(history.dir, p.file), id, if (to != null) listOf(to) else clipTargets.map { it.id }) { m ->
            when {
                m == null -> { done(null); toast("The picture was not sent") }
                // Something else was sent in the meantime.
                to == null && turn != clips -> { done(null); if (!m.optBoolean("lan")) f.discard(id) }
                else -> {
                    m.put("kind", "image").put("ts", at).put("format", p.format).remove("name")
                    if (to != null) r.sendTo(to, m, done) else {
                        if (!m.optBoolean("lan")) kept = id
                        r.send(m, done)
                    }
                }
            }
        }
    }

    private fun sender(to: String?): Relay? {
        start()
        val r = relay ?: return null.also { toast("Pair Titip with your computer first") }
        if (to == null && clipTargets.isEmpty()) return null.also { toast("No device shares the clipboard with this phone") }
        return r
    }

    /** Tells the user how the sending goes, unless the result is null. */
    private fun sent(late: String): (Boolean?) -> Unit {
        val slow = Runnable { toast(late) }
        main.postDelayed(slow, 4000)
        return { ok ->
            main.removeCallbacks(slow)
            if (ok != null) toast(if (ok) "Sent" else "The relay refused it")
        }
    }

    private var clips = 0
    /** The last picture for the shared clipboard, if the relay has it. */
    private var kept: String? = null

    /** What was sent before is not wanted any more. */
    private fun newClip() {
        clips++
        kept?.let { files?.discard(it) }
        kept = null
    }

    /** Sends what an app has copied as a picture. Reads it first; [read] is called when that is done. */
    fun sendPicture(uri: Uri, to: String?, secret: Boolean, read: () -> Unit) {
        val dir = history.dir
        Thread {
            val got = try { takePicture(uri, dir) } catch (e: Exception) { Log.w("Titip", "cannot read a picture: $e"); null }
            main.post {
                if (got == null) toast("This picture cannot be sent") else send(got, to, secret)
                read()
            }
        }.start()
    }

    /** Copies a picture to [dir], as PNG or JPEG and not too large. */
    private fun takePicture(uri: Uri, dir: File): Picture? {
        val id = randomBytes(16).toHex()
        val part = File(dir, "$id.part")
        try {
            (contentResolver.openInputStream(uri) ?: return null).use { i -> part.outputStream().use { o ->
                val b = ByteArray(64 * 1024)
                var n = 0L
                while (true) { val r = i.read(b); if (r < 0) break; n += r; if (n > MAX_FILE) return null; o.write(b, 0, r) }
            } }
            val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(part.path, o)
            if (o.outWidth <= 0) return null
            val fits = part.length() <= MAX_IMAGE
            val file: File
            if (fits && o.outMimeType in listOf("image/png", "image/jpeg")) {
                file = File(dir, id + if (o.outMimeType == "image/png") ".png" else ".jpg")
                part.renameTo(file)
            } else {
                val b = ImageDecoder.decodeBitmap(ImageDecoder.createSource(part)) { d, _, _ -> d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE }
                val png = fits && b.hasAlpha()
                file = File(dir, id + if (png) ".png" else ".jpg")
                file.outputStream().use { b.compress(if (png) Bitmap.CompressFormat.PNG else Bitmap.CompressFormat.JPEG, 92, it) }
            }
            return Picture.read(file)
        } finally { part.delete() }
    }

    fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()
}
