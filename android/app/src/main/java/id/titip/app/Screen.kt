package id.titip.app

import android.text.format.Formatter
import androidx.annotation.DrawableRes
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

/** Only pairing again helps. */
private val Status.failed get() = this == Status.REJECTED || this == Status.BAD_CODE

interface Actions {
    fun scan()
    fun pair(code: String)
    fun unpair()
    fun send()
    fun sendTo(d: Device)
    fun remove(d: Device)
    fun sendFile(d: Device)
    fun browse(d: Device)
    fun control(d: Device)
    fun setReadonly(d: Device, on: Boolean)
    fun open(t: Transfer)
    fun allowBrowsing(d: Device, on: Boolean)
    fun setGuest(d: Device, guest: Boolean)
    fun allowFiles(d: Device, on: Boolean)
    fun shareClipboard(d: Device, on: Boolean)
    fun joinClipboard(on: Boolean)
    fun checkUpdate()
    fun installUpdate()
    fun updateDaily(on: Boolean)
    fun allowLan()
    fun allowBackground()
    fun addTile()
}

@Composable
fun TitipScreen(state: UiState, actions: Actions) {
    val context = LocalContext.current
    val colors = if (isSystemInDarkTheme()) dynamicDarkColorScheme(context)
        else dynamicLightColorScheme(context)
    MaterialTheme(colorScheme = colors) {
        Surface(Modifier.fillMaxSize(), color = colors.surface) {
            if (state.status == null) Welcome(actions) else Home(state, state.status, actions)
        }
    }
}

@Composable
private fun Welcome(actions: Actions) {
    var entering by remember { mutableStateOf(false) }
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().verticalScroll(rememberScrollState())
            .padding(horizontal = 28.dp, vertical = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Spacer(Modifier.height(96.dp))
        Box(
            Modifier.size(96.dp).clip(RoundedCornerShape(28.dp))
                .background(Brush.verticalGradient(listOf(Color(0xFF149E8F), Color(0xFF0A5C5C)))),
            contentAlignment = Alignment.Center,
        ) {
            Icon(painterResource(R.drawable.ic_sync), null, Modifier.size(60.dp), Color.White)
        }
        Spacer(Modifier.height(28.dp))
        Text("Titip", style = MaterialTheme.typography.displaySmall, fontWeight = FontWeight.SemiBold)
        Spacer(Modifier.height(8.dp))
        Text("Copy on one device, paste on another, on any network.",
            style = MaterialTheme.typography.bodyLarge, textAlign = TextAlign.Center,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        Spacer(Modifier.height(48.dp))
        Text("On your computer, open Titip and choose Add Device.",
            style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        Spacer(Modifier.height(20.dp))
        Button(actions::scan, Modifier.fillMaxWidth().height(56.dp)) {
            Text("Scan pairing code", style = MaterialTheme.typography.titleMedium)
        }
        Spacer(Modifier.height(8.dp))
        TextButton({ entering = true }) { Text("Enter pairing code") }
    }
    if (entering) {
        var code by remember { mutableStateOf("") }
        val focus = remember { FocusRequester() }
        LaunchedEffect(Unit) { focus.requestFocus() }
        AlertDialog(
            onDismissRequest = { entering = false },
            title = { Text("Pairing code") },
            text = {
                OutlinedTextField(code, { code = it }, Modifier.fillMaxWidth().focusRequester(focus),
                    placeholder = { Text("titip://pair?…") }, maxLines = 4)
            },
            confirmButton = {
                TextButton({ entering = false; actions.pair(code) }, enabled = code.isNotBlank()) {
                    Text("Pair")
                }
            },
            dismissButton = { TextButton({ entering = false }) { Text("Cancel") } },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Home(state: UiState, status: Status, actions: Actions) {
    var removing by remember { mutableStateOf<Device?>(null) }
    var managing by remember { mutableStateOf<String?>(null) }
    var sharing by remember { mutableStateOf<Device?>(null) }
    var unpairing by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    Scaffold(topBar = {
        TopAppBar(
            title = { Text("Titip", fontWeight = FontWeight.SemiBold) },
            actions = {
                IconButton({ menu = true }) {
                    Icon(painterResource(R.drawable.ic_more), "More options")
                }
                DropdownMenu(menu, { menu = false }) {
                    DropdownMenuItem({ Text("Check for updates") }, { menu = false; actions.checkUpdate() }, enabled = !state.updating)
                    DropdownMenuItem({ Text("Check every day") }, { actions.updateDaily(!state.updatesDaily) },
                        trailingIcon = { Checkbox(state.updatesDaily, null) })
                    DropdownMenuItem({ Text("Unpair this phone") }, { menu = false; unpairing = true })
                    HorizontalDivider()
                    DropdownMenuItem({ Text("Version ${state.version}") }, {}, enabled = false)
                }
            },
        )
    }) { inner ->
        Column(
            Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(inner)
                .padding(horizontal = 20.dp, vertical = 8.dp),
        ) {
            StatusCard(status, actions)
            state.update?.let { u ->
                Section("Update") {
                    Item(R.drawable.ic_download, "Titip ${u.version}", u.notes) {
                        FilledTonalButton(actions::installUpdate, enabled = !state.updating) { Text(if (state.updating) "Downloading…" else "Update") }
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
            Button(actions::send, Modifier.fillMaxWidth().height(64.dp),
                enabled = !status.failed && state.devices.isNotEmpty(),
                shape = RoundedCornerShape(24.dp)) {
                Icon(painterResource(R.drawable.ic_sync), null, Modifier.size(24.dp))
                Spacer(Modifier.width(12.dp))
                Text("Send clipboard", style = MaterialTheme.typography.titleMedium)
            }
            if (!status.failed && state.devices.isNotEmpty()) Section("Your devices") {
                state.devices.forEach { d ->
                    val about = listOfNotNull(state.ways[d.id]?.text, "Someone else's".takeIf { d.guest })
                    Column {
                    Item(R.drawable.ic_computer, d.name, about.joinToString(", ").ifEmpty { null }) {
                        IconButton({ managing = d.id }) {
                            Icon(painterResource(R.drawable.ic_tune), "Settings for ${d.name}",
                                Modifier.size(22.dp), MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainer)
                        .padding(start = 12.dp, end = 12.dp, bottom = 12.dp), Arrangement.spacedBy(8.dp)) {
                        Act(R.drawable.ic_folder, "Browse", "Browse ${d.name}") { actions.browse(d) }
                        if (state.perms[d.id]?.files == true)
                            Act(R.drawable.ic_file, "Send file", "Send a file to ${d.name}") { actions.sendFile(d) }
                        if (d.id in state.computers) Act(R.drawable.ic_remote, "Control", "Control ${d.name}") { actions.control(d) }
                    }
                    }
                }
            }
            if (!status.failed && state.devices.isNotEmpty() && !state.isGuest) Section("This phone") {
                Item(R.drawable.ic_sync, "Part of the shared clipboard",
                    if (state.clip) "Turn off to share no copied text" else "Off: only what you send by hand") {
                    Toggle(state.clip, "This phone's clipboard") { actions.joinClipboard(it) }
                }
            }
            if (!status.failed && (state.askBackground || state.askTile || state.askLan)) Section("Finish setting up") {
                if (state.askBackground) Item(R.drawable.ic_bolt, "Stay connected",
                    "Run in the background") {
                    FilledTonalButton(actions::allowBackground) { Text("Allow") }
                }
                if (state.askLan) Item(R.drawable.ic_sync, "Faster at home",
                    "Send files over your own network") {
                    FilledTonalButton(actions::allowLan) { Text("Allow") }
                }
                if (state.askTile) Item(R.drawable.ic_tile, "Quick Settings tile",
                    "Send from any app") {
                    FilledTonalButton(actions::addTile) { Text("Add") }
                }
            }
            if (state.transfers.isNotEmpty()) Section("Recent files") {
                state.transfers.forEach { t ->
                    val detail = when {
                        t.error != null -> "Failed: ${t.error}"
                        t.waiting -> "Waiting for the other device"
                        t.finished -> (if (t.incoming) "In ${t.folder}" else "Sent") + via(t) + ", " +
                            Formatter.formatShortFileSize(LocalContext.current, t.size)
                        else -> "${if (t.incoming) "Receiving" else "Sending"}${via(t)}, ${if (t.size > 0) t.done * 100 / t.size else 0}%"
                    }
                    Item(R.drawable.ic_file, t.name, detail) {
                        if (t.uri != null) TextButton({ actions.open(t) }) { Text("Open") }
                    }
                }
            }
            Spacer(Modifier.height(24.dp))
        }
    }
    state.devices.find { it.id == managing }?.let { d ->
        DeviceSheet(d, state, actions, { sharing = d }, { removing = d }) { managing = null }
    }
    removing?.let { d ->
        Confirm("Remove “${d.name}”?", "It stops syncing at once. To use it again, pair it again.",
            "Remove", { removing = null }) { managing = null; actions.remove(d) }
    }
    sharing?.let { d ->
        Confirm("Let “${d.name}” see your files?", (if (d.guest) "It can open the files in this phone's storage at any time, without asking."
            else "It can open, add, change and delete files in this phone's storage at any time, without asking. " +
                "Turn on Read-only afterwards to prevent changes.") +
            " Anyone who can use that device can do the same. Turn it off here at any time.",
            "Allow", { sharing = null }) { actions.allowBrowsing(d, true) }
    }
    if (unpairing) Confirm("Unpair this phone?", "It stops syncing until you pair it again.",
        "Unpair", { unpairing = false }, actions::unpair)
}

/** What this phone shares with a device. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DeviceSheet(d: Device, state: UiState, actions: Actions, share: () -> Unit, remove: () -> Unit, close: () -> Unit) {
    val perm = state.perms[d.id] ?: return
    ModalBottomSheet(close, sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded))) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(start = 20.dp, end = 20.dp, bottom = 24.dp)) {
            Text(d.name, Modifier.padding(start = 8.dp), style = MaterialTheme.typography.titleLarge)
            if (!state.isGuest) Section("Whose device is it?") {
                Item(R.drawable.ic_computer, "Someone else's device", if (d.guest) "Cannot add or remove devices"
                    else "Yours. It can add and remove devices.") {
                    Toggle(d.guest, "Someone else owns ${d.name}") { actions.setGuest(d, it) }
                }
            }
            Section("What is shared with it") {
                Item(R.drawable.ic_sync, if (state.isGuest) "Clipboard" else "Part of the shared clipboard", when {
                    !state.isGuest -> "When off, none of your devices share with it automatically"
                    state.clip -> "Texts you send go to it, and its texts arrive here"
                    else -> "The group does not share its clipboard with this phone"
                }) {
                    Toggle(if (state.isGuest) perm.clipboard else d.clip, "Clipboard for ${d.name}",
                        state.clip || !state.isGuest) { actions.shareClipboard(d, it) }
                }
                Item(R.drawable.ic_sync, "Send clipboard once", "Only to this device") {
                    FilledTonalButton({ actions.sendTo(d) }) { Text("Send") }
                }
                Item(R.drawable.ic_file, "Files", "You can send files to each other") {
                    Toggle(perm.files, "Files for ${d.name}") { actions.allowFiles(d, it) }
                }
                val chosen = d.id in state.browsers
                Item(R.drawable.ic_folder, "File access", when {
                    !chosen -> "Cannot see this phone's files"
                    state.filesAllowed -> "Can browse this phone's files"
                    else -> "Needs the All files access permission"
                }) {
                    Toggle(chosen && state.filesAllowed, "File access for ${d.name}") {
                        if (it) share() else actions.allowBrowsing(d, false)
                    }
                }
                if (chosen && state.filesAllowed) Item(R.drawable.ic_folder, "Read-only", if (d.id in state.lookers)
                    "It can look and download only" else "Off: it can also change and delete files") {
                    Toggle(d.id in state.lookers, "Read-only for ${d.name}") { actions.setReadonly(d, it) }
                }
            }
            if (!state.isGuest) TextButton(remove, Modifier.padding(top = 16.dp)) {
                Text("Remove ${d.name}", color = MaterialTheme.colorScheme.error)
            }
        }
    }
}

@Composable
private fun Toggle(on: Boolean, label: String, enabled: Boolean = true, set: (Boolean) -> Unit) =
    Switch(on, set, Modifier.semantics { contentDescription = label }, enabled = enabled)

private fun via(t: Transfer) = when (t.direct) {
    null -> ""
    true -> " over the local network"
    false -> " through Cloudflare"
}

@Composable
private fun StatusCard(status: Status, actions: Actions) {
    val c = MaterialTheme.colorScheme
    val (back, front, hint) = when (status) {
        Status.CONNECTED -> Triple(c.primaryContainer, c.onPrimaryContainer,
            "What you copy on your computer appears here.")
        Status.CONNECTING -> Triple(c.surfaceContainerHigh, c.onSurface, "This usually takes a second.")
        Status.OFFLINE -> Triple(c.surfaceContainerHigh, c.onSurface, "Reconnects by itself.")
        Status.JOINING -> Triple(c.surfaceContainerHigh, c.onSurface,
            "Keep the pairing code open on the other device.")
        Status.REJECTED -> Triple(c.errorContainer, c.onErrorContainer,
            "This phone was removed. Pair it again to keep syncing.")
        Status.BAD_CODE -> Triple(c.errorContainer, c.onErrorContainer,
            "It was already used, replaced or older than five minutes. Show a new code on your computer.")
    }
    val background by animateColorAsState(back, label = "status")
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(28.dp)).background(background).padding(24.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(12.dp).clip(CircleShape).background(when (status) {
                Status.CONNECTED -> Color(0xFF22A06B)
                Status.REJECTED, Status.BAD_CODE -> c.error
                else -> Color(0xFFE0A100)
            }))
            Spacer(Modifier.width(12.dp))
            Text(status.text, style = MaterialTheme.typography.headlineSmall, color = front)
        }
        Spacer(Modifier.height(6.dp))
        Text(hint, style = MaterialTheme.typography.bodyMedium, color = front.copy(alpha = 0.8f))
        if (status.failed) {
            Spacer(Modifier.height(16.dp))
            Button(actions::unpair) { Text("Pair again") }
        }
    }
}

@Composable
private fun Section(title: String, content: @Composable ColumnScope.() -> Unit) {
    Text(title, Modifier.padding(start = 8.dp, top = 28.dp, bottom = 10.dp),
        style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp)), Arrangement.spacedBy(2.dp), content = content)
}

@Composable
private fun Item(@DrawableRes icon: Int, title: String, detail: String? = null, end: @Composable () -> Unit) {
    ListItem(
        supportingContent = detail?.let { { Text(it) } },
        leadingContent = { Icon(painterResource(icon), null) },
        trailingContent = { Row(verticalAlignment = Alignment.CenterVertically) { end() } },
        colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
    ) { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

/** What can be done with a device. */
@Composable
private fun RowScope.Act(@DrawableRes icon: Int, text: String, label: String, act: () -> Unit) =
    FilledTonalButton(act, Modifier.weight(1f).semantics { contentDescription = label },
        contentPadding = PaddingValues(horizontal = 6.dp)) {
        Icon(painterResource(icon), null, Modifier.size(18.dp))
        Spacer(Modifier.width(6.dp))
        Text(text, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }

@Composable
fun Confirm(title: String, text: String, yes: String, close: () -> Unit, act: () -> Unit) {
    AlertDialog(
        onDismissRequest = close,
        title = { Text(title) },
        text = { Text(text) },
        confirmButton = { TextButton({ close(); act() }) { Text(yes) } },
        dismissButton = { TextButton(close) { Text("Cancel") } },
    )
}
