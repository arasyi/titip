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
