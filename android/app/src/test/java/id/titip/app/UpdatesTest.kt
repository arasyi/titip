package id.titip.app

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test
import java.security.KeyPairGenerator
import java.security.Signature
import java.util.Base64

class UpdatesTest {
    @Test fun onlyANewerAndSignedVersionIsTaken() {
        val keys = KeyPairGenerator.getInstance("EC").apply { initialize(256) }.generateKeyPair()
        val public = Base64.getEncoder().encodeToString(keys.public.encoded)
        val data = """{"version":"0.10.0","notes":"n","files":{"android":{"path":"a.apk","size":1,"sha256":"00"}}}"""
        val sig = Signature.getInstance("SHA256withECDSA").run { initSign(keys.private); update(data.toByteArray()); sign() }
        fun text(d: String) = JSONObject().put("data", d).put("sig", Base64.getEncoder().encodeToString(sig)).toString()
        assertEquals("0.10.0", Update.read(text(data), "0.9.1", public)?.version)
        assertNull(Update.read(text(data), "0.10.0", public))
        assertNull(Update.read(text(data), "1.0.0", public))
        assertThrows(Exception::class.java) { Update.read(text(data.replace("a.apk", "b.apk")), "0.9.1", public) }
        assertThrows(Exception::class.java) { Update.read(text(data), "0.9.1") }
    }
}
