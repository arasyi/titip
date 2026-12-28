package id.titip.app

import org.junit.Assert.assertEquals
import org.junit.Test

class TouchpadTest {
    @Test fun changesOfTheFieldBecomeKeys() {
        assertEquals(0 to "l", edits("", "l"))
        assertEquals(0 to "s", edits("l", "ls"))
        assertEquals(1 to "", edits("ls", "l"))
        assertEquals(2 to "he", edits("teh", "the"))
        assertEquals(0 to "", edits("same", "same"))
        assertEquals(1 to "", edits("a👋", "a")) // one key press deletes it
        assertEquals(1 to "👍", edits("👋", "👍")) // they begin with the same half
    }
}
