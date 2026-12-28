package id.titip.app

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import androidx.activity.compose.BackHandler
import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import org.json.JSONArray
import org.json.JSONObject

private const val PRESS_MS = 6_000L

/** Presses keys on one other device. */
class Control(val device: String, private val remote: Remote, private val way: () -> TitipApp.Way?) {
    enum class Part(val text: String) { SLIDES("Slides"), MEDIA("Media"), TOUCHPAD("Touchpad") }

    /** The app on the computer that gets the keys. */
    var app by mutableStateOf<String?>(null)
        private set
    /** Its keys have other names. */
    var windows by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var part by mutableStateOf(Part.SLIDES)
        private set
    /** When the talk began, in the time of [SystemClock.elapsedRealtime]. */
    var began by mutableStateOf<Long?>(null)
        private set
    /** When it ended or was paused. The time stays visible then. */
    var ended by mutableStateOf<Long?>(null)
        private set

    private val main = Handler(Looper.getMainLooper())
    private val look = Runnable { look() }
    private val flush = Runnable { flush() }
    /** What the fingers did since the last message. Only one is on its way at a time, so nothing overtakes. */
    private val acts = mutableListOf<Array<Any>>()
    private var busy = false
    private var lastSent = 0L

    init { look() }

    fun stop() = main.removeCallbacksAndMessages(null)

    fun show(p: Part) {
        if (p == part) return
        part = p
        error = null // each part has its own permission
        look()
    }

    private fun look() { if (part != Part.TOUCHPAD) press("hello") else if (busy) lookLater() else send(JSONArray()) }

    /** Another app can come to the front, and the permission can be given meanwhile. A finger that holds something also has to show that it is still there. */
    private fun lookLater() {
        main.removeCallbacks(look)
        main.postDelayed(look, 5000)
    }

    /** Something for the pointer or the keyboard of the computer, as in PROTOCOL.md. */
    fun act(vararg a: Any) {
        val last = acts.lastOrNull()
        if ((a[0] == "move" || a[0] == "scroll") && last?.get(0) == a[0]) {
            for (i in 1..2) last[i] = last[i] as Float + a[i] as Float
        } else if (a[0] == "type" && last?.get(0) == "type") last[1] = "${last[1]}${a[1]}"
        else acts += arrayOf(*a)
        flush()
    }

    private fun flush() {
        main.removeCallbacks(flush)
        if (busy || acts.isEmpty()) return
        val wait = lastSent + (if (way() == TitipApp.Way.LAN) 12 else 40) - SystemClock.elapsedRealtime()
        if (wait > 0) return Unit.also { main.postDelayed(flush, wait) }
        val a = JSONArray()
        for (x in acts) a.put(JSONArray(x.map { if (it is Float) Math.round(it * 10) / 10.0 else it }))
        acts.clear()
        send(a)
    }

    private fun send(a: JSONArray) {
        busy = true
        lastSent = SystemClock.elapsedRealtime()
        remote.ask(device, JSONObject().put("what", "control").put("key", "pointer").put("acts", a), PRESS_MS) { m ->
            busy = false
            if (part == Part.TOUCHPAD) heard(m)
            // What was meant for a screen that did not react would only surprise later.
            if (m.has("error")) acts.clear() else flush()
        }
        lookLater()
    }

    private fun heard(a: JSONObject) {
        error = a.optString("error").ifEmpty { null }
        if (a.has("app")) {
            app = a.getString("app").ifEmpty { null }
            windows = a.optBoolean("windows")
        }
    }

    fun press(key: String) {
        val now = SystemClock.elapsedRealtime()
        val stops = key == "end" && began != null && ended == null
        when {
            key == "start" || (key == "resume" && began == null) -> startTimer()
            // The time in between was not part of the talk.
            key == "resume" -> continueTimer()
            stops -> ended = now
        }
        remote.ask(device, JSONObject().put("what", "control").put("key", key), PRESS_MS) { a ->
            // The talk goes on if the computer did not press the key.
            if (stops && a.has("error") && ended == now) ended = null
            if (part != Part.TOUCHPAD || key != "hello") heard(a)
        }
        lookLater()
    }

    fun startTimer() { began = SystemClock.elapsedRealtime(); ended = null }
    fun pauseTimer() { if (began != null && ended == null) ended = SystemClock.elapsedRealtime() }
    fun continueTimer() { ended?.let { began = began!! + SystemClock.elapsedRealtime() - it; ended = null } }
    fun resetTimer() { began = null; ended = null }

    /** The volume buttons of the phone. */
    fun volumeKey(up: Boolean, repeat: Int) {
        if (part == Part.MEDIA) { if (repeat % 3 == 0) press(if (up) "louder" else "quieter") }
        else if (repeat == 0) press(if (up) "previous" else "next")
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun ControlScreen(x: Control, name: String, way: TitipApp.Way?, close: () -> Unit) {
    val view = LocalView.current
    BackHandler(onBack = close)
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
    TitipTheme {
        Scaffold(topBar = {
            TopAppBar(
                title = {
                    Heading(name) { Route(way, x.app?.let { "$it is in front" }) }
                },
                navigationIcon = { IconButton(close) { Symbol(R.drawable.ic_back, "Back") } },
            )
        }) { inner ->
            Column(Modifier.fillMaxSize().padding(inner).imePadding().padding(horizontal = 16.dp, vertical = 8.dp),
                Arrangement.spacedBy(12.dp), Alignment.CenterHorizontally) {
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    Control.Part.entries.forEachIndexed { i, p ->
                        SegmentedButton(x.part == p, { x.show(p) }, SegmentedButtonDefaults.itemShape(i, 3), icon = {}) { Text(p.text) }
                    }
                }
                x.error?.let {
                    Surface(Modifier.fillMaxWidth(), RoundedCornerShape(24.dp), MaterialTheme.colorScheme.errorContainer) {
                        Row(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
                            Symbol(R.drawable.ic_warning, null)
                            Text(it, style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                }
                when (x.part) { Control.Part.SLIDES -> Slides(x); Control.Part.MEDIA -> Media(x); Control.Part.TOUCHPAD -> Touchpad(x) }
                if (!WindowInsets.isImeVisible) Text(if (x.part == Control.Part.MEDIA) "The volume buttons of this phone change the volume of the computer."
                    else "The volume buttons of this phone change slides too: down for next, up for back.",
                    Modifier.padding(bottom = 8.dp), MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center, style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@Composable
private fun ColumnScope.Slides(x: Control) {
    Clock(x)
    Key(x, "next", "Next", R.drawable.ic_right, Modifier.fillMaxWidth().weight(3f), true, 56.dp)
    Key(x, "previous", "Previous", R.drawable.ic_left, Modifier.fillMaxWidth().weight(1.2f), size = 36.dp)
    Row(Modifier.fillMaxWidth().height(60.dp), Arrangement.spacedBy(8.dp)) {
        for ((key, text) in listOf("start" to "Start", "resume" to "Resume", "black" to "Black", "end" to "End")) {
            Key(x, key, text, null, Modifier.weight(1f).fillMaxHeight())
        }
    }
}

@Composable
private fun ColumnScope.Media(x: Control) {
    Key(x, "play", "Play or pause", R.drawable.ic_play_pause, Modifier.fillMaxWidth().weight(2f), true, 64.dp)
    Row(Modifier.fillMaxWidth().weight(1f), Arrangement.spacedBy(12.dp)) {
        Key(x, "previous-track", "Previous track", R.drawable.ic_track_previous, Modifier.weight(1f).fillMaxHeight(), size = 36.dp)
        Key(x, "next-track", "Next track", R.drawable.ic_track_next, Modifier.weight(1f).fillMaxHeight(), size = 36.dp)
    }
    Row(Modifier.fillMaxWidth().weight(1f), Arrangement.spacedBy(12.dp)) {
        Key(x, "mute", "Mute", R.drawable.ic_mute, Modifier.weight(1f).fillMaxHeight(), size = 32.dp)
        Key(x, "quieter", "Volume down", R.drawable.ic_quieter, Modifier.weight(1f).fillMaxHeight(), size = 32.dp)
        Key(x, "louder", "Volume up", R.drawable.ic_louder, Modifier.weight(1f).fillMaxHeight(), size = 32.dp)
    }
}

/** A large button, shown with a symbol or with its text. */
@Composable
private fun Key(x: Control, key: String, text: String, @DrawableRes icon: Int?, modifier: Modifier, strong: Boolean = false, size: Dp = 24.dp) {
    val view = LocalView.current
    val c = MaterialTheme.colorScheme
    Button({ view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP); x.press(key) },
        modifier.semantics { contentDescription = text }, shape = RoundedCornerShape(24.dp),
        contentPadding = PaddingValues(4.dp),
        colors = if (strong) ButtonDefaults.buttonColors() else ButtonDefaults.buttonColors(c.secondaryContainer, c.onSecondaryContainer)) {
        if (icon != null) Icon(painterResource(icon), null, Modifier.size(size))
        else Text(text, style = MaterialTheme.typography.titleMedium, maxLines = 1)
    }
}

/** How long the talk has taken. */
@Composable
private fun Clock(x: Control) {
    val began = x.began
    var now by remember { mutableStateOf(SystemClock.elapsedRealtime()) }
    val ended = x.ended
    LaunchedEffect(began, ended) {
        while (began != null && ended == null) { now = SystemClock.elapsedRealtime(); delay(250) }
    }
    val s = if (began == null) 0 else maxOf(0, (ended ?: now) - began) / 1000
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(if (s < 3600) "%d:%02d".format(s / 60, s % 60) else "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60),
            style = MaterialTheme.typography.headlineMedium)
        Spacer(Modifier.width(8.dp))
        if (began == null) TextButton(x::startTimer) { Text("Start timer") }
        else {
            if (ended == null) TextButton(x::pauseTimer) { Text("Pause") } else TextButton(x::continueTimer) { Text("Continue") }
            TextButton(x::resetTimer) { Text("Reset") }
        }
    }
}
