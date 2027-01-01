package id.titip.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** The apps whose notifications may appear on computers. An app is listed once it has shown one. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SourcesScreen(app: TitipApp, close: () -> Unit) {
    var all by remember { mutableStateOf(app.notes.sources) }
    BackHandler(onBack = close)
    DisposableEffect(Unit) {
        val f = { all = app.notes.sources }
        app.observe(f)
        onDispose { app.forget(f) }
    }
    TitipTheme {
        Scaffold(topBar = {
            TopAppBar({ Heading("Apps") { Text("Whose notifications your computers show") } },
                navigationIcon = { IconButton(close) { Symbol(R.drawable.ic_back, "Back") } })
        }) { inner ->
            if (all.isEmpty()) Box(Modifier.fillMaxSize().padding(inner), Alignment.Center) {
                Blank(R.drawable.ic_bell, "No apps yet", "An app is listed here after its first notification.")
            } else Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(inner).padding(16.dp)) {
                Section(null) {
                    all.forEach { s -> key(s.id) {
                        Choice(R.drawable.ic_bell, s.name, if (s.on) "Shown on your computers" else "Stays on this phone", s.on, s.name) { app.allowSource(s.id, it) }
                    } }
                }
                Text("Silent and ongoing notifications always stay on this phone, and so do all of them while Do Not Disturb is on.",
                    Modifier.padding(16.dp), MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}
