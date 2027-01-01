package id.titip.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.StatusBarManager
import android.content.ActivityNotFoundException
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.drawable.Icon
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.PowerManager
import android.provider.Settings
import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning

/** What the screen shows. */
data class UiState(
    val status: Status?, // null while not paired
    val devices: List<Device> = emptyList(),
    val askBackground: Boolean = false,
    val askTile: Boolean = false,
    val transfers: List<Transfer> = emptyList(),
    val browsers: Set<String> = emptySet(),
    val filesAllowed: Boolean = false,
    val askLan: Boolean = false,
    val isGuest: Boolean = false,
    /** Whether this phone takes part in the shared clipboard. */
    val clip: Boolean = true,
    val perms: Map<String, Perm> = emptyMap(),
    val ways: Map<String, TitipApp.Way> = emptyMap(),
    /** Devices that can look at files, but not change them. */
    val lookers: Set<String> = emptySet(),
    /** Devices that have keys to press. */
    val computers: Set<String> = emptySet(),
    val version: String = "",
    val update: Update? = null,
    val updating: Boolean = false,
    val updatesDaily: Boolean = true,
    val theme: TitipApp.Theme = TitipApp.Theme.AUTO,
    /** Whether what was sent and received is kept, and what that is. */
    val history: Boolean = true,
    val clips: List<Clip> = emptyList(),
    /** Whether anything shares the clipboard with this phone. */
    val sharing: Boolean = false,
    val abouts: Map<String, TitipApp.About> = emptyMap(),
    /** The device that lets this phone ring now. */
    val ringing: String? = null,
    /** Computers that show the notifications of this phone, and whether Android lets Titip see them. */
    val noteTargets: Set<String> = emptySet(),
    val notesAllowed: Boolean = false,
)

class MainActivity : ComponentActivity() {
    private val app get() = application as TitipApp
    private var state by mutableStateOf(UiState(null))
    private var askedNotifications = false
    private var fileTarget: String? = null
    private var fileDir: String? = null
    private val pickFiles = registerForActivityResult(ActivityResultContracts.GetMultipleContents()) {
        if (it.isNotEmpty()) app.sendFiles(it, fileTarget, fileDir)
    }
    private val refresh: () -> Unit = ::update

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            val explorer = app.explorer
            val device = state.devices.find { it.id == explorer?.device }
            val control = app.control
            val controlled = state.devices.find { it.id == control?.device }
            if (explorer != null && device != null) ExplorerScreen(explorer, device.name, state.ways[device.id], { app.explore(null) }) {
                fileTarget = device.id
                fileDir = explorer.path
                pickFiles.launch("*/*")
            } else if (control != null && controlled != null) {
                ControlScreen(control, controlled.name, state.ways[controlled.id]) { app.control(null) }
            } else if (app.showSources && state.status != null) SourcesScreen(app) { app.showSources = false }
            else if (app.showHistory && state.status != null) HistoryScreen(app, state) { app.showHistory = false }
            else TitipScreen(state, object : Actions {
                override fun scan() = this@MainActivity.scan()
                override fun pair(code: String) = this@MainActivity.pair(code)
                override fun unpair() = app.unpair()
                override fun sendFile(d: Device) { fileTarget = d.id; fileDir = null; pickFiles.launch("*/*") }
                override fun browse(d: Device) = app.explore(d.id)
                override fun control(d: Device) = app.control(d.id)
                override fun ring(d: Device, on: Boolean) = app.ringOther(d.id, on)
                override fun setReadonly(d: Device, on: Boolean) = app.setReadonly(d.id, on)
                override fun open(t: Transfer) = this@MainActivity.open(t)
                override fun cancel(t: Transfer) = app.cancel(t)
                override fun send() =
                    startActivity(Intent(this@MainActivity, SendActivity::class.java))
                override fun sendToOne() =
                    startActivity(Intent(this@MainActivity, SendActivity::class.java).putExtra("ask", true))
                override fun showHistory() { app.showHistory = true }
                override fun keepHistory(on: Boolean) = app.keepHistory(on)
                override fun showNotes(d: Device, on: Boolean) = this@MainActivity.showNotes(d, on)
                override fun showSources() { app.showSources = true }
                override fun setTheme(t: TitipApp.Theme) { app.theme = t }
                override fun remove(d: Device) { app.relay?.remove(d.id) }
                override fun allowBrowsing(d: Device, on: Boolean) = this@MainActivity.allowBrowsing(d, on)
                override fun setGuest(d: Device, guest: Boolean) { app.relay?.setGuest(d.id, guest) }
                override fun allowFiles(d: Device, on: Boolean) { app.relay?.allowFiles(d.id, on) }
                override fun joinClipboard(on: Boolean) { app.group?.let { app.relay?.shareClipboard(it.device, on) } }
                override fun shareClipboard(d: Device, on: Boolean) { app.relay?.shareClipboard(d.id, on) }
                override fun checkUpdate() = app.updates.check(true)
                override fun installUpdate() = this@MainActivity.installUpdate()
                override fun updateDaily(on: Boolean) { app.updates.daily = on }
                override fun allowLan() = this@MainActivity.allowLan()
                override fun allowBackground() = this@MainActivity.allowBackground()
                override fun addTile() = this@MainActivity.addTile()
            })
            state.ringing?.let { by -> TitipTheme { Ringing(by) { app.ringer.stop() } } }
        }
    }

    /** While the remote control is open, the volume buttons belong to it. */
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val up = event.keyCode == KeyEvent.KEYCODE_VOLUME_UP
        val control = app.control
        if (control == null || !(up || event.keyCode == KeyEvent.KEYCODE_VOLUME_DOWN)) return super.dispatchKeyEvent(event)
        if (event.action == KeyEvent.ACTION_DOWN) control.volumeKey(up, event.repeatCount)
        return true
    }

    /** Another theme: the screen redraws itself, but the clock and the other signs of the phone need a hint. */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        enableEdgeToEdge()
    }

    override fun onResume() {
        super.onResume()
        app.start()
        app.observe(refresh)
        app.watch(true)
    }

    override fun onPause() {
        app.watch(false)
        app.forget(refresh)
        super.onPause()
    }

    private fun update() {
        val group = app.group
        val exempt = getSystemService(PowerManager::class.java)
            .isIgnoringBatteryOptimizations(packageName)
        state = if (group == null) UiState(null) else UiState(
            app.status ?: Status.CONNECTING,
            if (group.invite == null) group.peers else emptyList(), !exempt, !app.tileAdded, app.transfers,
            app.allowedBrowsers, Environment.isExternalStorageManager(), lanBlocked(), group.isGuest, group.me.clip,
            group.peers.associate { it.id to group.perm(it.id) },
            if (app.status == Status.CONNECTED || app.status == Status.LOCAL) app.ways else emptyMap(), app.lookers, app.computers,
            app.updates.version, app.updates.available, app.updates.busy, app.updates.daily, app.theme,
            app.history.on, app.history.items, app.clipTargets.isNotEmpty(),
            app.abouts, app.ringer.by, app.noteTargets.toSet(), app.notes.isAllowed)
        app.toOpen?.let { app.toOpen = null; open(it) }
        // The connection's notification only matters once there is a connection.
        if (group != null && !askedNotifications &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            askedNotifications = true
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
    }

    private fun open(t: Transfer) {
        try {
            startActivity(Notifications.openFile(t.uri ?: return, this))
        } catch (e: ActivityNotFoundException) {
            app.toast("No app can open this file")
        }
    }

    private fun scan() {
        val options = GmsBarcodeScannerOptions.Builder()
            .setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
        GmsBarcodeScanning.getClient(this, options).startScan()
            .addOnSuccessListener { pair(it.rawValue.orEmpty()) }
            .addOnFailureListener { app.toast("Scanner is not ready: ${it.message}") }
    }

    private fun pair(code: String) {
        try {
            val name = Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)
            app.pair(Group.fromPairing(code, name ?: Build.MODEL))
        } catch (e: IllegalArgumentException) {
            app.toast(e.message ?: "Not a valid pairing code")
        }
    }

    /** Since Android 17, apps need a permission to reach other devices on the same network. */
    private fun lanBlocked() = Build.VERSION.SDK_INT >= 37 &&
        checkSelfPermission(Manifest.permission.ACCESS_LOCAL_NETWORK) != PackageManager.PERMISSION_GRANTED

    private val requestLan = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        // Android does not ask again after a second refusal; then only the settings help.
        if (!granted && !shouldShowRequestPermissionRationale(Manifest.permission.ACCESS_LOCAL_NETWORK)) startActivity(
            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName")))
        update()
    }

    private val allowInstall = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        if (packageManager.canRequestPackageInstalls()) app.updates.install()
    }

    /** Before the first update, the user has to let Titip install apps. */
    private fun installUpdate() {
        if (packageManager.canRequestPackageInstalls()) app.updates.install()
        else allowInstall.launch(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName")))
    }

    private fun showNotes(d: Device, on: Boolean) {
        app.showNotes(d.id, on)
        if (on && !app.notes.isAllowed) startActivity(app.notes.settings)
    }

    private fun allowLan() = requestLan.launch(Manifest.permission.ACCESS_LOCAL_NETWORK)

    private fun allowBrowsing(d: Device, on: Boolean) {
        app.allowBrowsing(d.id, on)
        if (on && !Environment.isExternalStorageManager()) startActivity(
            Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:$packageName")))
    }

    @SuppressLint("BatteryLife") // a permanent connection is the purpose of this app
    private fun allowBackground() = startActivity(
        Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName")))

    private fun addTile() = getSystemService(StatusBarManager::class.java).requestAddTileService(
        ComponentName(this, SendTile::class.java), "Send clipboard",
        Icon.createWithResource(this, R.drawable.ic_sync), mainExecutor) {
        if (it == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED) app.tileAdded = true
    }
}
