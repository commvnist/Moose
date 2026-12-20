package io.github.commvnist.comvoip;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.util.List;
import org.junit.Test;

/** The checks that decide which addresses run as the app (desktop/tests/routes.test.js). */
public class RoutesTest {
    private static final String SETUP = "https://localhost/?servers=https%3A%2F%2Fchat.example";
    private static final String HOME = "https://chat.example/";
    private static final List<String> SAVED = List.of("https://chat.example");

    @Test
    public void onlyInviteAndSetupLinksOpenFromTheSetupPage() {
        assertEquals("https://chat.example/invite#AbC", Routes.linkToOpen("  https://chat.example/invite#AbC "));
        assertEquals("https://chat.example/claim#tok", Routes.linkToOpen("https://chat.example/claim#tok"));
        for (String text : new String[] {
            "chat.example", "https://chat.example/", "https://chat.example/invite", "https://chat.example/invite#",
            "http://chat.example/invite#AbC", "https://user:pw@chat.example/invite#AbC", "https://localhost/invite#AbC",
            "javascript:alert(1)//invite#x", "file:///invite#x", "not a url at all",
        }) {
            assertNull(text, Routes.linkToOpen(text));
        }
    }

    @Test
    public void originsAreHttpsServersOtherThanTheSetupPage() {
        assertEquals("https://chat.example", Routes.appOrigin("https://CHAT.example/invite#x"));
        assertEquals("https://chat.example:8443", Routes.appOrigin("https://chat.example:8443/"));
        assertEquals("https://chat.example", Routes.appOrigin("https://chat.example:443/invite#x"));
        assertNull(Routes.appOrigin("http://chat.example/"));
        assertNull(Routes.appOrigin("https://localhost/"));
        assertNull(Routes.appOrigin(null));
    }

    @Test
    public void anAppPageMovesToLinksNotToOtherSites() {
        assertTrue(Routes.mayNavigate(HOME, "https://chat.example/", SAVED));
        assertTrue(Routes.mayNavigate(HOME, "https://home.example/join?server=chat.example#code", SAVED));
        assertTrue(Routes.mayNavigate(HOME, "https://b.example/invite#code", SAVED));
        assertFalse(Routes.mayNavigate(HOME, "https://news.example/", SAVED));
        assertFalse(Routes.mayNavigate(HOME, "https://news.example/article", SAVED));
        assertFalse(Routes.mayNavigate("https://chat.example/v1/x", "https://chat.example/", SAVED));
    }

    @Test
    public void theSetupPageOpensLinksAndSavedServersOnly() {
        assertTrue(Routes.mayNavigate(SETUP, "https://b.example/invite#code", SAVED));
        assertTrue(Routes.mayNavigate(SETUP, "https://chat.example/", SAVED));
        assertFalse(Routes.mayNavigate(SETUP, "https://news.example/", SAVED));
        assertFalse(Routes.mayNavigate(SETUP, "https://chat.example/v1/x", SAVED));
    }

    @Test
    public void aComvoipLinkOpensOnlyTheInviteOrSetupLinkItStandsFor() {
        assertEquals("https://chat.example/invite#AbC", Routes.linkFromAppLink("hemstow://chat.example/invite#AbC"));
        assertEquals("https://chat.example/invite#AbC", Routes.linkFromAppLink("comvoip://chat.example/invite#AbC"));
        assertEquals("https://chat.example:8443/claim#tok", Routes.linkFromAppLink("comvoip://chat.example:8443/claim#tok"));
        for (String text : new String[] {
            "comvoip://chat.example/", "comvoip://chat.example/invite", "comvoip://chat.example/join#code",
            "comvoip://chat.example/invite?x=1#AbC", "comvoip://user:pw@chat.example/invite#AbC",
            "comvoip://evil.example%2fchat.example/invite#AbC", "comvoip:invite#AbC", "comvoip:///invite#AbC",
            "comvoip://localhost/invite#AbC", "https://chat.example/invite#AbC", "", null,
        }) {
            assertNull(text, Routes.linkFromAppLink(text));
        }
    }
}
