package id.titip.app

import android.provider.DocumentsContract
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.os.SystemClock

private const val CHANNEL = "sync"
private const val FILES = "files"
private const val UPDATES = "updates"
private const val RING = "ring"

/** Shows folders, in the app for files. */
const val FOLDERS = "com.android.externalstorage.documents"

object Notifications {
    private val last = mutableMapOf<String, Long>()

    fun createChannels(c: Context) = c.getSystemService(NotificationManager::class.java)
        .createNotificationChannels(listOf(
            NotificationChannel(CHANNEL, "Connection", NotificationManager.IMPORTANCE_LOW)
                .apply { setShowBadge(false) },
            NotificationChannel(FILES, "Files", NotificationManager.IMPORTANCE_DEFAULT),
            NotificationChannel(UPDATES, "Updates", NotificationManager.IMPORTANCE_LOW),
            // Its sound is played apart from it, as loud as an alarm.
            NotificationChannel(RING, "Find this phone", NotificationManager.IMPORTANCE_HIGH)
                .apply { setSound(null, null); lockscreenVisibility = Notification.VISIBILITY_PUBLIC }))

    /** Says who lets this phone ring, or nothing any more. */
    fun ring(c: Context, by: String?) {
        val manager = c.getSystemService(NotificationManager::class.java)
        if (by == null) return manager.cancel(4)
        val stop = PendingIntent.getBroadcast(c, 4, Intent(c, QuietReceiver::class.java), PendingIntent.FLAG_IMMUTABLE)
        manager.notify(4, Notification.Builder(c, RING).setSmallIcon(R.drawable.ic_bell)
            .setContentTitle("Here is your phone").setContentText("“$by” is looking for it")
            .setCategory(Notification.CATEGORY_ALARM).setVisibility(Notification.VISIBILITY_PUBLIC)
            .setContentIntent(PendingIntent.getActivity(c, 4, Intent(c, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
            .setDeleteIntent(stop)
            .addAction(Notification.Action.Builder(Icon.createWithResource(c, R.drawable.ic_mute), "Stop", stop).build())
            .setOngoing(true).build())
    }

    fun update(c: Context, u: Update) = c.getSystemService(NotificationManager::class.java).notify(3,
        Notification.Builder(c, UPDATES).setSmallIcon(R.drawable.ic_sync)
            .setContentTitle("Titip ${u.version} is available").setContentText("Tap to open Titip and update")
            .setContentIntent(PendingIntent.getActivity(c, 3, Intent(c, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
            .setAutoCancel(true).build())

    /** Progress and result of a transfer. Files sent successfully leave no notification. */
    fun show(c: Context, t: Transfer) {
        val manager = c.getSystemService(NotificationManager::class.java)
        val active = !t.finished && t.error == null
        val now = SystemClock.elapsedRealtime()
        // Android drops updates that come too fast, and could then drop the last one.
        if (active && t.done > 0 && now - (last[t.id] ?: 0) < 700) return
        if (active) last[t.id] = now else last.remove(t.id)
        if (t.finished && !t.incoming) return manager.cancel(t.id, 2)
        val target = t.uri?.let { openFile(it, c) } ?: Intent(c, MainActivity::class.java)
        val n = Notification.Builder(c, FILES)
            .setSmallIcon(R.drawable.ic_sync)
            .setContentTitle(t.name)
            .setContentText(t.error?.let { "Failed: $it" }
                ?: if (t.finished) (t.note ?: "Received") + if (t.uri != null) ", tap to open" else "" else if (t.incoming) "Receiving…" else "Sending…")
            .setContentIntent(PendingIntent.getActivity(c, t.id.hashCode(), target,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
            .setOnlyAlertOnce(active)
            .setOngoing(active)
            .setAutoCancel(!active)
        if (active) n.setProgress(100, if (t.size > 0) (t.done * 100 / t.size).toInt() else 0, false)
        manager.notify(t.id, 2, n.build())
    }

    fun openFile(uri: Uri, c: Context): Intent = Intent(Intent.ACTION_VIEW)
        .setDataAndType(uri, if (uri.authority == FOLDERS) DocumentsContract.Document.MIME_TYPE_DIR else c.contentResolver.getType(uri))
        // The app for files can read folders anyway, and Titip could not allow it.
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or if (uri.authority == FOLDERS) 0 else Intent.FLAG_GRANT_READ_URI_PERMISSION)
}

/** Keeps the process alive and tells the relay connection about network changes and wake-ups. */
class SyncService : Service() {
    private val app get() = application as TitipApp
    private val update: () -> Unit = {
        getSystemService(NotificationManager::class.java).notify(1, notification())
    }

    private val network = object : ConnectivityManager.NetworkCallback() {
        private var current: Network? = null
        override fun onAvailable(n: Network) {
            // The first call only reports the network already in use.
            val switched = current != null && current != n
            current = n
            // A socket stays on the network it was opened on, so move it at once.
            if (switched) app.relay?.connect() else app.relay?.check()
            app.wake()
        }
    }

    private val wake = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) { app.relay?.check(); app.wake() }
    }

    override fun onCreate() {
        super.onCreate()
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(1, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING)
        } else {
            startForeground(1, notification())
        }
        app.observe(update)
        getSystemService(ConnectivityManager::class.java)
            .registerDefaultNetworkCallback(network, Handler(Looper.getMainLooper()))
        registerReceiver(wake, IntentFilter(Intent.ACTION_SCREEN_ON))
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // After Android restarts the process, nothing else has opened the connection yet.
        if (app.relay == null) {
            if (app.group == null) stopSelf() else app.start()
        }
        return START_STICKY
    }

    override fun onDestroy() {
        app.forget(update)
        getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(network)
        unregisterReceiver(wake)
        getSystemService(NotificationManager::class.java).cancel(1)
        super.onDestroy()
    }

    override fun onBind(intent: Intent?) = null

    private fun notification(): Notification {
        fun open(c: Class<*>) = PendingIntent.getActivity(this, 0,
            Intent(this, c).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE)
        val icon = Icon.createWithResource(this, R.drawable.ic_sync)
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(icon)
            .setContentTitle(app.statusText)
            .setContentIntent(open(MainActivity::class.java))
            .addAction(Notification.Action.Builder(icon, "Send clipboard",
                open(SendActivity::class.java)).build())
            .setOngoing(true)
            .build()
    }
}

/** The button in the notification while the phone rings. */
class QuietReceiver : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) = (c.applicationContext as TitipApp).ringer.stop()
}

class StartReceiver : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) {
        // Android allows this only for a short time after an update. If that is over, it starts when it is opened.
        try { (c.applicationContext as TitipApp).start() } catch (e: IllegalStateException) { Log.i("Titip", "cannot start by itself: $e") }
    }
}
