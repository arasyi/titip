package id.titip.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class BatteryTest {
    @Test fun asksSoonerOnlyWhereQuietConnectionsAreLost() {
        val k = KeepAlive()
        k.lost() // for another reason: nothing was asked
        assertEquals(240_000L, k.every)
        repeat(4) { k.ask(); k.lost() }
        assertEquals(60_000L, k.every)
        repeat(19) { k.ask(); k.answered() }
        assertEquals(60_000L, k.every)
        k.ask(); k.answered(); k.answered()
        assertEquals(120_000L, k.every)
        k.ask(); k.reset()
        assertEquals(240_000L, k.every)
        assertFalse(k.asked)
    }

    @Test fun anAddressWithoutAnAnswerHoldsNothingUp() {
        val pool = java.util.concurrent.Executors.newCachedThreadPool()
        fun t(ms: Long, ok: Boolean) = { Thread.sleep(ms); ok }
        for ((tries, want, most) in listOf(
            Triple(listOf(t(10, true), t(2000, false)), 0, 120), // the best one answers
            Triple(listOf(t(2000, false), t(10, true)), 1, 500), // only the other one
            Triple(listOf(t(80, true), t(10, true)), 0, 250), // the better one is a little slower
            Triple(listOf(t(400, false), t(400, false), t(400, false)), null, 800), // at the same time
            Triple(listOf({ throw java.io.IOException() }, t(10, true)), 1, 250),
            Triple(listOf(), null, 50))) {
            val began = System.nanoTime()
            assertEquals(want, best(tries, pool))
            val took = (System.nanoTime() - began) / 1_000_000
            assertTrue("$took ms instead of $most", took < most)
        }
        pool.shutdownNow()
    }

    @Test fun knowsWhichAddressesCanBeNear() {
        assertTrue(inNet("192.168.0.103", "192.168.0.1", 24))
        assertFalse(inNet("192.168.1.103", "192.168.0.1", 24))
        assertTrue(inNet("192.168.1.103", "0.0.0.0", 0))
        assertTrue(inNet("100.96.0.3", "100.64.0.0", 10))
        assertFalse(inNet("100.128.0.3", "100.64.0.0", 10))
        assertTrue(inNet("10.0.0.7", "10.0.0.7", 32))
        assertFalse(inNet("10.0.0.7", "fe80::1", 64))
        assertFalse(inNet("home.example", "0.0.0.0", 0))
    }
}
