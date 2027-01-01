package id.titip.app

import android.app.KeyguardManager
import android.app.Notification
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.os.Bundle
import android.provider.Settings
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.json.JSONArray
import org.json.JSONObject
import java.security.MessageDigest

private const val MAX_TEXT = 1500
private const val MAX_ACTIONS = 3
/** How many notifications of other apps are remembered. */
private const val MAX_SENT = 200
private const val MAX_LISTED = 50

/** Android starts this when the user has allowed it, and tells it about the notifications of all apps. */
class NoteListener : NotificationListenerService() {
    private val notes get() = (application as TitipApp).notes
    override fun onListenerConnected() { notes.listener = this; (application as TitipApp).noteAccessChanged() }
    override fun onListenerDisconnected() { if (notes.listener === this) { notes.listener = null; (application as TitipApp).noteAccessChanged() } }
    override fun onNotificationPosted(n: StatusBarNotification, ranks: RankingMap) {
        val r = Ranking()
        if (!ranks.getRanking(n.key, r)) return
        notes.posted(n, r.importance, r.matchesInterruptionFilter())
    }
    override fun onNotificationRemoved(n: StatusBarNotification) = notes.removed(n.key)
}

/** One line of a conversation. Without a sender, it is from the user of this phone. */
data class Said(val by: String?, val text: String)

/** What others have said since the user answered last. Empty if the last word is the user's. */
fun unanswered(all: List<Said>, group: Boolean): String = all.takeLastWhile { it.by != null }.takeLast(5)
    .joinToString("\n") { if (group) "${it.by}: ${it.text}" else it.text }

/** Whether a notification is worth showing elsewhere: it makes itself heard here, and is not just a state. */
fun isNews(flags: Int, importance: Int, allowedNow: Boolean, category: String?, secret: Boolean) =
    flags and (Notification.FLAG_ONGOING_EVENT or Notification.FLAG_FOREGROUND_SERVICE or Notification.FLAG_GROUP_SUMMARY or
        Notification.FLAG_LOCAL_ONLY or Notification.FLAG_NO_CLEAR) == 0 &&
        importance >= 3 && allowedNow && !secret &&
        category !in setOf(Notification.CATEGORY_TRANSPORT, Notification.CATEGORY_PROGRESS, Notification.CATEGORY_SERVICE)

/** Shows the notifications of this phone on computers, and does there what the user wants. On the main thread. */
class Notes(
    private val app: TitipApp,
    /** The computers that get them now. */
    private val to: () -> List<String>,
    private val send: (to: List<String>, id: String, JSONObject) -> Unit,
) {
    private class Sent(var n: StatusBarNotification, var content: String, val to: MutableSet<String>)
    private val prefs = app.getSharedPreferences("notes", Context.MODE_PRIVATE)
    private val sent = LinkedHashMap<String, Sent>()
    /** What was done already, because a question can come twice, but a reply must not go out twice. */
    private val done = LinkedHashMap<String, JSONObject>()
    var listener: NoteListener? = null

    private val component = ComponentName(app, NoteListener::class.java)
    val isAllowed get() = app.getSystemService(android.app.NotificationManager::class.java).isNotificationListenerAccessGranted(component)
    val settings: Intent get() = Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS)
        .putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME, component.flattenToString())

    /** An app, and whether it has shown notifications since this is on. */
    data class Source(val id: String, val name: String, val seen: Boolean)

    /** All apps that the user can open, and others that have shown something. Takes a moment, because of their names. */
    fun sources(): List<Source> {
        val seen = prefs.all.filterKeys { it.startsWith("name-") }.map { (k, v) -> k.removePrefix("name-") to v as String }.toMap()
        val pm = app.packageManager
        val all = pm.queryIntentActivities(Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER), 0)
            .map { it.activityInfo.applicationInfo }.distinctBy { it.packageName }.filter { it.packageName != app.packageName && it.packageName !in seen }
        return (seen.map { (id, name) -> Source(id, name, true) } + all.map { Source(it.packageName, it.loadLabel(pm).toString(), false) }).sortedBy { it.name.lowercase() }
    }

    /** What applies to apps that the user has not chosen anything for. */
    val othersOn get() = !prefs.getBoolean("others-off", false)
    fun isOn(source: String) = !prefs.getBoolean("off-$source", !othersOn)

    fun allow(source: String, on: Boolean) { prefs.edit().putBoolean("off-$source", !on).apply(); tidy() }
    fun allowOthers(on: Boolean) { prefs.edit().putBoolean("others-off", !on).apply(); tidy() }

    /** Takes away what computers still show of apps that are off now. */
    private fun tidy() { for ((id, s) in sent.toMap()) if (!isOn(s.n.packageName)) gone(id, s) }

    private fun idOf(key: String) = MessageDigest.getInstance("SHA-256").digest(key.toByteArray()).copyOf(8).toHex()

    private fun nameOf(n: StatusBarNotification): String {
        @Suppress("DEPRECATION")
        val info = n.notification.extras.getParcelable("android.appInfo") as? ApplicationInfo
        val name = (info?.loadLabel(app.packageManager)?.toString() ?: "").ifEmpty { n.packageName }
        if (prefs.getString("name-${n.packageName}", null) != name) prefs.edit().putString("name-${n.packageName}", name).apply()
        return name
    }

    fun posted(n: StatusBarNotification, importance: Int, allowedNow: Boolean) {
        val to = to()
        if (to.isEmpty() || !belongs(n, importance, allowedNow)) return
        val (id, x) = idOf(n.key) to n.notification
        val old = sent[id]
        val name = nameOf(n)
        if (!isOn(n.packageName)) return
        val m = describe(name, x)
        // The user has answered, or there is nothing to read.
        if (m == null) { if (old != null) gone(id, old); return }
        val content = m.toString()
        if (old != null) {
            old.n = n // its buttons can be new
            if (old.content == content) return
            old.content = content
            old.to += to
            if (x.flags and Notification.FLAG_ONLY_ALERT_ONCE != 0) m.put("quiet", true)
        } else {
            sent[id] = Sent(n, content, to.toMutableSet())
            if (sent.size > MAX_SENT) sent.remove(sent.keys.first())
        }
        send(to, id, m.put("kind", "note").put("id", id).put("ts", n.postTime))
    }

    private fun belongs(n: StatusBarNotification, importance: Int, allowedNow: Boolean) = n.packageName != app.packageName &&
        n.notification.let { isNews(it.flags, importance, allowedNow, it.category, it.visibility == Notification.VISIBILITY_SECRET) }

    /** All that this phone shows now, for a computer that was away or has just started. The newest first. */
    fun list(device: String): JSONObject {
        val l = listener ?: return JSONObject()
        val (ranks, r) = l.currentRanking to NotificationListenerService.Ranking()
        val all = JSONArray()
        for (n in l.activeNotifications.orEmpty().sortedByDescending { it.postTime }) {
            if (all.length() == MAX_LISTED) break
            if (!ranks.getRanking(n.key, r) || !belongs(n, r.importance, r.matchesInterruptionFilter()) || !isOn(n.packageName)) continue
            val (id, m) = idOf(n.key) to (describe(nameOf(n), n.notification) ?: continue)
            val s = sent.getOrPut(id) { Sent(n, m.toString(), mutableSetOf()) }
            s.n = n
            s.to += device
            all.put(m.put("id", id).put("ts", n.postTime))
        }
        return JSONObject().put("notes", all)
    }

    fun removed(key: String) { val id = idOf(key); sent[id]?.let { gone(id, it) } }

    private fun gone(id: String, s: Sent) {
        sent.remove(id)
        send(s.to.toList(), id, JSONObject().put("kind", "note").put("id", id).put("ts", System.currentTimeMillis()).put("gone", true))
    }

    /** A computer gets none any more, so what it still shows has to go. */
    fun stop(device: String) {
        for ((id, s) in sent) if (s.to.remove(device))
            send(listOf(device), "$id-$device", JSONObject().put("kind", "note").put("id", id).put("ts", System.currentTimeMillis()).put("gone", true))
    }

    private fun describe(name: String, x: Notification): JSONObject? {
        val e = x.extras
        fun text(k: String) = e.getCharSequence(k)?.toString()?.trim()?.ifEmpty { null }
        @Suppress("DEPRECATION")
        val said = e.getParcelableArray(Notification.EXTRA_MESSAGES)?.let { Notification.MessagingStyle.Message.getMessagesFromBundleArray(it) }.orEmpty()
        val group = e.getBoolean(Notification.EXTRA_IS_GROUP_CONVERSATION)
        var title = text(Notification.EXTRA_TITLE)
        val body = if (said.isNotEmpty()) {
            if (group) title = text(Notification.EXTRA_CONVERSATION_TITLE) ?: title
            unanswered(said.map { Said(it.senderPerson?.name?.toString(), it.text?.toString() ?: "Attachment") }, group).ifEmpty { return null }
        } else text(Notification.EXTRA_BIG_TEXT) ?: e.getCharSequenceArray(Notification.EXTRA_TEXT_LINES)?.takeLast(5)?.joinToString("\n") ?: text(Notification.EXTRA_TEXT)
        if (title == null && body == null) return null
        val buttons = JSONArray()
        for (a in actions(x)) buttons.put(JSONObject().put("name", a.title.toString()).apply { if (input(a) != null) put("reply", true) })
        return JSONObject().put("app", name).put("title", title.orEmpty()).put("text", body.orEmpty().take(MAX_TEXT)).put("actions", buttons)
    }

    private fun input(a: Notification.Action) = a.remoteInputs?.find { it.allowFreeFormInput }

    /** Those that work from afar. What opens a screen of this phone is of no use on a computer. */
    private fun actions(x: Notification): List<Notification.Action> {
        val all = x.actions.orEmpty().filter { a -> !a.title.isNullOrBlank() && !a.isContextual && a.actionIntent != null && (input(a) != null || !a.actionIntent.isActivity) }
        val reply = all.find { input(it) != null } ?: Notification.WearableExtender(x).actions.find { it.actionIntent != null && !it.title.isNullOrBlank() && input(it) != null }
        return (listOfNotNull(reply) + all.filter { it !== reply && input(it) == null }).take(MAX_ACTIONS)
    }

    /** A computer wants something done with a notification. */
    fun act(req: String, ask: JSONObject): JSONObject = done[req] ?: answer(ask).also {
        done[req] = it
        if (done.size > 200) done.remove(done.keys.first())
    }

    private fun answer(ask: JSONObject): JSONObject {
        fun error(s: String) = JSONObject().put("error", s)
        val id = ask.getString("id")
        val s = sent[id] ?: return if (ask.optString("do") == "dismiss") JSONObject() else error("This notification is no longer on the phone.")
        if (ask.optString("do") == "dismiss") {
            val l = listener ?: return error("Titip may not use the notifications of this phone any more.")
            if (s.n.isClearable) l.cancelNotification(s.n.key)
            return JSONObject()
        }
        val n = ask.optInt("n", -1)
        val a = actions(s.n.notification).getOrNull(n)?.takeIf { !ask.has("name") || ask.isNull("name") || it.title.toString() == ask.getString("name") }
            ?: return error("This notification has changed meanwhile. Nothing was done.")
        if (a.isAuthenticationRequired && app.getSystemService(KeyguardManager::class.java).isDeviceLocked)
            return error("The phone is locked, and wants to be unlocked for this.")
        val (intent, field) = Intent() to input(a)
        if (field != null) {
            val text = ask.optString("text").takeIf { it.isNotBlank() && !ask.isNull("text") } ?: return error("There is no text to send.")
            RemoteInput.addResultsToIntent(a.remoteInputs, intent, Bundle().apply { putCharSequence(field.resultKey, text) })
            RemoteInput.setResultsSource(intent, RemoteInput.SOURCE_FREE_FORM_INPUT)
        }
        return try { a.actionIntent.send(app, 0, intent); JSONObject() }
        catch (e: PendingIntent.CanceledException) { error("The app on the phone does not accept this any more.") }
    }
}
