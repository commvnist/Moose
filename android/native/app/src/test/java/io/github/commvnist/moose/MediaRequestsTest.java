package io.github.commvnist.moose;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.util.Set;
import org.junit.Test;

/** Which pages get the microphone and camera (desktop/tests/permissions.test.js). */
public class MediaRequestsTest {
    private static final Set<String> APP = Set.of("https://chat.example");
    private static final String PAGE = "https://chat.example/";
    private static final String[] AUDIO = {MediaRequests.AUDIO};
    private static final String[] BOTH = {MediaRequests.AUDIO, MediaRequests.VIDEO};

    @Test
    public void theAppsPagesMayUseTheMicrophoneAndCamera() {
        assertTrue(MediaRequests.mayCapture("https://chat.example/", PAGE, APP, AUDIO));
        assertTrue(MediaRequests.mayCapture("https://chat.example", PAGE, APP, new String[] {MediaRequests.VIDEO}));
        assertTrue(MediaRequests.mayCapture("https://Chat.Example:443/", PAGE, APP, BOTH));
    }

    @Test
    public void noOtherPageMay() {
        for (String origin : new String[] {
            "https://other.example/", "https://chat.example.evil/", "http://chat.example/", "https://chat.example:8443/",
            "https://localhost/", "file:///", "not a url", null,
        }) {
            assertFalse(String.valueOf(origin), MediaRequests.mayCapture(origin, PAGE, APP, AUDIO));
        }
    }

    @Test
    public void onlyWhileThatPageIsInView() {
        for (String page : new String[] {
            "https://other.example/", "https://localhost/", "https://chat.example/v1/file", "http://chat.example/", "about:blank", null,
        }) {
            assertFalse(String.valueOf(page), MediaRequests.mayCapture("https://chat.example/", page, APP, AUDIO));
        }
    }

    @Test
    public void nothingButTheMicrophoneAndCamera() {
        assertFalse(MediaRequests.mayCapture("https://chat.example/", PAGE, APP, new String[] {}));
        assertFalse(MediaRequests.mayCapture("https://chat.example/", PAGE, APP, null));
        assertFalse(MediaRequests.mayCapture("https://chat.example/", PAGE, APP, new String[] {MediaRequests.AUDIO, "android.webkit.resource.PROTECTED_MEDIA_ID"}));
        assertFalse(MediaRequests.mayCapture("https://chat.example/", PAGE, APP, new String[] {"android.webkit.resource.MIDI_SYSEX"}));
    }
}
