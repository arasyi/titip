package id.titip.app

/**
 * When to check a quiet connection. Each check keeps the mobile radio on for several seconds, so they are rare,
 * unless the network turns out to forget quiet connections sooner. Times are in milliseconds.
 */
class KeepAlive {
    var every = LONGEST
        private set
    /** Whether an answer is awaited. */
    var asked = false
        private set
    private var good = 0

    fun ask() { asked = true }

    fun answered() {
        if (!asked) return
        asked = false
        if (++good >= 20 && every < LONGEST) { every = minOf(every * 2, LONGEST); good = 0 }
    }

    /** The connection is gone. If that was found out by asking, ask sooner from now on. */
    fun lost() {
        if (asked) every = maxOf(every / 2, SHORTEST)
        asked = false
        good = 0
    }

    /** Another network has other habits. */
    fun reset() { every = LONGEST; asked = false; good = 0 }

    companion object {
        const val LONGEST = 240_000L
        const val SHORTEST = 60_000L
    }
}
