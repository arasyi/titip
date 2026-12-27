package id.titip.app

import android.graphics.BitmapFactory
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import java.io.File

/** What was sent and received last. A tap puts it on the clipboard again. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HistoryScreen(app: TitipApp, state: UiState, close: () -> Unit) {
    var clearing by remember { mutableStateOf(false) }
    BackHandler(onBack = close)
    // The times go on while somebody looks at them.
    val now by produceState(System.currentTimeMillis(), state.clips) { while (true) { value = System.currentTimeMillis(); delay(20_000) } }
    TitipTheme {
        Scaffold(topBar = {
            TopAppBar({ Heading("Clipboard history") { Text("Kept only on this phone") } },
                navigationIcon = { IconButton(close) { Symbol(R.drawable.ic_back, "Back") } },
                actions = { if (state.clips.isNotEmpty()) TextButton({ clearing = true }) { Text("Clear") } })
        }) { inner ->
            if (state.clips.isEmpty()) Box(Modifier.fillMaxSize().padding(inner), Alignment.Center) {
                if (state.history) Blank(R.drawable.ic_clipboard, "Nothing here yet", "Texts and pictures you send or receive appear here. Passwords are left out.")
                else Blank(R.drawable.ic_clipboard, "The history is off", "Turn it on to find what you copied before.") {
                    FilledTonalButton({ app.keepHistory(true) }) { Text("Turn on") }
                }
            } else LazyColumn(Modifier.fillMaxSize().padding(top = inner.calculateTopPadding()), verticalArrangement = Arrangement.spacedBy(2.dp),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = inner.calculateBottomPadding() + 16.dp)) {
                itemsIndexed(state.clips, { _, c -> c.id }) { i, c ->
                    val (top, bottom) = (if (i == 0) 24.dp else 0.dp) to (if (i == state.clips.lastIndex) 24.dp else 0.dp)
                    Copied(c, now, app, state, Modifier.animateItem().clip(RoundedCornerShape(top, top, bottom, bottom)))
                }
            }
        }
        if (clearing) Confirm("Clear the history?", "It is deleted on this phone only. Your other devices keep theirs.",
            "Clear", { clearing = false }, true) { app.clearHistory() }
    }
}

@Composable
private fun Copied(c: Clip, now: Long, app: TitipApp, state: UiState, modifier: Modifier) {
    val context = LocalContext.current
    val colors = MaterialTheme.colorScheme
    var menu by remember { mutableStateOf(false) }
    val from = (if (c.from.isEmpty()) "Sent from here" else "From ${c.from}") + ", " + since(c.at, now)
    Row(modifier.fillMaxWidth().background(colors.surfaceContainer).clickable(onClickLabel = "Copy") { app.copyAgain(c) }
        .padding(start = 16.dp, end = 4.dp, top = 12.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        if (c.picture != null) Small(File(app.history.dir, c.picture.file)) else Badge(R.drawable.ic_clipboard)
        Column(Modifier.weight(1f).padding(horizontal = 16.dp)) {
            Text(c.text?.trim() ?: "Picture", maxLines = 3, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
            Text(if (c.picture == null) from else "${c.picture.width} × ${c.picture.height}, ${Formatter.formatShortFileSize(context, c.picture.size)}\n$from",
                Modifier.padding(top = 2.dp), colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
        }
        Box {
            IconButton({ menu = true }) { Symbol(R.drawable.ic_more, "More", tint = colors.onSurfaceVariant) }
            DropdownMenu(menu, { menu = false }) {
                fun act(f: () -> Unit) = { menu = false; f() }
                fun send(to: String?) = act { if (c.text != null) app.send(c.text, to) else c.picture?.let { app.send(it, to) } }
                DropdownMenuItem({ Text("Copy") }, act { app.copyAgain(c) })
                if (state.sharing && state.devices.size > 1) DropdownMenuItem({ Text("Send to shared clipboard") }, send(null))
                for (d in state.devices) DropdownMenuItem({ Text("Send to ${d.name}") }, send(d.id))
                HorizontalDivider()
                DropdownMenuItem({ Text("Delete") }, act { app.forget(c) })
            }
        }
    }
}

fun since(at: Long, now: Long): String = if (now - at < DateUtils.MINUTE_IN_MILLIS) "just now"
    else DateUtils.getRelativeTimeSpanString(at, now, DateUtils.MINUTE_IN_MILLIS).toString()

@Composable
private fun Small(file: File) {
    val picture by produceState<ImageBitmap?>(null, file) { value = withContext(Dispatchers.IO) { load(file) } }
    Box(Modifier.size(88.dp, 66.dp).clip(RoundedCornerShape(12.dp)).background(MaterialTheme.colorScheme.surfaceContainerHighest), Alignment.Center) {
        picture?.let { Image(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop) }
    }
}

/** Reads a picture at about the size it is shown in. */
private fun load(file: File): ImageBitmap? {
    val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(file.path, o)
    var by = 1
    while (minOf(o.outWidth, o.outHeight) / (by * 2) >= 240) by *= 2
    return BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = by })?.asImageBitmap()
}
