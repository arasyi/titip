package id.titip.app

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.Ringtone
import android.media.RingtoneManager
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.VibrationAttributes
import android.os.VibrationEffect
import android.os.Vibrator
import android.util.Log

private const val RING_MS = 60_000L

/**
 * Makes this phone ring like an alarm, so that it is heard on silent, too.
 * Android 17 lets an app in the background do that only as an alarm, and with the permission for exact alarms.
 */
class Ringer(private val context: Context, private val onChange: () -> Unit) {
    private val main = Handler(Looper.getMainLooper())
    private val audio = context.getSystemService(AudioManager::class.java)
    private val vibrator = context.getSystemService(Vibrator::class.java)
    private val awake = context.getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "titip:ring").apply { setReferenceCounted(false) }
    private val stop = Runnable { stop() }
    private var tone: Ringtone? = null
    private val prefs = context.getSharedPreferences("ui", Context.MODE_PRIVATE)

    /** How loud alarms were before, while they are louder than that. Kept, in case Android ends the app in between. */
    private var volume: Int?
        get() = prefs.getInt("alarm-volume", -1).takeIf { it >= 0 }
        set(v) { prefs.edit().putInt("alarm-volume", v ?: -1).commit() }

    init { restore() }

    private fun restore() {
        val v = volume ?: return
        try { audio.setStreamVolume(AudioManager.STREAM_ALARM, v, 0) } catch (e: Exception) { Log.w("Titip", "volume: $e") }
        volume = null
    }

    /** The name of the device that asked for it, while it rings. */
    var by: String? = null
        private set

    /** Asked again, it rings longer. */
    fun start(name: String) {
        main.removeCallbacks(stop)
        main.postDelayed(stop, RING_MS)
        if (by != null) return
        by = name
        awake.acquire(RING_MS + 5000)
        try {
            volume = audio.getStreamVolume(AudioManager.STREAM_ALARM)
            audio.setStreamVolume(AudioManager.STREAM_ALARM, audio.getStreamMaxVolume(AudioManager.STREAM_ALARM), 0)
            val sound = listOf(RingtoneManager.TYPE_RINGTONE, RingtoneManager.TYPE_ALARM, RingtoneManager.TYPE_NOTIFICATION)
                .firstNotNullOfOrNull { RingtoneManager.getActualDefaultRingtoneUri(context, it) }
            tone = sound?.let { RingtoneManager.getRingtone(context, it) }?.apply {
                audioAttributes = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build()
                isLooping = true
                play()
            }
            vibrator.vibrate(VibrationEffect.createWaveform(longArrayOf(0, 700, 500), 0),
                VibrationAttributes.createForUsage(VibrationAttributes.USAGE_ALARM))
        } catch (e: Exception) { // it can still vibrate, or show the notification
            Log.w("Titip", "cannot ring: $e")
        }
        Notifications.ring(context, name)
        onChange()
    }

    fun stop() {
        main.removeCallbacks(stop)
        if (by == null) return
        by = null
        tone?.stop()
        tone = null
        vibrator.cancel()
        restore()
        awake.release()
        Notifications.ring(context, null)
        onChange()
    }
}
