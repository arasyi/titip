package id.titip.app

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.app.PendingIntent
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

/** Invisible. Reads the clipboard once it has focus, sends it, and closes. */
class SendActivity : Activity() {
    private var done = false

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || done) return
        done = true
        val clip = getSystemService(ClipboardManager::class.java).primaryClip
        val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text
        (application as TitipApp).send(text?.toString())
        finish()
    }
}

/** Target of the share sheet and of the text selection menu. */
class ShareActivity : Activity() {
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
            app.send(text?.toString())
            return finish()
        }
        val peers = app.group?.peers.orEmpty()
        if (peers.size < 2) return sendTo(uris, null)
        val night = resources.configuration.isNightModeActive
        AlertDialog.Builder(this, if (night) android.R.style.Theme_DeviceDefault_Dialog_Alert
                else android.R.style.Theme_DeviceDefault_Light_Dialog_Alert)
            .setTitle("Send to")
            .setItems((peers.map { it.name } + "All devices").toTypedArray()) { _, i ->
                sendTo(uris, peers.getOrNull(i)?.id)
            }
            .setOnCancelListener { finish() }.show()
    }

    private fun sendTo(uris: List<Uri>, to: String?) {
        val peers = app.group?.peers.orEmpty()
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
