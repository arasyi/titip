package id.titip.app

import android.text.format.Formatter
import androidx.annotation.DrawableRes
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.ui.input.nestedscroll.nestedScroll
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
    fun sendToOne()
    fun showHistory()
    fun keepHistory(on: Boolean)
    fun showNotes(d: Device, on: Boolean)
    fun showSources()
    fun setTheme(t: TitipApp.Theme)
    fun remove(d: Device)
    fun sendFile(d: Device)
    fun browse(d: Device)
    fun control(d: Device)
    fun ring(d: Device, on: Boolean)
    fun setReadonly(d: Device, on: Boolean)
    fun open(t: Transfer)
    fun cancel(t: Transfer)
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
fun TitipScreen(state: UiState, actions: Actions) = TitipTheme {
    Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surface) {
        if (state.status == null) Welcome(actions) else Home(state, state.status, actions)
    }
}

@Composable
private fun Welcome(actions: Actions) {
    var entering by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().safeDrawingPadding().padding(horizontal = 24.dp, vertical = 16.dp)) {
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()), Arrangement.Center, Alignment.CenterHorizontally) {
            Box(Modifier.size(96.dp).clip(RoundedCornerShape(28.dp))
                .background(Brush.verticalGradient(listOf(Color(0xFF149E8F), Color(0xFF0A5C5C)))), contentAlignment = Alignment.Center) {
                Icon(painterResource(R.drawable.ic_sync), null, Modifier.size(60.dp), Color.White)
            }
            Text("Titip", Modifier.padding(top = 24.dp), style = MaterialTheme.typography.displaySmall, fontWeight = FontWeight.SemiBold)
            Text("Copy on one device, paste on another, on any network.", Modifier.padding(top = 8.dp, bottom = 32.dp).widthIn(max = 300.dp),
                MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyLarge)
            Section(null) {
                Item(R.drawable.ic_computer, "On your computer", "Open Titip and choose Add Device")
                Item(R.drawable.ic_phone, "On this phone", "Scan the code that it shows")
            }
        }
        Button(actions::scan, Modifier.padding(top = 16.dp).fillMaxWidth().height(56.dp)) {
            Text("Scan pairing code", style = MaterialTheme.typography.titleMedium)
        }
        TextButton({ entering = true }, Modifier.padding(top = 4.dp).fillMaxWidth().height(48.dp)) { Text("Enter pairing code") }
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
    var showing by remember { mutableStateOf<Device?>(null) }
    var sharing by remember { mutableStateOf<Device?>(null) }
    var unpairing by remember { mutableStateOf(false) }
    var settings by remember { mutableStateOf(false) }
    val scroll = TopAppBarDefaults.pinnedScrollBehavior()
    Scaffold(Modifier.nestedScroll(scroll.nestedScrollConnection), topBar = {
        TopAppBar({ Text("Titip", fontWeight = FontWeight.SemiBold) }, scrollBehavior = scroll,
            actions = { IconButton({ settings = true }) { Symbol(R.drawable.ic_gear, "Settings") } })
    }) { inner ->
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(inner).padding(horizontal = 16.dp, vertical = 8.dp)) {
            StatusCard(status, state, actions)
            if (!status.failed && state.history && state.devices.isNotEmpty()) {
                Spacer(Modifier.height(12.dp))
                Section(null) {
                    val last = state.clips.firstOrNull()
                    Line(Modifier.clickable(onClick = actions::showHistory), { Badge(R.drawable.ic_clipboard) }, "Clipboard history", {
                        Text(when { last == null -> "Nothing here yet"; last.text != null -> last.text.trim().take(200).replace(Regex("\\s+"), " "); else -> "Picture, ${last.picture?.width} × ${last.picture?.height}" },
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }) { Symbol(R.drawable.ic_right, null, tint = MaterialTheme.colorScheme.onSurfaceVariant) }
                }
            }
            state.update?.let { u ->
                Section("New version") {
                    Item(R.drawable.ic_update, "Titip ${u.version}", u.notes) {
                        FilledTonalButton(actions::installUpdate, enabled = !state.updating) { Text(if (state.updating) "Downloading…" else "Update") }
                    }
                }
            }
            if (!status.failed && state.devices.isNotEmpty()) {
                Text("Your devices", Modifier.padding(start = 16.dp, top = 24.dp, bottom = 8.dp),
                    style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    state.devices.forEach { d -> DeviceCard(d, state, actions) { managing = d.id } }
                }
            }
            if (!status.failed && (state.askBackground || state.askTile || state.askLan)) Section("Finish setting up") {
                if (state.askBackground) Item(R.drawable.ic_bolt, "Stay connected", "Also while the phone is idle") {
                    FilledTonalButton(actions::allowBackground) { Text("Allow") }
                }
                if (state.askLan) Item(R.drawable.ic_wifi, "Faster at home", "Files go over your own network") {
                    FilledTonalButton(actions::allowLan) { Text("Allow") }
                }
                if (state.askTile) Item(R.drawable.ic_tile, "Quick Settings tile", "Send the clipboard from any app") {
                    FilledTonalButton(actions::addTile) { Text("Add") }
                }
            }
            if (state.transfers.isNotEmpty()) Section("Recent files") { state.transfers.forEach { Moved(it, actions) } }
            Spacer(Modifier.height(24.dp))
        }
    }
    if (settings) SettingsSheet(state, status, actions, { unpairing = true }) { settings = false }
    state.devices.find { it.id == managing }?.let { d ->
        DeviceSheet(d, state, actions, { sharing = d }, { showing = d }, { removing = d }) { managing = null }
    }
    removing?.let { d ->
        Confirm("Remove “${d.name}”?", "It stops syncing with all your devices at once. To use it again, pair it again.",
            "Remove", { removing = null }, true) { managing = null; actions.remove(d) }
    }
    sharing?.let { d ->
        Confirm("Let “${d.name}” see your files?", (if (d.guest) "It can open the files in this phone's storage at any time, without asking."
            else "It can open, add, change and delete files in this phone's storage at any time, without asking. " +
                "Turn on Read-only afterwards to prevent changes.") +
            " Anyone who can use that device can do the same. Turn it off here at any time.",
            "Allow", { sharing = null }) { actions.allowBrowsing(d, true) }
    }
    showing?.let { d ->
        Confirm("Show notifications on “${d.name}”?", "New notifications of this phone also appear there, with their text and buttons, and can be answered from there. " +
            "So anyone who uses that computer can do that. You can leave out single apps in the settings of this phone." +
            if (state.notesAllowed) "" else "\n\nAndroid asks next whether Titip may read notifications.", "Show", { showing = null }) { actions.showNotes(d, true) }
    }
    if (unpairing) Confirm("Leave this group?", "It stops syncing until you pair it again.",
        "Leave", { unpairing = false }, true) { settings = false; actions.unpair() }
}

@Composable
private fun DeviceCard(d: Device, state: UiState, actions: Actions, manage: () -> Unit) = Section(null) {
    Column(Modifier.background(MaterialTheme.colorScheme.surfaceContainer)) {
        val way = state.ways[d.id]
        val more = more(d, state, false)
        Line(start = { Badge(kind(d, state.computers, way)) }, title = d.name, detail = if (way == null && more == null) null else {{ Route(way, more) }}) {
            IconButton(manage, Modifier.offset(x = 12.dp)) { Symbol(R.drawable.ic_tune, "Settings for ${d.name}", tint = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 16.dp), Arrangement.spacedBy(8.dp)) {
            Act(R.drawable.ic_folder, "Browse", "Browse ${d.name}") { actions.browse(d) }
            if (state.perms[d.id]?.files == true)
                Act(R.drawable.ic_file, "Send file", "Send a file to ${d.name}") { actions.sendFile(d) }
            if (d.id in state.computers) Act(R.drawable.ic_remote, "Control", "Control ${d.name}") { actions.control(d) }
        }
    }
}

/** A file that was sent or received, or still is. */
@Composable
private fun Moved(t: Transfer, actions: Actions) {
    val moving = t.error == null && !t.waiting && !t.finished
    val detail = when {
        t.error != null -> t.error
        t.waiting -> "Waiting for the other device"
        t.finished -> (if (t.incoming) "In ${t.folder}" else "Sent") + via(t) + ", " + Formatter.formatShortFileSize(LocalContext.current, t.size) + t.note?.let { ". $it" }.orEmpty()
        else -> "${if (t.incoming) "Receiving" else "Sending"}${via(t)}, ${if (t.size > 0) t.done * 100 / t.size else 0}%"
    }
    Line(start = { Badge(when { t.error != null -> R.drawable.ic_warning; t.incoming -> R.drawable.ic_down; else -> R.drawable.ic_up }, t.error != null) },
        title = t.name, detail = {
            Text(detail, color = if (t.error != null) MaterialTheme.colorScheme.error else Color.Unspecified)
            if (moving) LinearProgressIndicator({ if (t.size > 0) t.done.toFloat() / t.size else 0f }, Modifier.padding(top = 8.dp).fillMaxWidth())
        }) {
            if (t.uri != null) FilledTonalButton({ actions.open(t) }) { Text("Open") }
            else if ((t.job || !(t.incoming || t.bundle)) && t.error == null && !t.finished) FilledTonalButton({ actions.cancel(t) }) { Text("Cancel") }
        }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Sheet(title: String, below: (@Composable () -> Unit)?, close: () -> Unit, content: @Composable ColumnScope.() -> Unit) =
    ModalBottomSheet(close, sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded))) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 24.dp)) {
            Box(Modifier.padding(horizontal = 16.dp)) { Heading(title, below) }
            content()
        }
    }

/** What belongs to this phone, not to one of the others. */
@Composable
private fun SettingsSheet(state: UiState, status: Status, actions: Actions, unpair: () -> Unit, close: () -> Unit) =
    Sheet("Settings", { Text("For this phone") }, close) {
        if (!status.failed) Section("Clipboard") {
            if (!state.isGuest) Choice(R.drawable.ic_clipboard, "Part of the shared clipboard",
                if (state.clip) "What you copy on your devices arrives here" else "Off: only what you send by hand",
                state.clip, "This phone's clipboard") { actions.joinClipboard(it) }
            Choice(R.drawable.ic_clock, "Keep a history", if (state.history) "The last 20 texts and pictures, only on this phone"
                else "Off: nothing is kept", state.history, "Clipboard history") { actions.keepHistory(it) }
        }
        // For all computers, so it is not among the settings of one.
        if (!status.failed && !state.isGuest && (state.noteTargets.isNotEmpty() || state.abouts.values.any { it.notes })) Section("Notifications") {
            Line(Modifier.clickable(onClick = actions::showSources), { Symbol(R.drawable.ic_bell, null, tint = MaterialTheme.colorScheme.onSurfaceVariant) },
                "Choose apps", { Text("Which apps may appear on your computers") }) { Symbol(R.drawable.ic_right, null, tint = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        Section("Appearance") {
            Column(Modifier.background(MaterialTheme.colorScheme.surfaceContainer)) {
                Item(R.drawable.ic_theme, "Theme", "Automatic follows the phone")
                SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
                    TitipApp.Theme.entries.forEachIndexed { i, t ->
                        SegmentedButton(state.theme == t, { actions.setTheme(t) }, SegmentedButtonDefaults.itemShape(i, 3), icon = {}) { Label(t.text) }
                    }
                }
            }
        }
        Section("Updates") {
            Item(R.drawable.ic_update, "Titip ${state.version}", state.update?.let { "${it.version} is available" } ?: "The version on this phone") {
                FilledTonalButton(actions::checkUpdate, enabled = !state.updating) { Text("Check") }
            }
            Choice(R.drawable.ic_clock, "Check every day", "You decide when to install", state.updatesDaily, "Check for updates every day") { actions.updateDaily(it) }
        }
        Section("Group") {
            Item(R.drawable.ic_unlink, "Leave this group", "This phone stops syncing") {
                FilledTonalButton(unpair, colors = badColors()) { Text("Leave…") }
            }
        }
    }

@Composable
private fun badColors() = ButtonDefaults.filledTonalButtonColors(MaterialTheme.colorScheme.errorContainer, MaterialTheme.colorScheme.onErrorContainer)

/** The battery of a device, and whether it belongs to somebody else. */
private fun more(d: Device, state: UiState, all: Boolean) = listOfNotNull(
    state.abouts[d.id]?.takeIf { it.battery != null && state.ways[d.id].let { w -> w != null && w != TitipApp.Way.OFFLINE } }
        ?.let { "battery ${it.battery}%" + if (it.plugged && all) ", plugged in" else "" },
    "Someone else's".takeIf { d.guest }).joinToString(", ").ifEmpty { null }

/** Another device looks for this phone. */
@Composable
fun Ringing(by: String, stop: () -> Unit) = AlertDialog(stop, { Button(stop) { Text("Stop") } },
    icon = { Symbol(R.drawable.ic_bell, null) }, title = { Text("Here is your phone") }, text = { Text("“$by” is looking for it.") })

/** What this phone shares with a device. */
@Composable
private fun DeviceSheet(d: Device, state: UiState, actions: Actions, share: () -> Unit, show: () -> Unit, remove: () -> Unit, close: () -> Unit) {
    val perm = state.perms[d.id] ?: return
    val way = state.ways[d.id]
    Sheet(d.name, if (way == null) null else {{ Route(way, more(d, state, true)) }}, close) {
        val about = state.abouts[d.id]
        if (about?.ring == true) Section("Find it") {
            Item(R.drawable.ic_bell, "Ring this phone", if (about.ringing) "It is ringing now" else "For a minute, even if it is on silent") {
                FilledTonalButton({ actions.ring(d, !about.ringing) }) { Text(if (about.ringing) "Stop" else "Ring") }
            }
        }
        Section("Shared with it") {
            Choice(R.drawable.ic_clipboard, if (state.isGuest) "Clipboard" else "Part of the shared clipboard", when {
                !state.isGuest -> "When off, none of your devices share with it automatically"
                state.clip -> "What you send goes to it, and what it copies arrives here"
                else -> "The group does not share its clipboard with this phone"
            }, if (state.isGuest) perm.clipboard else d.clip, "Clipboard for ${d.name}", state.clip || !state.isGuest) { actions.shareClipboard(d, it) }
            Choice(R.drawable.ic_file, "Files", "You can send files to each other", perm.files, "Files for ${d.name}") { actions.allowFiles(d, it) }
        }
        // Only computers that are new enough can show them.
        val shows = d.id in state.noteTargets
        if (!d.guest && !state.isGuest && (shows || about?.notes == true)) Section("Notifications") {
            Choice(R.drawable.ic_bell, "Show them on this computer", when {
                !shows -> "With their buttons, and you can reply there"
                state.notesAllowed -> "New ones appear there, and can be answered"
                else -> "Needs access to notifications. Tap to allow it."
            }, shows && state.notesAllowed, "Notifications for ${d.name}") { if (it) show() else actions.showNotes(d, false) }
        }
        val chosen = d.id in state.browsers
        val open = chosen && state.filesAllowed
        Section("What it may do on this phone") {
            Choice(R.drawable.ic_folder, "Browse files", when {
                !chosen -> "Cannot see this phone's files"
                state.filesAllowed -> "Can browse this phone's files"
                else -> "Needs the All files access permission"
            }, open, "File access for ${d.name}") { if (it) share() else actions.allowBrowsing(d, false) }
            if (open) Choice(R.drawable.ic_eye, "Read-only", if (d.id in state.lookers) "It can look and download only"
                else "Off: it can also change and delete files", d.id in state.lookers, "Read-only for ${d.name}") { actions.setReadonly(d, it) }
        }
        if (!state.isGuest) Section("Whose device is it?") {
            Choice(R.drawable.ic_person, "Someone else's device", if (d.guest) "Cannot add or remove devices"
                else "Yours. It can add and remove devices.", d.guest, "Someone else owns ${d.name}") { actions.setGuest(d, it) }
            Item(R.drawable.ic_unlink, "Remove this device", "It stops syncing at once") {
                FilledTonalButton(remove, Modifier.semantics { contentDescription = "Remove ${d.name}" }, colors = badColors()) { Text("Remove…") }
            }
        }
    }
}

private fun via(t: Transfer) = when (t.direct) {
    null -> ""
    true -> " over the local network"
    false -> " through Cloudflare"
}

/** The state of the connection, and the main thing to do with it. */
@Composable
private fun StatusCard(status: Status, state: UiState, actions: Actions) {
    val c = MaterialTheme.colorScheme
    val (back, front, hint) = when (status) {
        Status.CONNECTED -> Triple(c.primaryContainer, c.onPrimaryContainer, if (state.clip) "What you copy on your devices appears here."
            else "This phone is not part of the shared clipboard.")
        Status.CONNECTING -> Triple(c.surfaceContainerHigh, c.onSurface, "This usually takes a second.")
        Status.LOCAL -> Triple(c.primaryContainer, c.onPrimaryContainer, "No internet, but your computer is on this network.")
        Status.OFFLINE -> Triple(c.surfaceContainerHigh, c.onSurface, "Reconnects by itself.")
        Status.JOINING -> Triple(c.surfaceContainerHigh, c.onSurface, "Keep the pairing code open on the other device.")
        Status.REJECTED -> Triple(c.errorContainer, c.onErrorContainer, "This phone was removed. Pair it again to keep syncing.")
        Status.BAD_CODE -> Triple(c.errorContainer, c.onErrorContainer,
            "It was already used, replaced or older than five minutes. Show a new code on your computer.")
    }
    val background by animateColorAsState(back, label = "status")
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(background).padding(20.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(10.dp).clip(CircleShape).background(when (status) {
                Status.CONNECTED, Status.LOCAL -> Good
                Status.REJECTED, Status.BAD_CODE -> c.error
                else -> Waiting
            }))
            Text(status.text, Modifier.padding(start = 10.dp), front, style = MaterialTheme.typography.titleLarge)
        }
        Text(hint, Modifier.padding(top = 4.dp), front.copy(alpha = 0.8f), style = MaterialTheme.typography.bodyMedium)
        if (status.failed) Button(actions::unpair, Modifier.padding(top = 16.dp).fillMaxWidth().height(52.dp),
            colors = ButtonDefaults.buttonColors(c.error, c.onError)) { Text("Pair again", style = MaterialTheme.typography.titleMedium) }
        else Row(Modifier.padding(top = 16.dp).fillMaxWidth().height(52.dp), Arrangement.spacedBy(2.dp)) {
            val more = state.devices.size > 1
            Button(actions::send, Modifier.weight(1f).fillMaxHeight(), enabled = state.devices.isNotEmpty(),
                shape = if (more) RoundedCornerShape(26.dp, 6.dp, 6.dp, 26.dp) else CircleShape) {
                Symbol(R.drawable.ic_send, null)
                Text("Send clipboard", Modifier.padding(start = 10.dp), style = MaterialTheme.typography.titleMedium)
            }
            if (more) Button(actions::sendToOne, Modifier.width(56.dp).fillMaxHeight(), shape = RoundedCornerShape(6.dp, 26.dp, 26.dp, 6.dp),
                contentPadding = PaddingValues(end = 4.dp)) { Symbol(R.drawable.ic_expand, "Send clipboard to one device") }
        }
    }
}

/** What can be done with a device. */
@Composable
private fun RowScope.Act(@DrawableRes icon: Int, text: String, label: String, act: () -> Unit) =
    FilledTonalButton(act, Modifier.weight(1f).semantics { contentDescription = label },
        contentPadding = PaddingValues(horizontal = 6.dp)) {
        Icon(painterResource(icon), null, Modifier.size(18.dp))
        Spacer(Modifier.width(6.dp))
        Label(text)
    }
