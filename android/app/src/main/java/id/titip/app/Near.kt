package id.titip.app

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import okhttp3.Call
import okhttp3.Callback
import okhttp3.OkHttpClient
import okhttp3.Response
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.net.NetworkInterface
import java.net.Proxy
import java.util.concurrent.Executor
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** The connections to computers nearby, over the default network, or over the Wi-Fi if Android prefers another one. */
class Ways(base: OkHttpClient, network: Network?) {
    val files: OkHttpClient = base.newBuilder().proxy(Proxy.NO_PROXY)
        .apply { if (network != null) socketFactory(network.socketFactory) }
        .connectTimeout(800, TimeUnit.MILLISECONDS).readTimeout(6, TimeUnit.SECONDS)
        .writeTimeout(6, TimeUnit.SECONDS).callTimeout(30, TimeUnit.SECONDS).build()
    val ping: OkHttpClient = files.newBuilder().callTimeout(2, TimeUnit.SECONDS).build()
    val ask: OkHttpClient = files.newBuilder().readTimeout(10, TimeUnit.SECONDS).callTimeout(12, TimeUnit.SECONDS).build()
    /** Longer than a computer waits before it answers. */
    val link: OkHttpClient = files.newBuilder().readTimeout(250, TimeUnit.SECONDS).callTimeout(260, TimeUnit.SECONDS).build()
    val linkOffline: OkHttpClient = files.newBuilder().readTimeout(35, TimeUnit.SECONDS).callTimeout(45, TimeUnit.SECONDS).build()
}

/**
 * The first of [tries] that works. They run at the same time, so that one without an answer holds up the others
 * only for a moment: that is how long one that works waits for a better one.
 */
fun best(tries: List<() -> Boolean>, on: Executor, better: Long = 150): Int? {
    val done = LinkedBlockingQueue<Pair<Int, Boolean>>()
    tries.forEachIndexed { i, t -> on.execute { done.put(i to (try { t() } catch (e: Exception) { false })) } }
    val waiting = tries.indices.toMutableSet()
    var found: Int? = null
    var until = 0L
    while (waiting.any { it < (found ?: Int.MAX_VALUE) }) {
        val (i, ok) = (if (found == null) done.take()
            else done.poll(until - System.nanoTime(), TimeUnit.NANOSECONDS)) ?: break
        waiting -= i
        if (!ok) continue
        if (found == null) until = System.nanoTime() + better * 1_000_000
        found = minOf(found ?: i, i)
    }
    return found
}

private fun ipv4(s: String): Int? {
    val p = s.split('.').map { it.toIntOrNull()?.takeIf { n -> n in 0..255 } ?: return null }
    return if (p.size == 4) p.fold(0) { a, n -> (a shl 8) or n } else null
}

/** Whether an IPv4 address belongs to the network with this address and prefix length. */
fun inNet(ip: String, net: String, prefix: Int): Boolean {
    val a = ipv4(ip) ?: return false
    val b = ipv4(net) ?: return false
    return prefix == 0 || (a xor b) ushr (32 - prefix) == 0
}

/** Knows the Wi-Fi. Without internet there, Android uses mobile data for everything that does not ask for the Wi-Fi. */
class Wifi(context: Context, private val changed: () -> Unit) : ConnectivityManager.NetworkCallback() {
    private val manager = context.getSystemService(ConnectivityManager::class.java)
    @Volatile private var network: Network? = null

    /** The Wi-Fi, if it has to be asked for. */
    val beside get() = network?.takeIf { it != manager.activeNetwork }

    /**
     * Whether a computer with this address can be near now. With mobile data alone it cannot, and looking
     * for it would only keep the radio on. It can be in the hotspot of this phone, or behind a VPN.
     */
    fun canBeNear(ip: String): Boolean {
        val mobile = mutableSetOf<String?>()
        @Suppress("DEPRECATION") // there is no other way to ask for all of them at once
        for (n in manager.allNetworks) {
            val has = manager.getNetworkCapabilities(n) ?: continue
            val link = manager.getLinkProperties(n) ?: continue
            val vpn = has.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
            if (!vpn && has.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) { mobile += link.interfaceName; continue }
            for (r in link.routes) {
                val to = r.destination
                // A VPN for everything says nothing about home networks, but it may have addresses of its own.
                if (vpn && to.prefixLength == 0 && !inNet(ip, "100.64.0.0", 10)) continue
                if (inNet(ip, to.address.hostAddress.orEmpty(), to.prefixLength)) return true
            }
            if (vpn) mobile += link.interfaceName
        }
        return try {
            NetworkInterface.getNetworkInterfaces()?.asSequence().orEmpty().filter { it.isUp && !it.isLoopback && it.name !in mobile }
                .any { i -> i.interfaceAddresses.any { inNet(ip, it.address?.hostAddress.orEmpty(), it.networkPrefixLength.toInt()) } }
        } catch (e: IOException) { false }
    }

    init {
        manager.registerNetworkCallback(NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_WIFI).build(),
            this, Handler(Looper.getMainLooper()))
    }

    fun stop() = manager.unregisterNetworkCallback(this)
    override fun onAvailable(n: Network) { network = n; changed() }
    override fun onLost(n: Network) { if (network == n) { network = null; changed() } }
}

typealias Open = (text: String) -> Call

/**
 * Keeps a request open at a computer nearby, which answers it when it has something for this phone:
 * phones do not accept connections. This is how messages arrive without internet. On the main thread.
 */
class Link(
    private val main: Handler,
    /** Looks for the computer, and gives a way to open a request with this text there, or null. */
    private val find: (found: (Open?) -> Unit) -> Unit,
    private val isOnline: () -> Boolean,
    private val onMessage: (JSONObject) -> Unit,
    private val onChange: () -> Unit,
) {
    private var call: Call? = null
    private var looking = false
    private var stopped = false
    private var failures = 0
    private var looked = 0L
    private val got = LinkedHashSet<String>() // not confirmed yet
    private val known = ArrayDeque<String>()
    private val again = Runnable { start() }

    var isOpen = false
        private set
    /** Whether the computer reaches the relay, as far as it has said so. */
    var computerOnline: Boolean? = null
        private set

    private fun set(open: Boolean, online: Boolean?) {
        val before = isOpen to computerOnline
        isOpen = open
        computerOnline = online
        if (before != open to online) onChange()
    }

    private fun start() {
        main.removeCallbacks(again)
        if (looking || stopped || call != null) return
        looking = true
        looked = SystemClock.elapsedRealtime()
        find { open ->
            looking = false
            if (stopped) return@find
            if (open == null) failed() else ask(open)
        }
    }

    private fun ask(open: Open) {
        val confirmed = got.toList()
        val mine = open(JSONObject().put("online", isOnline()).put("told", computerOnline)
            .put("got", JSONArray(confirmed)).toString())
        call = mine
        fun ifCurrent(f: () -> Unit) = main.post { if (call === mine && !stopped) f() }
        mine.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) { ifCurrent(::failed) }
            override fun onResponse(call: Call, response: Response) {
                val m = try {
                    response.use { if (it.isSuccessful) JSONObject(it.body.string()) else null }
                } catch (e: Exception) { null }
                ifCurrent {
                    if (m == null) return@ifCurrent failed()
                    failures = 0
                    got -= confirmed.toSet()
                    set(true, m.optBoolean("online"))
                    val news = m.optJSONArray("messages") ?: JSONArray()
                    for (i in 0 until news.length()) {
                        val x = news.getJSONObject(i)
                        val id = x.optString("id")
                        got += id
                        if (id in known) continue // the confirmation was lost
                        known.addLast(id)
                        if (known.size > 200) known.removeFirst()
                        onMessage(x)
                    }
                    if (this@Link.call === mine) ask(open)
                }
            }
        })
    }

    private fun failed() {
        call = null
        set(false, null)
        main.removeCallbacks(again)
        // Hardly any work while the computer is away: a change of the network ends the wait.
        main.postDelayed(again, minOf(3000L shl minOf(failures, 7), if (isOnline()) 300_000L else 15_000L))
        failures++
    }

    /** Begins anew: something about the network has changed. */
    fun renew() {
        call?.let { call = null; it.cancel() }
        failures = 0
        start()
    }

    /** Looks for the computer once, if there is no connection. The phone wakes up often, so it does not begin anew. */
    fun wake() { if (call == null && SystemClock.elapsedRealtime() - looked > 10_000) start() }

    fun stop() {
        stopped = true
        main.removeCallbacks(again)
        call?.cancel()
    }
}
