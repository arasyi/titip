package id.titip.app

import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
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
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.core.graphics.drawable.toBitmap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** The apps whose notifications may appear on computers. Those that have shown some come first. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SourcesScreen(app: TitipApp, close: () -> Unit) {
    BackHandler(onBack = close)
    val all by produceState<List<Notes.Source>?>(null) { value = withContext(Dispatchers.IO) { app.notes.sources() } }
    // Counts the changes, so that the switches are read again.
    var changes by remember { mutableIntStateOf(0) }
    TitipTheme {
        Scaffold(topBar = {
            TopAppBar({ Heading("Apps") { Text("Whose notifications your computers show") } },
                navigationIcon = { IconButton(close) { Symbol(R.drawable.ic_back, "Back") } })
        }) { inner ->
            val list = all
            if (list == null) Box(Modifier.fillMaxSize().padding(inner), Alignment.Center) { CircularProgressIndicator() }
            else LazyColumn(Modifier.fillMaxSize().padding(top = inner.calculateTopPadding()), verticalArrangement = Arrangement.spacedBy(2.dp),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = inner.calculateBottomPadding() + 16.dp)) {
                item {
                    val on = remember(changes) { app.notes.othersOn }
                    Section(null) {
                        Choice(R.drawable.ic_bell, "Apps you have not chosen", if (on) "Shown, also those you install later" else "Stay on this phone until you turn them on", on, "Apps you have not chosen") {
                            app.allowOtherSources(it); changes++
                        }
                    }
                    Text("Silent and ongoing notifications always stay on this phone, and so do all of them while Do Not Disturb is on.",
                        Modifier.padding(16.dp), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                }
                for ((title, part) in listOf("Have shown some" to list.filter { it.seen }, "All other apps" to list.filter { !it.seen })) if (part.isNotEmpty()) {
                    item { Text(title, Modifier.padding(start = 16.dp, top = 16.dp, bottom = 6.dp), MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.titleSmall) }
                    itemsIndexed(part, { _, s -> s.id }) { i, s ->
                        val on = remember(changes) { app.notes.isOn(s.id) }
                        val set = { now: Boolean -> app.allowSource(s.id, now); changes++ }
                        val (top, bottom) = (if (i == 0) 24.dp else 0.dp) to (if (i == part.lastIndex) 24.dp else 0.dp)
                        Line(Modifier.clip(RoundedCornerShape(top, top, bottom, bottom)).clickable { set(!on) }, { AppIcon(app.packageManager, s.id) }, s.name) {
                            Switch(on, { set(it) }, Modifier.semantics { contentDescription = s.name })
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AppIcon(pm: PackageManager, id: String) {
    val icon by produceState<ImageBitmap?>(null, id) {
        value = withContext(Dispatchers.IO) { runCatching { pm.getApplicationIcon(id).toBitmap(96, 96).asImageBitmap() }.getOrNull() }
    }
    Box(Modifier.size(32.dp)) { icon?.let { Image(it, null, Modifier.fillMaxSize()) } }
}
