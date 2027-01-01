package id.titip.app

import org.json.JSONArray
import org.json.JSONObject
import java.net.URI
import java.net.URLDecoder

data class Device(
    val id: String, val name: String, val pub: ByteArray,
    /** It belongs to somebody else, so it gets less by default and cannot change the group. */
    val guest: Boolean = false,
    /**
     * Whether it takes part in the shared clipboard. This is in the roster, so that no other device
     * goes on sharing with it.
     */
    val clip: Boolean = !guest,
    /** Counts the changes of this entry, so that changes made at the same time can be merged. */
    val rev: Long = 0,
) {
    fun json(): JSONObject =
        JSONObject().put("id", id).put("name", name).put("pub", pub.toB64Url())
            .apply { if (guest) put("guest", true); if (clip == guest) put("clip", clip); put("rev", rev) }

    companion object {
        fun parse(o: JSONObject) =
            Device(o.getString("id"), o.getString("name"), key32(o.getString("pub")), o.optBoolean("guest"),
                o.optBoolean("clip", !o.optBoolean("guest")), o.optLong("rev"))
    }
}

/** What this phone does with another device. Every device decides this for itself. */
data class Perm(
    /** The choice was made for a guest. It ends when that changes. */
    val guest: Boolean,
    val clipboard: Boolean = true,
    val files: Boolean = true,
)

/** This device's keys and the roster of its group. PROTOCOL.md describes both. */
class Group(
    /** The address can change while the phone is in the group. */
    @Volatile var relay: String,
    val room: String,
    val device: String,
    val token: String,
    val private: ByteArray,
    /** Kept only until the inviting device has sent a roster. */
    var invite: ByteArray?,
    var version: Long,
    /** All members, including this device. */
    var devices: List<Device>,
    /** Only what differs from the defaults. */
    var perms: Map<String, Perm> = emptyMap(),
    /** Former members, so that merging does not bring them back. */
    var removed: Set<String> = emptySet(),
    /** The roster that the relay has taken from here, or that everybody else already knows. */
    var told: String = "",
    /** Devices whose change the relay has not confirmed yet. */
    var untold: Set<String> = emptySet(),
) {
    val me get() = devices.first { it.id == device }
    val peers get() = devices.filter { it.id != device }

    val isGuest get() = me.guest

    /** Unknown devices get nothing. */
    fun perm(id: String): Perm {
        val d = peers.find { it.id == id } ?: return Perm(true, clipboard = false, files = false)
        val p = choice(d)
        return p.copy(clipboard = p.clipboard && d.clip && me.clip)
    }

    /** What was chosen here, apart from what the whole group knows. */
    private fun choice(d: Device) =
        perms[d.id]?.takeIf { it.guest == d.guest } ?: Perm(d.guest, clipboard = !(d.guest && isGuest))

    fun allowFiles(id: String, on: Boolean) {
        val d = peers.find { it.id == id } ?: return
        perms = perms + (id to choice(d).copy(files = on))
    }

    /** Returns whether the others must be told. A guest only decides for itself. */
    fun shareClipboard(id: String, on: Boolean): Boolean {
        val d = devices.find { it.id == id } ?: return false
        if (isGuest) {
            if (id != device) perms = perms + (id to choice(d).copy(clipboard = on))
            return false
        }
        if (id != device) perms = perms + (id to choice(d).copy(clipboard = true))
        edit(id) { it.copy(clip = on) }
        return true
    }

    /** Changes one entry of the roster. The others must be told. */
    fun edit(id: String, change: (Device) -> Device) {
        devices = devices.map { if (it.id == id) change(it).copy(rev = it.rev + 1) else it }
        version++
        untold = untold + id
    }

    fun remove(id: String) {
        devices = devices.filter { it.id != id }
        removed = removed + id
        version++
        untold = untold + id
    }

    val roster get() = rosterId(devices, removed)

    /** Takes in what another member knows. The order in which rosters arrive makes no difference. */
    fun merge(theirs: List<Device>, gone: Set<String>) {
        removed = removed + (gone - device)
        val known = devices.map { it.id }.toSet()
        devices = (devices.map { mine ->
            val other = theirs.find { it.id == mine.id }
            // The key of a known device never changes.
            if (other != null && order.compare(other, mine) > 0) other.copy(pub = mine.pub) else mine
        } + theirs.filter { it.id !in known }).filter { it.id !in removed }
    }

    fun json(): String = JSONObject()
        .put("removed", JSONArray(removed)).put("told", told).put("untold", JSONArray(untold))
        .put("perms", JSONObject(perms.mapValues { (_, p) ->
            JSONObject().put("guest", p.guest).put("clipboard", p.clipboard).put("files", p.files)
        }))
        .put("relay", relay).put("room", room).put("device", device).put("token", token)
        .put("private", private.toB64Url()).put("invite", invite?.toB64Url())
        .put("version", version).put("devices", devicesJson()).toString()

    fun devicesJson() = JSONArray(devices.map { it.json() })

    fun pairingCode(invite: ByteArray): String {
        fun enc(s: String) = java.net.URLEncoder.encode(s, "UTF-8")
        return "titip://pair?relay=${enc(relay)}&room=$room&device=$device" +
            "&pub=${me.pub.toB64Url()}&invite=${invite.toB64Url()}"
    }

    companion object {
        /** The highest one wins. For the same number of changes, the one that shares less. */
        private val order = compareBy<Device>({ it.rev }, { it.guest }, { !it.clip }, { it.name })

        /** Identifies what a roster says. */
        fun rosterId(devices: List<Device>, removed: Set<String>) =
            (devices.map { "${it.id} ${it.rev} ${it.guest} ${it.clip} ${it.name}" } + removed.map { "$it removed" })
                .sorted().joinToString("\n")

        fun parseDevices(a: JSONArray) = List(a.length()) { Device.parse(a.getJSONObject(it)) }

        fun parse(s: String): Group {
            val o = JSONObject(s)
            return Group(o.getString("relay"), o.getString("room"), o.getString("device"),
                o.getString("token"), key32(o.getString("private")),
                if (o.has("invite")) key32(o.getString("invite")) else null,
                o.getLong("version"), parseDevices(o.getJSONArray("devices")),
                o.optJSONObject("perms")?.let { all ->
                    all.keys().asSequence().associateWith { id ->
                        val p = all.getJSONObject(id)
                        Perm(p.getBoolean("guest"), p.getBoolean("clipboard"), p.getBoolean("files"))
                    }
                }.orEmpty(), strings(o.optJSONArray("removed")), o.optString("told"), strings(o.optJSONArray("untold")))
        }

        /** Throws IllegalArgumentException if it cannot be the address of a relay. */
        fun address(url: String): String {
            val relay = url.trim().trimEnd('/')
            val u = URI.create(relay)
            // The checks use a relay on the computer that the emulator runs on.
            val test = BuildConfig.DEBUG && u.scheme == "http" && u.host == "127.0.0.1"
            require((u.scheme == "https" || test) && !u.host.isNullOrEmpty()) { "The relay must use https" }
            return relay
        }

        /** Says which address a device uses, without the address. */
        fun addressId(relay: String) =
            java.security.MessageDigest.getInstance("SHA-256").digest(relay.toByteArray()).copyOf(4).toHex()

        fun strings(a: JSONArray?) = if (a == null) emptySet() else List(a.length()) { a.getString(it) }.toSet()

        /** Throws IllegalArgumentException if the text is not a valid pairing code. */
        fun fromPairing(text: String, name: String): Group {
            val uri = URI.create(text.trim())
            require(uri.scheme == "titip") { "Not a Titip pairing code" }
            val q = uri.rawQuery.orEmpty().split("&").associate {
                it.substringBefore("=") to URLDecoder.decode(it.substringAfter("=", ""), "UTF-8")
            }
            fun get(k: String) = requireNotNull(q[k]?.ifEmpty { null }) { "The pairing code has no $k" }
            val relay = address(get("relay"))
            val (private, public) = Crypto.newKeyPair()
            val id = randomBytes(8).toHex()
            return Group(relay, get("room"), id, randomBytes(32).toHex(), private,
                key32(get("invite")), 0,
                listOf(Device(id, name, public),
                    Device(get("device"), "Inviting device", key32(get("pub")))))
        }
    }
}
