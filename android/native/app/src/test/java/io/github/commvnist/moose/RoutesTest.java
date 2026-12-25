package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

/** The checks that decide which addresses run as the app (desktop/tests/routes.test.js). */
public class RoutesTest {
    private static final String SETUP = "https://localhost/?servers=https%3A%2F%2Fchat.example";
    private static final String HOME = "https://chat.example/";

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
        assertTrue(Routes.mayNavigate(HOME, "https://chat.example/"));
        assertTrue(Routes.mayNavigate(HOME, "https://home.example/friend#ada.key"));
        assertTrue(Routes.mayNavigate(HOME, "https://home.example/join?server=chat.example#code"));
        assertTrue(Routes.mayNavigate(HOME, "https://b.example/invite#code"));
        assertFalse(Routes.mayNavigate(HOME, "https://news.example/"));
        assertFalse(Routes.mayNavigate(HOME, "https://news.example/article"));
        assertFalse(Routes.mayNavigate("https://chat.example/v1/x", "https://chat.example/"));
    }

    /** Going there ends a call, so a link in a message must not do it by itself. */
    @Test
    public void aLinkInTheOpenAppAsksFirstAndTheAppsOwnWayToAServerDoesNot() {
        assertTrue(Routes.asksFirst(HOME, "https://b.example/invite#code"));
        assertTrue(Routes.asksFirst(HOME, "https://chat.example/invite#code"));
        assertTrue(Routes.asksFirst(HOME, "https://b.example/join?server=chat.example#code"));
        assertFalse(Routes.asksFirst(HOME, HOME));
        assertFalse(Routes.asksFirst("https://b.example/invite#code", "https://chat.example/join?server=b.example#code"));
        assertFalse(Routes.asksFirst("https://b.example/invite#code", "https://c.example/invite#code"));
        assertFalse(Routes.asksFirst(SETUP, "https://b.example/invite#code"));
    }

    @Test
    public void theSetupPageOpensLinksAndServersFrontPages() {
        assertTrue(Routes.mayNavigate(SETUP, "https://b.example/invite#code"));
        assertTrue(Routes.mayNavigate(SETUP, "https://chat.example/"));
        assertTrue(Routes.mayNavigate(SETUP, "https://b.example/"));
        assertFalse(Routes.mayNavigate(SETUP, "http://b.example/"));
        assertFalse(Routes.mayNavigate(SETUP, "https://chat.example/v1/x"));
    }

    @Test
    public void aMooseLinkOpensOnlyTheInviteOrSetupLinkItStandsFor() {
        assertEquals("https://chat.example/invite#AbC", Routes.linkFromAppLink("moose://chat.example/invite#AbC"));
        assertEquals("https://chat.example:8443/claim#tok", Routes.linkFromAppLink("moose://chat.example:8443/claim#tok"));
        for (String text : new String[] {
            "moose://chat.example/", "moose://chat.example/invite", "moose://chat.example/join#code",
            "moose://chat.example/invite?x=1#AbC", "moose://user:pw@chat.example/invite#AbC",
            "moose://evil.example%2fchat.example/invite#AbC", "moose:invite#AbC", "moose:///invite#AbC",
            "moose://localhost/invite#AbC", "https://chat.example/invite#AbC", "", null,
        }) {
            assertNull(text, Routes.linkFromAppLink(text));
        }
    }

    private static final String DOOR = "0123456789abcdef0123456789abcdef";

    private static String behind(String text) {
        return text.replace("{D}", DOOR).replace("{U}", DOOR.toUpperCase(java.util.Locale.ROOT));
    }

    /** The same lists as in routes.test.js. */
    @Test
    public void aLinkWithADoorOpensThePagesOwnAddress() {
        for (String[] row : new String[][] {
            {"https://chat.example/{D}/", "https://chat.example/#!{D}"},
            {"https://chat.example/{D}", "https://chat.example/#!{D}"},
            {"https://chat.example:8443/{D}/invite#AbC.r.7", "https://chat.example:8443/invite#AbC.r.7!{D}"},
            {"https://chat.example/{D}/claim#tok", "https://chat.example/claim#tok!{D}"},
            {"https://chat.example/invite#AbC!{D}", "https://chat.example/invite#AbC!{D}"},
            {"https://chat.example/#!{D}", "https://chat.example/#!{D}"},
        }) {
            assertEquals(row[0], behind(row[1]), Routes.linkToOpen(behind(row[0])));
            assertEquals(row[0], behind(row[1]), Routes.linkFromAppLink(behind(row[0]).replace("https:", "moose:")));
        }
        for (String text : new String[] {
            "https://chat.example/{D}/invite",
            "https://chat.example/{D}/invite#",
            "https://chat.example/{D}/invite#AbC!{D}",
            "https://chat.example/{D}/#x",
            "https://chat.example/{D}/?x=1",
            "https://chat.example/{D}/join?server=b.example#AbC",
            "https://chat.example/{D}/link#x",
            "https://chat.example/{D}/v1/x#y",
            "https://chat.example/{D}//invite#AbC",
            "https://chat.example/{D}/{D}/invite#AbC",
            "https://chat.example/{D}0/invite#AbC",
            "https://chat.example/{U}/invite#AbC",
            "https://chat.example/invite#!{D}",
            "https://chat.example/#x!{D}",
            "http://chat.example/{D}/",
            "https://user:pw@chat.example/{D}/",
        }) {
            assertNull(text, Routes.linkToOpen(behind(text)));
        }
    }

    @Test
    public void thePageOfAMoveAndANewDevicesLinkOpenNowhere() {
        for (String page : new String[] { "https://b.example/move", behind("https://b.example/move#!{D}"), "https://b.example/link#id.key" }) {
            assertFalse(page, Routes.isAppPage(page));
            assertFalse(page, Routes.mayNavigate(HOME, page));
            assertFalse(page, Routes.mayNavigate(SETUP, page));
        }
    }

    /** The same lists as in routes.test.js. */
    @Test
    public void onlyAnAppsFrontPageOpensTheWindowAnAccountMovesIn() {
        assertTrue(Routes.mayMove(HOME, "https://b.example/move"));
        assertTrue(Routes.mayMove(HOME, behind("https://b.example/move#!{D}")));
        for (String to : new String[] {
            "https://chat.example/move",
            "https://b.example/",
            "https://b.example/move/x",
            "https://b.example/move?x=1",
            "https://b.example/move#x",
            "https://b.example/{D}/move",
            "http://b.example/move",
            "https://user:pw@b.example/move",
            "https://localhost/move",
            "javascript:alert(1)//move",
            "",
            null,
        }) {
            assertFalse(to, Routes.mayMove(HOME, to == null ? null : behind(to)));
        }
        String move = "https://b.example/move";
        for (String from : new String[] { SETUP, "https://chat.example/invite#x", "https://chat.example/v1/x", "https://c.example/move", null }) {
            assertFalse(from, Routes.mayMove(from, move));
        }
        assertFalse(Routes.mayNavigate(move, "https://c.example/invite#x"));
        assertFalse(Routes.mayNavigate(move, "https://b.example/"));
    }

    @Test
    public void onlyTheAppsOwnFirstPageIsTheSetupPage() {
        assertTrue(Routes.isSetup("https://localhost/?servers=x"));
        assertTrue(Routes.isSetup("https://localhost"));
        for (String page : new String[] { null, HOME, "https://localhost.example/", "https://localhost:8443/", "http://localhost/" }) {
            assertFalse(page, Routes.isSetup(page));
        }
    }

    /** From a private server's invite to the person's own server: the door at the link's end is the other server's. */
    @Test
    public void theWayFromAPrivateInviteHomeKeepsItsDoor() {
        String invite = behind("https://b.example/invite#code!{D}");
        String home = behind("https://chat.example/join?server=b.example#code!{D}");
        assertEquals(home, Routes.pageOf(home));
        assertTrue(Routes.isAppPage(home));
        assertTrue(Routes.mayNavigate(invite, home));
        assertFalse(Routes.asksFirst(invite, home));
        assertTrue(Routes.asksFirst(HOME, home));
    }

    @Test
    public void anotherServersRootOpensOnlyWithItsDoor() {
        String root = behind("https://b.example/#!{D}");
        assertTrue(Routes.mayNavigate(HOME, root));
        assertTrue(Routes.mayNavigate(SETUP, root));
        assertTrue(Routes.asksFirst(HOME, root));
        assertFalse(Routes.mayNavigate(HOME, behind("https://b.example/#x!{D}")));
        assertFalse(Routes.mayNavigate(HOME, behind("https://chat.example/{D}/")));
        assertFalse(Routes.isAppPage(behind("https://chat.example/{D}/")));
        assertTrue(Routes.isAppRoot(HOME));
        assertFalse(Routes.isAppRoot(root));
        assertEquals("https://chat.example/v1/x", Routes.pageOf("https://chat.example/v1/x"));
    }
}
