package id.titip.app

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
import android.os.Build
import android.os.Handler
import android.os.Looper

private const val CHANNEL = "sync"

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
        }
    }

    private val wake = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) { app.relay?.check() }
    }

    override fun onCreate() {
        super.onCreate()
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Connection", NotificationManager.IMPORTANCE_LOW)
                .apply { setShowBadge(false) })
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

class StartReceiver : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) = (c.applicationContext as TitipApp).start()
}
