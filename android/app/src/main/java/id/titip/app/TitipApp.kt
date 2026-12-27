package id.titip.app

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.widget.Toast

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

    var group: Group? = null
        private set

    override fun onCreate() {
        super.onCreate()
        group = prefs.getString("group", null)?.let(Group::parse)
    }

    /** Pairs with a new group, or unpairs if null. Call from the foreground. */
    fun pair(g: Group?) {
        relay?.stop()
        relay = null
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
            relay = Relay(g, prefs.getString("last-seen", null), save, ::changed, ::receive)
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

    fun send(text: String?) {
        if (text.isNullOrEmpty()) return toast("No text to send")
        if (text.toByteArray().size > MAX_TEXT_BYTES) return toast("Too large to send")
        start()
        val r = relay ?: return toast("Pair Titip with your computer first")
        val slow = Runnable { toast("Offline: will send when connected") }
        main.postDelayed(slow, 4000)
        r.send(text) { ok ->
            main.removeCallbacks(slow)
            toast(if (ok) "Sent" else "The relay refused it")
        }
    }

    fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()
}
