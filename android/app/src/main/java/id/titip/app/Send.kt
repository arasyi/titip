package id.titip.app

import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** Asks which device gets something. The last choice, if there is one, is for no device in particular. */
@OptIn(ExperimentalMaterial3Api::class)
private fun ComponentActivity.choose(title: String, peers: List<Device>, all: String?, then: (String?) -> Unit) {
    enableEdgeToEdge()
    // Reading a large file can take a while, so the question goes away first.
    fun chosen(to: String?) { setContent {}; then(to) }
    setContent { TitipTheme {
        ModalBottomSheet({ finish() }, sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded))) {
            Column(Modifier.verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 24.dp)) {
                Text(title, Modifier.padding(start = 16.dp, bottom = 16.dp), style = MaterialTheme.typography.titleLarge)
                val app = application as TitipApp
                Section(null) {
                    for (d in peers) Line(Modifier.clickable { chosen(d.id) },
                        { Badge(kind(d, app.computers, app.ways[d.id])) }, d.name)
                    if (all != null) Line(Modifier.clickable { chosen(null) }, { Badge(R.drawable.ic_devices) }, all)
                }
            }
        }
    } }
}

/** Invisible. Reads the clipboard once it has focus, sends it, and closes. */
class SendActivity : ComponentActivity() {
    private var done = false

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || done) return
        done = true
        val clip = getSystemService(ClipboardManager::class.java).primaryClip
        val item = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)
        val text = item?.text
        val picture = item?.uri?.takeIf { text.isNullOrEmpty() && it.scheme == "content" &&
            (contentResolver.getType(it) ?: clip.description.getMimeType(0)).startsWith("image/") }
        val secret = clip?.description?.extras?.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE) == true
        val app = application as TitipApp
        val peers = app.group?.takeIf { it.invite == null }?.peers.orEmpty()
        // A phone that does not share its clipboard can still send it to one device.
        val ask = intent.getBooleanExtra("ask", false) || app.clipTargets.isEmpty()
        fun send(to: String?) {
            // The permission to read the picture ends with this activity.
            if (picture != null) return app.sendPicture(picture, to, secret) { finish() }
            app.send(text?.toString(), to, secret)
            finish()
        }
        if (ask && peers.isNotEmpty() && (picture != null || !text.isNullOrEmpty())) {
            return choose("Send clipboard to", peers, if (app.clipTargets.size > 1) "Shared clipboard" else null, ::send)
        }
        send(null)
    }
}

/** Target of the share sheet and of the text selection menu. */
class ShareActivity : ComponentActivity() {
    private val app get() = application as TitipApp

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uris = when (intent.action) {
            Intent.ACTION_SEND_MULTIPLE ->
                intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            else -> listOfNotNull(intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java))
        }
        if (uris.isEmpty()) {
            val text = intent.getCharSequenceExtra(Intent.EXTRA_PROCESS_TEXT)
                ?: intent.getCharSequenceExtra(Intent.EXTRA_TEXT)
            val all = app.group?.takeIf { it.invite == null }?.peers.orEmpty()
            val sharing = app.clipTargets.size
            if (all.size == sharing || text.isNullOrEmpty()) {
                app.send(text?.toString())
                return finish()
            }
            return choose("Send to", all, if (sharing > 1) "Shared clipboard" else null) { app.send(text.toString(), it); finish() }
        }
        val peers = app.fileTargets
        if (peers.size < 2) return sendTo(uris, null)
        choose("Send to", peers, "All devices") { sendTo(uris, it) }
    }

    private fun sendTo(uris: List<Uri>, to: String?) {
        val peers = app.fileTargets
        val name = (peers.find { it.id == to } ?: peers.singleOrNull())?.name ?: "all devices"
        val what = if (uris.size == 1) "file" else "${uris.size} files"
        if (peers.isNotEmpty()) app.toast("Sending $what to $name…")
        app.sendFiles(uris, to) { finish() }
    }
}

class SendTile : TileService() {
    override fun onTileAdded() { (application as TitipApp).tileAdded = true }
    override fun onTileRemoved() { (application as TitipApp).tileAdded = false }

    override fun onStartListening() {
        qsTile?.apply { state = Tile.STATE_INACTIVE; updateTile() }
    }

    @SuppressLint("StartActivityAndCollapseDeprecated")
    override fun onClick() {
        val i = Intent(this, SendActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Build.VERSION.SDK_INT >= 34) {
            startActivityAndCollapse(
                PendingIntent.getActivity(this, 0, i, PendingIntent.FLAG_IMMUTABLE))
        } else {
            @Suppress("DEPRECATION") startActivityAndCollapse(i)
        }
    }
}
