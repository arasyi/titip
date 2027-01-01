package id.titip.app

import android.app.Notification
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NotesTest {
    private fun news(flags: Int = 0, importance: Int = 3, now: Boolean = true, category: String? = null, secret: Boolean = false) =
        isNews(flags, importance, now, category, secret)

    @Test fun onlyWhatMakesItselfHeard() {
        assertTrue(news())
        assertTrue(news(Notification.FLAG_AUTO_CANCEL or Notification.FLAG_ONLY_ALERT_ONCE, category = Notification.CATEGORY_MESSAGE))
        assertFalse(news(Notification.FLAG_ONGOING_EVENT))
        assertFalse(news(Notification.FLAG_GROUP_SUMMARY))
        assertFalse(news(Notification.FLAG_LOCAL_ONLY))
        assertFalse(news(importance = 2)) // silent
        assertFalse(news(now = false)) // do not disturb
        assertFalse(news(category = Notification.CATEGORY_TRANSPORT))
        assertFalse(news(secret = true))
    }

    @Test fun aConversationShowsWhatIsNotAnsweredYet() {
        val a = Said("Ana", "Hi"); val b = Said("Budi", "Where?"); val me = Said(null, "Here")
        assertEquals("Hi\nHi", unanswered(listOf(a, me, a, a), false))
        assertEquals("Ana: Hi\nBudi: Where?", unanswered(listOf(me, a, b), true))
        assertEquals("", unanswered(listOf(a, me), false))
        assertEquals(5, unanswered(List(9) { a }, false).lines().size)
    }
}
