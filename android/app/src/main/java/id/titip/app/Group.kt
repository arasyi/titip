package id.titip.app

import org.json.JSONArray
import org.json.JSONObject
import java.net.URI
import java.net.URLDecoder

data class Device(val id: String, val name: String, val pub: ByteArray) {
    fun json(): JSONObject =
        JSONObject().put("id", id).put("name", name).put("pub", pub.toB64Url())

    companion object {
        fun parse(o: JSONObject) =
            Device(o.getString("id"), o.getString("name"), key32(o.getString("pub")))
    }
}

/** This device's keys and the roster of its group. PROTOCOL.md describes both. */
class Group(
    val relay: String,
    val room: String,
    val device: String,
    val token: String,
    val private: ByteArray,
    /** Kept only until the inviting device has sent a roster. */
    var invite: ByteArray?,
    var version: Long,
    /** All members, including this device. */
    var devices: List<Device>,
) {
    val me get() = devices.first { it.id == device }
    val peers get() = devices.filter { it.id != device }

    fun json(): String = JSONObject()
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
        fun parseDevices(a: JSONArray) = List(a.length()) { Device.parse(a.getJSONObject(it)) }

        fun parse(s: String): Group {
            val o = JSONObject(s)
            return Group(o.getString("relay"), o.getString("room"), o.getString("device"),
                o.getString("token"), key32(o.getString("private")),
                if (o.has("invite")) key32(o.getString("invite")) else null,
                o.getLong("version"), parseDevices(o.getJSONArray("devices")))
        }

        /** Throws IllegalArgumentException if the text is not a valid pairing code. */
        fun fromPairing(text: String, name: String): Group {
            val uri = URI.create(text.trim())
            require(uri.scheme == "titip") { "Not a Titip pairing code" }
            val q = uri.rawQuery.orEmpty().split("&").associate {
                it.substringBefore("=") to URLDecoder.decode(it.substringAfter("=", ""), "UTF-8")
            }
            fun get(k: String) = requireNotNull(q[k]?.ifEmpty { null }) { "The pairing code has no $k" }
            val relay = get("relay").trimEnd('/')
            require(relay.startsWith("https://")) { "The relay must use https" }
            val (private, public) = Crypto.newKeyPair()
            val id = randomBytes(8).toHex()
            return Group(relay, get("room"), id, randomBytes(32).toHex(), private,
                key32(get("invite")), 0,
                listOf(Device(id, name, public),
                    Device(get("device"), "Inviting device", key32(get("pub")))))
        }
    }
}
