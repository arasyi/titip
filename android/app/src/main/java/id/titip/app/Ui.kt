package id.titip.app

import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.TextStyle
import androidx.compose.foundation.text.TextAutoSize
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

// The parts that all screens are made of, so that they look the same everywhere.

val Good = Color(0xFF22A06B)
val Slow = Color(0xFFE07A1F)
val Waiting = Color(0xFFE0A100)

/** The colors come from the wallpaper, like in the other apps of the phone. */
@Composable
fun TitipTheme(content: @Composable () -> Unit) {
    val context = LocalContext.current
    MaterialTheme(if (isSystemInDarkTheme()) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context), content = content)
}

@Composable
fun Symbol(@DrawableRes id: Int, label: String?, modifier: Modifier = Modifier, tint: Color = LocalContentColor.current) =
    Icon(painterResource(id), label, modifier.size(24.dp), tint)

/** A symbol on a colored round, for the things a list is about. */
@Composable
fun Badge(@DrawableRes icon: Int, bad: Boolean = false) {
    val c = MaterialTheme.colorScheme
    Box(Modifier.size(44.dp).clip(CircleShape).background(if (bad) c.errorContainer else c.primaryContainer),
        contentAlignment = Alignment.Center) {
        Symbol(icon, null, tint = if (bad) c.onErrorContainer else c.onPrimaryContainer)
    }
}

/** The symbol of a device. What it is, is only known once it has answered. */
fun kind(d: Device, computers: Set<String>, way: TitipApp.Way?) = when {
    d.id in computers -> R.drawable.ic_computer
    way == null || way == TitipApp.Way.OFFLINE -> R.drawable.ic_devices
    else -> R.drawable.ic_phone
}

/** Rows that belong together, below their title. */
@Composable
fun Section(title: String?, content: @Composable ColumnScope.() -> Unit) {
    if (title != null) Text(title, Modifier.padding(start = 16.dp, top = 24.dp, bottom = 8.dp),
        style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp)), Arrangement.spacedBy(2.dp), content = content)
}

@Composable
fun Line(modifier: Modifier = Modifier, start: @Composable () -> Unit, title: String, detail: (@Composable () -> Unit)? = null,
    lines: Int = 1, end: @Composable () -> Unit = {}) = Row(
    modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer).heightIn(min = 72.dp)
        .padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
    start()
    Column(Modifier.weight(1f).padding(horizontal = 16.dp)) {
        Text(title, maxLines = lines, overflow = if (lines == 1) TextOverflow.MiddleEllipsis else TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Normal)
        CompositionLocalProvider(LocalContentColor provides MaterialTheme.colorScheme.onSurfaceVariant) {
            ProvideTextStyle(MaterialTheme.typography.bodyMedium) { detail?.invoke() }
        }
    }
    end()
}

@Composable
fun Item(@DrawableRes icon: Int, title: String, detail: String? = null, modifier: Modifier = Modifier, end: @Composable () -> Unit = {}) =
    Line(modifier, { Symbol(icon, null, tint = MaterialTheme.colorScheme.onSurfaceVariant) }, title, detail?.let { { Text(it) } }, 2, end)

/** A label in a place of a fixed width. It gets smaller when the phone uses large text. */
@Composable
fun Label(text: String, style: TextStyle = LocalTextStyle.current) = Text(text, style = style, maxLines = 1, softWrap = false,
    autoSize = TextAutoSize.StepBased(8.sp, style.fontSize, 0.5.sp))

/** A setting that is on or off. A tap anywhere on it changes it. */
@Composable
fun Choice(@DrawableRes icon: Int, title: String, detail: String, on: Boolean, label: String, enabled: Boolean = true, set: (Boolean) -> Unit) {
    val now by rememberUpdatedState { if (enabled) set(!on) }
    Item(icon, title, detail, Modifier.pointerInput(Unit) { detectTapGestures { now() } }) {
        Switch(on, set, Modifier.semantics { contentDescription = label }, enabled = enabled)
    }
}

/** How a device is reached now. */
@Composable
fun Route(way: TitipApp.Way?, more: String? = null, modifier: Modifier = Modifier) = Row(modifier, verticalAlignment = Alignment.CenterVertically) {
    if (way != null) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(when (way) {
            TitipApp.Way.LAN -> Good
            TitipApp.Way.RELAY -> Slow
            TitipApp.Way.OFFLINE -> MaterialTheme.colorScheme.outline
        }))
        Spacer(Modifier.width(6.dp))
    }
    Text(listOfNotNull(way?.text, more).joinToString(", "), maxLines = 2, overflow = TextOverflow.Ellipsis)
}

/** The name of a screen, and one line about it. */
@Composable
fun Heading(title: String, below: (@Composable () -> Unit)?) = Column {
    Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleLarge)
    CompositionLocalProvider(LocalContentColor provides MaterialTheme.colorScheme.onSurfaceVariant) {
        ProvideTextStyle(MaterialTheme.typography.bodySmall) { below?.invoke() }
    }
}

/** What is shown where there is nothing else to show. */
@Composable
fun Blank(@DrawableRes icon: Int, title: String, text: String? = null, bad: Boolean = false, modifier: Modifier = Modifier,
    more: @Composable () -> Unit = {}) = Column(modifier.fillMaxWidth().padding(32.dp), Arrangement.Center, Alignment.CenterHorizontally) {
    Badge(icon, bad)
    Text(title, Modifier.padding(top = 16.dp), textAlign = TextAlign.Center, style = MaterialTheme.typography.titleMedium)
    if (text != null) Text(text, Modifier.padding(top = 4.dp).widthIn(max = 340.dp), MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyMedium)
    Spacer(Modifier.height(20.dp))
    more()
}

@Composable
fun Confirm(title: String, text: String, yes: String, close: () -> Unit, bad: Boolean = false, act: () -> Unit) {
    AlertDialog(
        onDismissRequest = close,
        title = { Text(title) },
        text = { Text(text) },
        confirmButton = { TextButton({ close(); act() }) { Text(yes, color = if (bad) MaterialTheme.colorScheme.error else Color.Unspecified) } },
        dismissButton = { TextButton(close) { Text("Cancel") } },
    )
}
