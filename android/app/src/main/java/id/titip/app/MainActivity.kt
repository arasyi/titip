package id.titip.app

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.app.StatusBarManager
import android.content.ComponentName
import android.content.Intent
import android.graphics.drawable.Icon
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.view.View
import android.view.WindowInsets
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning

class MainActivity : Activity() {
    private val app get() = application as TitipApp
    private lateinit var status: TextView
    private lateinit var paired: List<View>
    private lateinit var unpaired: List<View>
    private lateinit var battery: Button
    private val refresh: () -> Unit = ::show

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val pad = (20 * resources.displayMetrics.density).toInt()
        val list = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, pad, pad, pad)
        }
        fun button(label: String, f: () -> Unit) = Button(this).apply {
            text = label
            isAllCaps = false
            setOnClickListener { f() }
            list.addView(this)
        }
        status = TextView(this).apply { textSize = 20f; setPadding(0, 0, 0, pad); list.addView(this) }
        unpaired = listOf(
            button("Scan pairing code", ::scan),
            button("Enter pairing code", ::enter),
        )
        battery = button("Allow running in the background", ::allowBackground)
        paired = listOfNotNull(
            button("Send clipboard") { startActivity(Intent(this, SendActivity::class.java)) },
            if (Build.VERSION.SDK_INT >= 33) button("Add Quick Settings tile", ::addTile) else null,
            button("Remove a device", ::remove),
            button("Unpair this phone", ::unpair),
        )
        setContentView(ScrollView(this).apply {
            addView(list)
            setOnApplyWindowInsetsListener { v, insets ->
                val b = insets.getInsets(
                    WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                v.setPadding(b.left, b.top, b.right, b.bottom)
                insets
            }
        })
        if (Build.VERSION.SDK_INT >= 33) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
    }

    override fun onResume() {
        super.onResume()
        app.start()
        app.observe(refresh)
    }

    override fun onPause() {
        app.forget(refresh)
        super.onPause()
    }

    private fun show() {
        val isPaired = app.group != null
        val others = app.group?.takeIf { it.invite == null }?.peers.orEmpty()
        status.text = (listOf(app.statusText) + others.map { "•  ${it.name}" }).joinToString("\n")
        paired.forEach { it.visibility = if (isPaired) View.VISIBLE else View.GONE }
        unpaired.forEach { it.visibility = if (isPaired) View.GONE else View.VISIBLE }
        val exempt = getSystemService(PowerManager::class.java)
            .isIgnoringBatteryOptimizations(packageName)
        battery.visibility = if (isPaired && !exempt) View.VISIBLE else View.GONE
    }

    private fun scan() {
        val options = GmsBarcodeScannerOptions.Builder()
            .setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
        GmsBarcodeScanning.getClient(this, options).startScan()
            .addOnSuccessListener { pair(it.rawValue.orEmpty()) }
            .addOnFailureListener { app.toast("Scanner is not ready: ${it.message}") }
    }

    private fun enter() {
        val field = EditText(this).apply { hint = "titip://pair?…" }
        AlertDialog.Builder(this).setTitle("Pairing code").setView(field)
            .setPositiveButton("Pair") { _, _ -> pair(field.text.toString()) }
            .setNegativeButton("Cancel", null).show()
    }

    private fun pair(code: String) {
        try {
            val name = Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)
            app.pair(Group.fromPairing(code, name ?: Build.MODEL))
        } catch (e: IllegalArgumentException) {
            app.toast(e.message ?: "Not a valid pairing code")
        }
    }

    private fun remove() {
        val peers = app.group?.peers.orEmpty()
        AlertDialog.Builder(this).setTitle("Remove which device?")
            .setItems(peers.map { it.name }.toTypedArray()) { _, i ->
                AlertDialog.Builder(this).setTitle("Remove “${peers[i].name}”?")
                    .setMessage("It stops syncing at once. To use it again, pair it again.")
                    .setPositiveButton("Remove") { _, _ -> app.relay?.remove(peers[i].id) }
                    .setNegativeButton("Cancel", null).show()
            }
            .setNegativeButton("Cancel", null).show()
    }

    private fun unpair() {
        AlertDialog.Builder(this).setTitle("Unpair this phone?")
            .setPositiveButton("Unpair") { _, _ -> app.pair(null) }
            .setNegativeButton("Cancel", null).show()
    }

    @SuppressLint("BatteryLife") // a permanent connection is the purpose of this app
    private fun allowBackground() = startActivity(
        Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName")))

    @SuppressLint("NewApi") // the button only exists on Android 13 and later
    private fun addTile() = getSystemService(StatusBarManager::class.java).requestAddTileService(
        ComponentName(this, SendTile::class.java), "Send clipboard",
        Icon.createWithResource(this, R.drawable.ic_sync), mainExecutor) {}
}
