package id.titip.app

import android.os.SystemClock
import android.view.HapticFeedbackConstants
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChangeIgnoreConsumed
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import java.text.BreakIterator
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** A tap this soon after another one belongs to it. */
private const val AGAIN_MS = 280L
private const val TAP_MS = 300L

/** What the fingers do, told to [act] in the words of PROTOCOL.md. */
private fun Modifier.fingers(tapped: () -> Unit, act: (Array<Any>) -> Unit) = pointerInput(Unit) {
    var lastTap = 0L
    var taps = 0
    awaitEachGesture {
        val first = awaitFirstDown()
        val again = first.uptimeMillis - lastTap < AGAIN_MS
        var way = Offset.Zero
        var most = 1
        var moved = false
        var dragging = false
        try {
            while (true) {
                val e = awaitPointerEvent()
                val on = e.changes.filter { it.pressed && it.previousPressed }
                most = maxOf(most, e.changes.count { it.pressed })
                e.changes.forEach { it.consume() }
                if (e.changes.none { it.pressed }) {
                    if (!moved && e.changes[0].uptimeMillis - first.uptimeMillis < TAP_MS) {
                        tapped()
                        if (most > 1) act(arrayOf("click", "right", 1)) else {
                            taps = if (again) minOf(taps + 1, 3) else 1
                            lastTap = e.changes[0].uptimeMillis
                            act(arrayOf("click", "left", taps))
                        }
                    }
                    break
                }
                if (on.isEmpty()) continue
                val by = on.fold(Offset.Zero) { a, c -> a + c.positionChangeIgnoreConsumed() } / on.size.toFloat() / density
                way += by
                if (!moved && way.getDistance() > 4) {
                    moved = true
                    // A tap, and then a finger that stays and moves: this drags.
                    if (again && most == 1) { dragging = true; tapped(); act(arrayOf("down")) }
                }
                if (!moved || by == Offset.Zero) continue
                if (most == 1) {
                    // Slow fingers are precise, and fast ones cross the screen.
                    val speed = by.getDistance() / maxOf(1, on[0].uptimeMillis - on[0].previousUptimeMillis)
                    val gain = 1.1f + minOf(speed * 1.8f, 3.2f)
                    act(arrayOf("move", by.x * gain, by.y * gain))
                } else if (on.size > 1) act(arrayOf("scroll", by.x * 2, by.y * 2))
            }
        } finally { if (dragging) act(arrayOf("up")) }
    }
}

/** Keys that are held together with another one. */
enum class Modifiers(val key: String, val text: String, val windows: String) {
    CONTROL("control", "Ctrl", "Ctrl"), OPTION("option", "Option", "Alt"), COMMAND("command", "Cmd", "Win"), SHIFT("shift", "Shift", "Shift")
}

/** Stands at the start of the field, because a keyboard does not say that somebody deletes in an empty one. */
private const val START = "\u200B"
private const val LATE_MS = 700

/** Turns what happens to a text field into keys, at once. */
class Typing(private val act: (Array<out Any>) -> Unit) {
    private val empty = TextFieldValue(START, TextRange(1))
    var field by mutableStateOf(empty)
        private set
    /** True if it stays until it is turned off, instead of only for the next key. */
    val held = mutableStateMapOf<Modifiers, Boolean>()
    private val text get() = field.text.replace(START, "")
    /** What was in the field when it was emptied. Some keyboards finish their last word only then, and bring it back. */
    private var before = ""
    private var emptied = 0L

    fun clear(was: String = text) {
        if (was.isNotEmpty()) { before = was; emptied = SystemClock.elapsedRealtime() }
        field = empty
    }

    fun hold(m: Modifiers) {
        clear()
        when (held[m]) { null -> held[m] = false; false -> held[m] = true; true -> held.remove(m) }
    }

    private fun together(): List<String> = Modifiers.entries.filter { it in held }.map { it.key }
        .also { held.entries.filter { !it.value }.map { it.key }.forEach(held::remove) }

    /** A key or a click. What was typed before is then somewhere else. */
    fun press(a: Array<out Any>) {
        clear()
        act(if (a[0] == "press" || a[0] == "click") together().let { if (it.isEmpty()) a else arrayOf(*a, it) } else a)
    }

    fun change(new: TextFieldValue) {
        val all = new.text.replace(START, "")
        if (SystemClock.elapsedRealtime() - emptied > LATE_MS) before = ""
        val now = if (before.isNotEmpty()) all.removePrefix(before) else all
        if (START !in new.text && now == text) act(arrayOf("press", "delete")) // nothing here to delete, but maybe there
        val (gone, added) = edits(text, now)
        repeat(gone) { act(arrayOf("press", "delete")) }
        if (added.isNotEmpty() && held.isNotEmpty()) {
            val first = letters(added)[0]
            act(arrayOf("press", if (first == " ") "space" else first.lowercase(), together()))
            added.drop(first.length).let { if (it.isNotEmpty()) act(arrayOf("type", it)) }
            return clear(all)
        }
        if (added.isNotEmpty()) act(arrayOf("type", added))
        field = if (START in new.text && now == all) new else TextFieldValue(START + now, TextRange(1 + now.length))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ColumnScope.Touchpad(x: Control) {
    val view = LocalView.current
    val c = MaterialTheme.colorScheme
    val typing = remember(x) { Typing { x.act(*it) } }
    LaunchedEffect(x.error) { if (x.error != null) typing.clear() }
    val tick = { view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP); Unit }
    Box(Modifier.fillMaxWidth().weight(1f).clip(RoundedCornerShape(24.dp)).background(c.surfaceContainerHigh)
        .semantics { contentDescription = "Touchpad" }.fingers(tick) { if (it[0] == "move" || it[0] == "scroll") x.act(*it) else typing.press(it) },
        contentAlignment = Alignment.Center) {
        Text("Tap to click, with two fingers for a right click.\nMove two fingers to scroll.\nTap, then hold and move to drag.",
            Modifier.padding(24.dp), c.onSurfaceVariant, textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyMedium)
    }
    @Composable
    fun Key(modifier: Modifier, text: String, label: String, vararg act: Any) = Pressed(modifier, text, label, c.secondaryContainer, c.onSecondaryContainer, true) {
        tick(); typing.press(act)
    }
    // The keys and the field are only there while somebody types, so that the fingers have more room otherwise.
    var open by rememberSaveable { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    val shown = WindowInsets.isImeVisible
    var was by remember { mutableStateOf(false) }
    LaunchedEffect(open) { if (open) focus.requestFocus() }
    LaunchedEffect(shown) { if (was && !shown) open = false; was = shown }
    Row(Modifier.fillMaxWidth().height(52.dp), Arrangement.spacedBy(8.dp)) {
        Key(Modifier.weight(1f), "Left", "Left click", "click", "left", 1)
        FilledTonalIconButton({ tick(); typing.clear(); open = !open }, Modifier.fillMaxHeight().width(64.dp), shape = RoundedCornerShape(16.dp),
            colors = if (open) IconButtonDefaults.filledTonalIconButtonColors(c.primary, c.onPrimary) else IconButtonDefaults.filledTonalIconButtonColors()) {
            Symbol(R.drawable.ic_keyboard, if (open) "Close the keyboard" else "Open the keyboard")
        }
        Key(Modifier.weight(1f), "Right", "Right click", "click", "right", 1)
    }
    if (!open) return
    val keys = Modifier.fillMaxWidth().height(40.dp)
    Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(6.dp)) {
        Row(keys, Arrangement.spacedBy(6.dp)) {
            @Composable
            fun Hold(m: Modifiers) {
                val on = typing.held[m]
                val text = if (x.windows) m.windows else m.text
                Pressed(Modifier.weight(1f).semantics { stateDescription = when (on) { null -> "Off"; false -> "For the next key"; true -> "On" } }, text, "$text key",
                    when (on) { null -> c.surfaceContainerHighest; false -> c.primaryContainer; true -> c.primary },
                    when (on) { null -> c.onSurface; false -> c.onPrimaryContainer; true -> c.onPrimary }, false) { tick(); typing.hold(m) }
            }
            Key(Modifier.weight(1f), "Esc", "Escape key", "press", "escape")
            Key(Modifier.weight(1f), "Tab", "Tab key", "press", "tab")
            for (m in listOf(Modifiers.CONTROL, Modifiers.OPTION, Modifiers.COMMAND, Modifiers.SHIFT)) Hold(m)
        }
        Row(keys, Arrangement.spacedBy(6.dp)) {
            for ((text, name) in listOf("←" to "left", "↑" to "up", "↓" to "down", "→" to "right")) Key(Modifier.weight(1f), text, "Arrow $name", "press", name)
            for ((text, name) in listOf("Home" to "home", "End" to "end", "PgUp" to "page-up", "PgDn" to "page-down")) Key(Modifier.weight(1.2f), text, "$text key", "press", name)
        }
    }
    OutlinedTextField(typing.field, typing::change, Modifier.fillMaxWidth().focusRequester(focus).semantics { contentDescription = "Keyboard" },
        label = { Text("Type on ${x.app ?: "the computer"}", maxLines = 1) }, singleLine = true, shape = RoundedCornerShape(24.dp),
        // What a keyboard corrects by itself is not welcome in a terminal.
        keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Go),
        keyboardActions = KeyboardActions(onGo = { typing.press(arrayOf("press", "return")) }))
}

/** A key that repeats while it is held, and does nothing when somebody only swipes across it. */
@Composable
private fun Pressed(modifier: Modifier, text: String, label: String, back: Color, front: Color, repeats: Boolean, act: () -> Unit) {
    val now by rememberUpdatedState(act)
    val scope = rememberCoroutineScope()
    var down by remember { mutableStateOf(false) }
    Box(modifier.fillMaxHeight().clip(RoundedCornerShape(16.dp)).background(if (down) front.copy(alpha = 0.16f).compositeOver(back) else back)
        .semantics(mergeDescendants = true) { contentDescription = label; role = Role.Button; onClick { now(); true } }
        .pointerInput(repeats) {
            detectTapGestures(onPress = {
                down = true
                var many = false
                val job = if (repeats) scope.launch { delay(400); many = true; while (true) { now(); delay(70) } } else null
                val done = tryAwaitRelease()
                job?.cancel()
                down = false
                if (done && !many) now()
            })
        }.padding(horizontal = 4.dp), contentAlignment = Alignment.Center) {
        Box(Modifier.clearAndSetSemantics {}) { Label(text, MaterialTheme.typography.labelLarge.copy(color = front)) }
    }
}

private fun letters(s: String): List<String> {
    val b = BreakIterator.getCharacterInstance().apply { setText(s) }
    return generateSequence(b.first()) { b.next().takeIf { it != BreakIterator.DONE } }.zipWithNext { a, z -> s.substring(a, z) }.toList()
}

/** How many letters to delete at the end of [old], and what to type then, to get [new]. Keyboards also change words that are already there. */
internal fun edits(old: String, new: String): Pair<Int, String> {
    val (a, b) = letters(old) to letters(new)
    val same = a.zip(b).takeWhile { it.first == it.second }.size
    return a.size - same to b.drop(same).joinToString("")
}
