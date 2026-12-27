package id.titip.app

import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import androidx.activity.compose.BackHandler
import androidx.annotation.DrawableRes
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import org.json.JSONObject

private const val PRESS_MS = 6_000L

/** Presses keys on one other device. */
class Control(val device: String, private val remote: Remote) {
    /** The app on the computer that gets the keys. */
    var app by mutableStateOf<String?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var media by mutableStateOf(false)
    /** When the talk began, in the time of [SystemClock.elapsedRealtime]. */
    var began by mutableStateOf<Long?>(null)

    private val main = Handler(Looper.getMainLooper())
    private val look = Runnable { press("hello") }

    init { press("hello") }

    fun stop() = main.removeCallbacksAndMessages(null)

    fun press(key: String) {
        if (key == "start" || (key == "resume" && began == null)) began = SystemClock.elapsedRealtime()
        remote.ask(device, JSONObject().put("what", "control").put("key", key), PRESS_MS) { a ->
            error = a.optString("error").ifEmpty { null }
            if (a.has("app")) app = a.getString("app").ifEmpty { null }
        }
        // Another app can come to the front, and the permission can be given meanwhile.
        main.removeCallbacks(look)
        main.postDelayed(look, 5000)
    }

    /** The volume buttons of the phone. */
    fun volumeKey(up: Boolean, repeat: Int) {
        if (media) { if (repeat % 3 == 0) press(if (up) "louder" else "quieter") }
        else if (repeat == 0) press(if (up) "previous" else "next")
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ControlScreen(x: Control, name: String, way: TitipApp.Way?, close: () -> Unit) {
    val context = LocalContext.current
    val view = LocalView.current
    BackHandler(onBack = close)
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
    MaterialTheme(if (isSystemInDarkTheme()) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)) {
        Scaffold(topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleLarge)
                        Text(listOfNotNull(way?.text, x.app?.let { "$it is in front" }).joinToString(", "),
                            maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                },
                navigationIcon = { IconButton(close) { Icon(painterResource(R.drawable.ic_back), "Back", Modifier.size(24.dp)) } },
            )
        }) { inner ->
            Column(Modifier.fillMaxSize().padding(inner).padding(horizontal = 20.dp, vertical = 8.dp),
                Arrangement.spacedBy(12.dp), Alignment.CenterHorizontally) {
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                    SegmentedButton(!x.media, { x.media = false }, SegmentedButtonDefaults.itemShape(0, 2)) { Text("Slides") }
                    SegmentedButton(x.media, { x.media = true }, SegmentedButtonDefaults.itemShape(1, 2)) { Text("Media") }
                }
                x.error?.let {
                    Surface(Modifier.fillMaxWidth(), RoundedCornerShape(20.dp), MaterialTheme.colorScheme.errorContainer) {
                        Text(it, Modifier.padding(16.dp), style = MaterialTheme.typography.bodyMedium)
                    }
                }
                if (x.media) Media(x) else Slides(x)
                Text(if (x.media) "The volume buttons of this phone change the volume of the computer."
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
        modifier.semantics { contentDescription = text }, shape = RoundedCornerShape(28.dp),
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
    LaunchedEffect(began) {
        while (began != null) { now = SystemClock.elapsedRealtime(); delay(250) }
    }
    val s = if (began == null) 0 else maxOf(0, now - began) / 1000
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(if (s < 3600) "%d:%02d".format(s / 60, s % 60) else "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60),
            style = MaterialTheme.typography.headlineMedium)
        Spacer(Modifier.width(8.dp))
        TextButton({ x.began = if (began == null) SystemClock.elapsedRealtime() else null }) {
            Text(if (began == null) "Start timer" else "Reset timer")
        }
    }
}
