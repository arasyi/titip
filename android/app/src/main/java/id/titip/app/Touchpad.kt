package id.titip.app

import android.view.HapticFeedbackConstants
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChangeIgnoreConsumed
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import java.text.BreakIterator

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

@Composable
fun ColumnScope.Touchpad(x: Control) {
    val view = LocalView.current
    val c = MaterialTheme.colorScheme
    var typed by remember { mutableStateOf(Nothing) }
    // After a click or another key, what was typed before is somewhere else.
    val other = { a: Array<out Any> -> typed = Nothing; x.act(*a) }
    LaunchedEffect(x.error) { if (x.error != null) typed = Nothing }
    val tick = { view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP); Unit }
    Box(Modifier.fillMaxWidth().weight(1f).clip(RoundedCornerShape(24.dp)).background(c.surfaceContainerHigh)
        .semantics { contentDescription = "Touchpad" }.fingers(tick) { if (it[0] == "move" || it[0] == "scroll") x.act(*it) else other(it) }, contentAlignment = Alignment.Center) {
        Text("Tap to click, with two fingers for a right click.\nMove two fingers to scroll.\nTap, then hold and move to drag.",
            Modifier.padding(24.dp), c.onSurfaceVariant, textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyMedium)
    }
    @Composable
    fun RowScope.Small(text: String, label: String, vararg act: Any) = FilledTonalButton({ tick(); other(act) },
        Modifier.weight(1f).fillMaxHeight().semantics { contentDescription = label }, shape = RoundedCornerShape(16.dp), contentPadding = PaddingValues(4.dp)) {
        Text(text, maxLines = 1)
    }
    Row(Modifier.fillMaxWidth().height(56.dp), Arrangement.spacedBy(8.dp)) {
        Small("Left", "Left click", "click", "left", 1)
        Small("Right", "Right click", "click", "right", 1)
    }
    Row(Modifier.fillMaxWidth().height(48.dp), Arrangement.spacedBy(8.dp)) {
        Small("Esc", "Escape key", "press", "escape")
        Small("Tab", "Tab key", "press", "tab")
        Small("Delete", "Delete key", "press", "delete")
        Small("Return", "Return key", "press", "return")
    }
    OutlinedTextField(typed, { new ->
        val now = new.text.replace(START, "")
        if (START !in new.text && now == typed.text.replace(START, "")) x.act("press", "delete") // nothing here to delete, but maybe there
        val (gone, added) = edits(typed.text.replace(START, ""), now)
        repeat(gone) { x.act("press", "delete") }
        if (added.isNotEmpty()) x.act("type", added)
        typed = if (START in new.text) new else TextFieldValue(START + now, TextRange(1 + now.length))
    }, Modifier.fillMaxWidth().semantics { contentDescription = "Keyboard" },
        label = { Text("Type on ${x.app ?: "the computer"}", maxLines = 1) }, singleLine = true, shape = RoundedCornerShape(24.dp),
        // What a keyboard corrects by itself is not welcome in a terminal.
        keyboardOptions = KeyboardOptions(KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Go),
        keyboardActions = KeyboardActions(onGo = { typed = Nothing; x.act("press", "return") }))
}

/** Stands at the start of the field, because a keyboard does not say that somebody deletes in an empty one. */
private const val START = "\u200B"
private val Nothing = TextFieldValue(START, TextRange(1))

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
