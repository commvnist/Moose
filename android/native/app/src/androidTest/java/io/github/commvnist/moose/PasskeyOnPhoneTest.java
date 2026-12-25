package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

import androidx.test.ext.junit.runners.AndroidJUnit4;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;

/** Whose passkeys a page may ask for; on a phone, as Android's own JSON reads it. */
@RunWith(AndroidJUnit4.class)
public class PasskeyOnPhoneTest {
    private static final String ORIGIN = "https://chat.example";

    private static JSONObject options(String origin, boolean makes, String json) {
        return PasskeyBridge.options(origin, makes, Base64.getEncoder().encodeToString(json.getBytes(StandardCharsets.UTF_8)));
    }

    @Test
    public void onlyThoseOfItsOwnServer() throws Exception {
        String user = "\"user\":{\"id\":\"AA\",\"name\":\"ada\"}";
        assertEquals("chat.example", options(ORIGIN, false, "{\"rpId\":\"chat.example\"}").getString("rpId"));
        assertEquals("ada", options(ORIGIN + ":8443", true, "{\"rp\":{\"id\":\"chat.example\"}," + user + "}").getJSONObject("user").getString("name"));
        for (String id : new String[] { "\"example\"", "\"b.example\"", "\"evil.chat.example\"", "\"CHAT.example\"", "\"chat.example.\"", "\"chat.example \"", "\"\"", "null", "7", "[\"chat.example\"]" }) {
            assertNull(id, options(ORIGIN, false, "{\"rpId\":" + id + "}"));
            assertNull(id, options(ORIGIN, true, "{\"rp\":{\"id\":" + id + "}," + user + "}"));
        }
        // None named, in the place of the other call, and no page of the app's.
        assertNull(options(ORIGIN, false, "{}"));
        assertNull(options(ORIGIN, true, "{\"rpId\":\"chat.example\"," + user + "}"));
        assertNull(options(ORIGIN, false, "{\"rp\":{\"id\":\"chat.example\"}}"));
        assertNull(options(null, false, "{\"rpId\":\"chat.example\"}"));
        assertNull(options("http://chat.example", false, "{\"rpId\":\"chat.example\"}"));
        assertNull(options(ORIGIN, false, "no JSON"));
        // Named twice, what Android is given is what was looked at, or nothing at all.
        JSONObject twice = options(ORIGIN, false, "{\"rpId\":\"b.example\",\"rpId\":\"chat.example\"}");
        if (twice != null) assertEquals("{\"rpId\":\"chat.example\"}", twice.toString());
        assertNull(options(ORIGIN, false, "{\"rpId\":\"chat.example\",\"rpId\":\"b.example\"}"));
    }
}
