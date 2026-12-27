package id.titip.app

import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.annotation.DrawableRes
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.itemsIndexed
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/** From this size on, opening a file asks first, because it has to be downloaded. */
private const val ASK_FROM = 20_000_000L

/** What the user is asked for in a dialog. */
private sealed interface Question {
    class Rename(val e: Entry) : Question
    data object NewFolder : Question
    class Delete(val some: List<Entry>) : Question
    class Open(val e: Entry) : Question
    data object EmptyTrash : Question
}

@Composable
private fun Symbol(@DrawableRes id: Int, label: String?, modifier: Modifier = Modifier, tint: Color = LocalContentColor.current) =
    Icon(painterResource(id), label, modifier.size(24.dp), tint)

/** The files of another device. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ExplorerScreen(x: Explorer, name: String, way: TitipApp.Way?, close: () -> Unit, addFiles: () -> Unit) {
    val context = LocalContext.current
    var question by remember { mutableStateOf<Question?>(null) }
    val messages = remember { SnackbarHostState() }
    BackHandler { if (!x.up()) close() }
    LaunchedEffect(x.note) {
        val n = x.note ?: return@LaunchedEffect
        val r = messages.showSnackbar(n.text, if (n.undo != null) "Undo" else null, true,
            if (n.undo != null) SnackbarDuration.Long else SnackbarDuration.Short)
        if (x.note === n) x.note = null
        if (r == SnackbarResult.ActionPerformed) n.undo?.invoke()
    }
    MaterialTheme(if (isSystemInDarkTheme()) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)) {
        Scaffold(
            topBar = {
                when {
                    x.picked.isNotEmpty() -> PickedBar(x) { question = it }
                    x.find != null -> SearchBar(x)
                    else -> FolderBar(x, name, way, close) { question = it }
                }
            },
            snackbarHost = { SnackbarHost(messages) },
            floatingActionButton = {
                if (!x.readonly && x.find == null && x.error == null && x.held == null && x.picked.isEmpty()) Add(addFiles) {
                    question = Question.NewFolder
                }
            },
            bottomBar = { x.held?.let { Put(x, it) } },
        ) { inner ->
            Column(Modifier.fillMaxSize().padding(top = inner.calculateTopPadding())) {
                Box(Modifier.fillMaxWidth().height(4.dp)) {
                    if (x.busy || x.working) LinearProgressIndicator(Modifier.fillMaxWidth())
                }
                val inside = PaddingValues(start = 8.dp, end = 8.dp, bottom = inner.calculateBottomPadding() + 88.dp)
                when {
                    x.error != null -> Empty(x.error!!) { Button({ x.load(0) }) { Text("Try again") } }
                    x.entries.isEmpty() && !x.busy -> Empty(when {
                        x.find.isNullOrEmpty() -> "This folder is empty"
                        else -> "Nothing here has “${x.find}” in its name"
                    })
                    else -> Entries(x, inside) { question = Question.Open(it) }
                }
            }
        }
        x.looking?.let { Look(x, it) }
        question?.let { Ask(x, it, name) { question = null } }
    }
}

@Composable
private fun Empty(text: String, more: @Composable () -> Unit = {}) = Column(
    Modifier.fillMaxSize().padding(32.dp), Arrangement.Center, Alignment.CenterHorizontally) {
    Text(text, textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
    Spacer(Modifier.height(16.dp))
    more()
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun FolderBar(x: Explorer, name: String, way: TitipApp.Way?, close: () -> Unit, ask: (Question) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val context = LocalContext.current
    TopAppBar(
        title = {
            Column {
                Text(x.path.substringAfterLast('/').ifEmpty { name }, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.titleLarge)
                val below = if (x.path.isEmpty()) way?.text else "$name / ${x.path.substringBeforeLast('/', "")}".trimEnd(' ', '/')
                if (below != null) Text(below, maxLines = 1, overflow = TextOverflow.StartEllipsis,
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        },
        navigationIcon = { IconButton({ if (!x.up()) close() }) { Symbol(R.drawable.ic_back, "Back") } },
        actions = {
            IconButton({ x.go(x.path, "") }) { Symbol(R.drawable.ic_search, "Search") }
            IconButton({ menu = true }) { Symbol(R.drawable.ic_more, "More options") }
            DropdownMenu(menu, { menu = false }) {
                for (s in Sort.entries) DropdownMenuItem({ Text("Sort by ${s.text.lowercase()}") }, { x.arrange(s) },
                    trailingIcon = { if (x.sort == s) Symbol(R.drawable.ic_check, if (x.reverse) "Reversed" else "Chosen") })
                HorizontalDivider()
                DropdownMenuItem({ Text(if (x.icons) "Show as list" else "Show as icons") }, { menu = false; x.toggleIcons() })
                DropdownMenuItem({ Text("Refresh") }, { menu = false; x.refresh() })
                if (x.path.isEmpty() && x.trash > 0) DropdownMenuItem(
                    { Text("Empty trash (${Formatter.formatShortFileSize(context, x.trash)})") },
                    { menu = false; ask(Question.EmptyTrash) })
            }
        },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SearchBar(x: Explorer) {
    var text by remember { mutableStateOf(x.find.orEmpty()) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (text.isEmpty()) focus.requestFocus() }
    LaunchedEffect(text) {
        delay(350)
        if (text.trim() != x.find) x.go(x.path, text.trim())
    }
    TopAppBar(
        title = {
            TextField(text, { text = it }, Modifier.fillMaxWidth().focusRequester(focus), singleLine = true,
                placeholder = { Text(if (x.path.isEmpty()) "Search everywhere" else "Search in ${x.path.substringAfterLast('/')}") },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                colors = TextFieldDefaults.colors(focusedContainerColor = Color.Transparent, unfocusedContainerColor = Color.Transparent,
                    focusedIndicatorColor = Color.Transparent, unfocusedIndicatorColor = Color.Transparent))
        },
        navigationIcon = { IconButton({ x.go(x.path) }) { Symbol(R.drawable.ic_back, "Close search") } },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PickedBar(x: Explorer, ask: (Question) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val some = x.chosen
    TopAppBar(
        title = { Text("${some.size} selected") },
        navigationIcon = { IconButton({ x.picked.clear() }) { Symbol(R.drawable.ic_close, "Clear selection") } },
        actions = {
            IconButton({ x.download(some) }) { Symbol(R.drawable.ic_download, "Download") }
            IconButton({ menu = true }) { Symbol(R.drawable.ic_more, "More actions") }
            DropdownMenu(menu, { menu = false }) {
                fun act(f: () -> Unit) = { menu = false; f() }
                if (!x.readonly) {
                    DropdownMenuItem({ Text("Rename") }, act { ask(Question.Rename(some.single())) }, enabled = some.size == 1)
                    DropdownMenuItem({ Text("Copy") }, act { x.hold(false) })
                    DropdownMenuItem({ Text("Move") }, act { x.hold(true) })
                    DropdownMenuItem({ Text("Delete") }, act { ask(Question.Delete(some)) })
                    HorizontalDivider()
                }
                DropdownMenuItem({ Text("Select all") }, act { x.pickAll() })
            }
        },
        colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.secondaryContainer),
    )
}

@Composable
private fun Add(files: () -> Unit, folder: () -> Unit) = Box {
    var menu by remember { mutableStateOf(false) }
    FloatingActionButton({ menu = true }) { Symbol(R.drawable.ic_add, "Add") }
    DropdownMenu(menu, { menu = false }) {
        DropdownMenuItem({ Text("Add files") }, { menu = false; files() })
        DropdownMenuItem({ Text("New folder") }, { menu = false; folder() })
    }
}

@Composable
private fun Put(x: Explorer, h: Explorer.Held) = Surface(color = MaterialTheme.colorScheme.secondaryContainer) {
    Row(Modifier.fillMaxWidth().navigationBarsPadding().padding(start = 20.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically) {
        val what = if (h.paths.size == 1) "“${h.paths[0].substringAfterLast('/')}”" else count(h.paths.size)
        Text("${if (h.move) "Move" else "Copy"} $what", Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
        TextButton({ x.held = null }) { Text("Cancel") }
        Button({ x.put() }, enabled = !x.readonly && x.find == null && x.error == null) { Text(if (h.move) "Move here" else "Copy here") }
    }
}

@Composable
private fun Entries(x: Explorer, inside: PaddingValues, askToOpen: (Entry) -> Unit) {
    fun tap(e: Entry) = when {
        x.picked.isNotEmpty() -> x.pick(e)
        e.dir -> x.go(x.full(e))
        e.canPreview -> x.looking = e
        e.size >= ASK_FROM -> askToOpen(e)
        else -> x.download(listOf(e), true)
    }
    // Only a phone has these: on a computer they are the entries themselves.
    val places = x.places.takeIf { x.path.isEmpty() && x.find == null && it.any { p -> '/' in p.second } }
    if (places != null) Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp), Arrangement.spacedBy(8.dp)) {
        for ((n, p) in places) AssistChip({ x.go(p) }, { Text(n) })
    }
    if (x.icons) LazyVerticalGrid(GridCells.Adaptive(104.dp), Modifier.fillMaxSize(), x.grid, inside) {
        itemsIndexed(x.entries, { _, e -> e.name }) { i, e ->
            if (i > x.entries.size - 60) LaunchedEffect(x.entries.size) { x.more() }
            Tile(x, e) { tap(e) }
        }
    } else LazyColumn(Modifier.fillMaxSize(), x.list, inside) {
        itemsIndexed(x.entries, { _, e -> e.name }) { i, e ->
            if (i > x.entries.size - 60) LaunchedEffect(x.entries.size) { x.more() }
            Line(x, e) { tap(e) }
        }
    }
}

@Composable
private fun Modifier.choosable(x: Explorer, e: Entry, tap: () -> Unit): Modifier {
    val on = e.name in x.picked
    return clip(RoundedCornerShape(16.dp))
        .background(if (on) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent)
        .semantics { selected = on }
        .combinedClickable(onLongClick = { x.pick(e) }, onClick = tap)
}

@Composable
private fun about(e: Entry): String {
    val context = LocalContext.current
    val time = if (e.time > 0) DateUtils.formatDateTime(context, e.time,
        DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH) else ""
    val where = e.name.substringBeforeLast('/', "").let { if (it.isEmpty()) null else "in $it" }
    return listOfNotNull(if (e.dir) null else Formatter.formatShortFileSize(context, e.size), time.ifEmpty { null }, where).joinToString(", ")
}

@Composable
private fun Line(x: Explorer, e: Entry, tap: () -> Unit) = Row(
    Modifier.fillMaxWidth().choosable(x, e, tap).padding(horizontal = 12.dp, vertical = 8.dp),
    verticalAlignment = Alignment.CenterVertically) {
    Picture(x, e, Modifier.size(44.dp), 24.dp)
    Spacer(Modifier.width(16.dp))
    Column(Modifier.weight(1f)) {
        Text(e.base, maxLines = 1, overflow = TextOverflow.MiddleEllipsis, style = MaterialTheme.typography.bodyLarge)
        Text(about(e), maxLines = 1, overflow = TextOverflow.StartEllipsis, style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun Tile(x: Explorer, e: Entry, tap: () -> Unit) = Column(
    Modifier.choosable(x, e, tap).padding(8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
    Picture(x, e, Modifier.fillMaxWidth().aspectRatio(1f), 40.dp)
    Text(e.base, Modifier.padding(top = 6.dp), maxLines = 2, minLines = 2, overflow = TextOverflow.Ellipsis,
        textAlign = TextAlign.Center, style = MaterialTheme.typography.bodySmall)
}

@Composable
private fun Picture(x: Explorer, e: Entry, modifier: Modifier, icon: Dp) {
    val c = MaterialTheme.colorScheme
    val picture = if (e.hasPicture) x.pictures[x.key(e)] else null
    if (e.hasPicture) DisposableEffect(x.key(e)) {
        x.want(e)
        onDispose { x.forget(e) }
    }
    Box(modifier.clip(RoundedCornerShape(12.dp)).background(if (e.dir) c.primaryContainer else c.surfaceContainerHigh),
        contentAlignment = Alignment.Center) {
        if (picture != null) Image(picture, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        else Icon(painterResource(if (e.dir) R.drawable.ic_folder else R.drawable.ic_document), null, Modifier.size(icon),
            if (e.dir) c.onPrimaryContainer else c.onSurfaceVariant)
        if (picture != null && e.isVideo) Icon(painterResource(R.drawable.ic_play), null, Modifier.size(icon), Color.White)
    }
}

/** The large preview. */
@Composable
private fun Look(x: Explorer, first: Entry) {
    val context = LocalContext.current
    val all = remember(x.entries) { x.entries.filter { it.canPreview } }
    val pager = rememberPagerState(maxOf(0, all.indexOf(first))) { all.size }
    val now = all.getOrNull(pager.currentPage) ?: return
    LaunchedEffect(now) { x.look(now) }
    Column(Modifier.fillMaxSize().background(Color.Black).safeDrawingPadding()) {
        CompositionLocalProvider(LocalContentColor provides Color.White) {
            Row(Modifier.fillMaxWidth().padding(4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton({ x.looking = null }) { Symbol(R.drawable.ic_close, "Close preview") }
                Text(now.base, Modifier.weight(1f).padding(horizontal = 8.dp), maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                IconButton({ x.looking = null; x.download(listOf(now)) }) { Symbol(R.drawable.ic_download, "Download") }
            }
            HorizontalPager(pager, Modifier.weight(1f).fillMaxWidth()) { i ->
                val e = all[i]
                val k = x.key(e)
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    (x.large[k] ?: x.pictures[k])?.let { Image(it, e.base, Modifier.fillMaxSize(), contentScale = ContentScale.Fit) }
                    if (k !in x.large) CircularProgressIndicator(color = Color.White)
                    else if (x.large[k] == null && x.pictures[k] == null) Text("This file has no preview")
                }
            }
            Text(Formatter.formatShortFileSize(context, now.size) + if (now.isVideo) ". Download the video to play it." else "",
                Modifier.padding(16.dp), style = MaterialTheme.typography.bodySmall)
        }
    }
}

@Composable
private fun Ask(x: Explorer, q: Question, device: String, close: () -> Unit) {
    val context = LocalContext.current
    when (q) {
        is Question.Rename -> Name("New name", q.e.base, if (q.e.dir) q.e.base.length else q.e.base.lastIndexOf('.'), "Rename", close) { x.rename(q.e, it) }
        Question.NewFolder -> Name("New folder", "New folder", 10, "Create", close) { x.makeFolder(it) }
        is Question.Delete -> Confirm("Delete ${if (q.some.size == 1) "“${q.some[0].base}”" else count(q.some.size)}?",
            "$device keeps what is deleted in a trash folder for a week.", "Delete", close) { x.delete(q.some) }
        is Question.Open -> Confirm("Download “${q.e.base}”?",
            "It has ${Formatter.formatShortFileSize(context, q.e.size)}, and opens when it is here.", "Download", close) { x.download(listOf(q.e), true) }
        Question.EmptyTrash -> Confirm("Empty the trash?", "This deletes what is in it for good.", "Empty trash", close) { x.emptyTrash() }
    }
}

@Composable
private fun Name(title: String, value: String, end: Int, yes: String, close: () -> Unit, act: (String) -> Unit) {
    var text by remember { mutableStateOf(TextFieldValue(value, TextRange(0, if (end > 0) end else value.length))) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(title) },
        text = { OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth().focusRequester(focus), singleLine = true) },
        confirmButton = { TextButton({ close(); act(text.text.trim()) }, enabled = text.text.isNotBlank()) { Text(yes) } },
        dismissButton = { TextButton(close) { Text("Cancel") } },
    )
}
