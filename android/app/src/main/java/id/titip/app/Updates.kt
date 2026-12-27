package id.titip.app

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Handler
import android.os.Looper
import android.util.Log
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONObject
import java.io.IOException
import java.security.KeyFactory
import java.security.MessageDigest
import java.security.Signature
import java.security.spec.X509EncodedKeySpec
import java.util.Base64
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

private const val PAGE = "https://arasyi.github.io/titip/"
/** The same as in update-key.pub. */
private const val KEY = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEE61u2WgpJ9K7GKv4b0I2WsNCs0xp71IIEFnOp8e65kemHPs+XudTpsVijgtYZLlPr3B6MnDa7eabNGHGLGsVSA=="
private const val DAY_MS = 24 * 3600 * 1000L
private const val MAX_SIZE = 200_000_000L

/** A newer version of this app. */
data class Update(val version: String, val notes: String, val path: String, val size: Long, val sha256: String) {
    companion object {
        private fun number(v: String) = v.split('.').map { it.toInt() }.also { require(it.size == 3) }

        /** Returns the release if it is genuine and newer than [mine]. PROTOCOL.md describes the text. */
        fun read(text: String, mine: String, key: String = KEY): Update? {
            val signed = JSONObject(text)
            val data = signed.getString("data")
            val public = KeyFactory.getInstance("EC").generatePublic(X509EncodedKeySpec(Base64.getDecoder().decode(key)))
            val good = Signature.getInstance("SHA256withECDSA").run {
                initVerify(public)
                update(data.toByteArray())
                verify(Base64.getDecoder().decode(signed.getString("sig")))
            }
            if (!good) throw IOException("the update is not signed by Titip")
            val r = JSONObject(data)
            val (new, old) = number(r.getString("version")) to number(mine)
            if ((0..2).map { new[it].compareTo(old[it]) }.firstOrNull { it != 0 } != 1) return null
            val f = r.getJSONObject("files").optJSONObject("android") ?: return null
            return Update(r.getString("version"), r.getString("notes"), f.getString("path"), f.getLong("size"), f.getString("sha256"))
        }
    }
}

/** Finds new versions, and hands them to Android, which asks the user. Runs on the main thread. */
class Updates(private val c: Context, private val changed: () -> Unit, private val tell: (String) -> Unit) {
    private val prefs = c.getSharedPreferences("updates", Context.MODE_PRIVATE)
    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor()
    private val http by lazy { OkHttpClient.Builder().callTimeout(5, TimeUnit.MINUTES).build() }
    val version: String = c.packageManager.getPackageInfo(c.packageName, 0).versionName ?: "0.0.0"

    var available: Update? = null
        private set
    /** Looking or downloading. */
    var busy = false
        private set
    var daily: Boolean
        get() = prefs.getBoolean("daily", true)
        set(v) { prefs.edit().putBoolean("daily", v).apply(); changed() }

    fun checkDaily() {
        if (daily && System.currentTimeMillis() - prefs.getLong("last", 0) !in 0..DAY_MS) check(false)
    }

    /** Problems are only shown if the user [asked]. */
    fun check(asked: Boolean) = work({ get("latest.json") { Update.read(it.string(), version) } }) { r ->
        r.onSuccess {
            prefs.edit().putLong("last", System.currentTimeMillis()).apply()
            available = it
            if (it == null) { if (asked) tell("This is the newest version") }
            else if (prefs.getString("told", null) != it.version) {
                prefs.edit().putString("told", it.version).apply()
                Notifications.update(c, it)
            }
        }.onFailure { if (asked) tell("Cannot look for a new version: ${it.message}") }
    }

    fun install() {
        val u = available ?: return
        work({ get(u.path) { commit(u, it.byteStream()) } }) { r ->
            r.onFailure { tell("The update was not installed: ${it.message}") }
        }
    }

    private fun <T> work(f: () -> T, done: (Result<T>) -> Unit) {
        if (busy) return
        busy = true
        changed()
        worker.execute {
            val r = runCatching(f).onFailure { Log.w("Titip", "update: $it") }
            main.post { busy = false; done(r); changed() }
        }
    }

    private fun <T> get(path: String, read: (okhttp3.ResponseBody) -> T): T =
        http.newCall(Request.Builder().url(PAGE + path).build()).execute().use {
            if (!it.isSuccessful) throw IOException("the server answered ${it.code}")
            read(it.body)
        }

    private fun commit(u: Update, from: java.io.InputStream) {
        if (u.size > MAX_SIZE) throw IOException("it is too large")
        val installer = c.packageManager.packageInstaller
        installer.mySessions.forEach { runCatching { installer.abandonSession(it.sessionId) } }
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        params.setAppPackageName(c.packageName)
        val id = installer.createSession(params)
        try {
            installer.openSession(id).use { s ->
                val hash = MessageDigest.getInstance("SHA-256")
                s.openWrite("titip.apk", 0, u.size).use { out ->
                    val b = ByteArray(65536)
                    var total = 0L
                    while (true) {
                        val n = from.read(b)
                        if (n < 0) break
                        total += n
                        if (total > u.size) throw IOException("the download is larger than announced")
                        hash.update(b, 0, n)
                        out.write(b, 0, n)
                    }
                    s.fsync(out)
                }
                if (hash.digest().toHex() != u.sha256) throw IOException("the download is damaged; try again later")
                // Android fills in the result, so this must be changeable. It names its receiver.
                s.commit(PendingIntent.getBroadcast(c, 0, Intent(c, InstallReceiver::class.java),
                    PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT).intentSender)
            }
        } catch (e: Exception) {
            runCatching { installer.abandonSession(id) }
            throw e
        }
    }
}

/** What Android says about an update: that the user must agree, or why it failed. */
class InstallReceiver : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) {
        when (val status = i.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION ->
                i.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)?.let { c.startActivity(it.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
            PackageInstaller.STATUS_SUCCESS, PackageInstaller.STATUS_FAILURE_ABORTED -> {}
            else -> (c.applicationContext as TitipApp).toast("The update was not installed: " +
                (i.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE) ?: "error $status"))
        }
    }
}
