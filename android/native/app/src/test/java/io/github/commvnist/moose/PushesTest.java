package io.github.commvnist.moose;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertThrows;
import static org.junit.Assert.assertTrue;

import java.io.File;
import java.io.IOException;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

/** What the app heeds of what is sent to it as a push, and what it shows. */
public class PushesTest {
    private static final String TOKEN = "ab".repeat(32);
    private static final String ORIGIN = "https://chat.example";
    private static final String AT = "https://push.example/up1?up=1";
    private static final long NOW = 1_000_000;

    @Rule
    public final TemporaryFolder folder = new TemporaryFolder();
    private PushBook book;
    private WebPush keys;

    @Before
    public void registered() throws Exception {
        book = new PushBook(new File(folder.getRoot(), "push"));
        keys = WebPush.make();
        keep(Map.of("AAAAAAAAAAA", new PushBook.Place("Café 🫎 = club\n", "club.example", false, null)));
    }

    private void keep(Map<String, PushBook.Place> places) throws Exception {
        book.keep(new PushBook.Entry(TOKEN, ORIGIN, "io.heckel.ntfy", "key", keys, null, places, null));
    }

    private Pushes.Outcome sent(String action, String token, String sender, String endpoint, byte[] body, String reason) throws Exception {
        return Pushes.received(book, new Pushes.Sent(action, token, sender, endpoint, body, reason), NOW);
    }

    private Pushes.Notice push(String text) throws Exception {
        return sent(Pushes.MESSAGE, TOKEN, null, null, WebPushTest.seal(keys, text), null).notice();
    }

    private static String payload(String place, String kind) {
        return String.format("%-64s", "{\"t\":\"" + place + "\",\"k\":\"" + kind + "\"}");
    }

    @Test
    public void namesThePlaceAPushIsFor() throws Exception {
        PushBook.Place club = new PushBook.Place("Café 🫎 = club\n", "club.example", false, null);
        assertEquals(new Pushes.Notice(Pushes.What.MESSAGE, ORIGIN, club), push(payload("AAAAAAAAAAA", "message")));
        assertEquals(new Pushes.Notice(Pushes.What.MESSAGE, ORIGIN, club), push(payload("AAAAAAAAAAA", "all")));
        assertEquals(new Pushes.Notice(Pushes.What.MENTION, ORIGIN, club), push(payload("AAAAAAAAAAA", "mention")));
        assertEquals(new Pushes.Notice(Pushes.What.MESSAGE, ORIGIN, null), push(payload("", "message")));
        assertEquals(new Pushes.Notice(Pushes.What.MESSAGE, ORIGIN, null), push(payload("BBBBBBBBBBB", "message")));
        assertEquals(new Pushes.Notice(Pushes.What.MESSAGE, ORIGIN, null), push("what a later server sends"));
    }

    /** A tag the phone was given no name for still says that something came, and one that soon ends is no news. */
    @Test
    public void unknownTagShowsPlainWords() throws Exception {
        keep(Map.of("q83vEjRWeJCrze8SNFZ4kA", new PushBook.Place("Club", "club.example", false, null)));
        assertEquals("Club", push(payload("q83vEjRWeJCrze8SNFZ4kA", "message")).place().name());
        assertEquals(new Pushes.Notice(Pushes.What.MESSAGE, ORIGIN, null), push(payload("AAAAAAAAAAAAAAAAAAAAAA", "all")));
        Pushes.Notice ending = push(payload("", "ending"));
        assertEquals(new Pushes.Notice(Pushes.What.ENDING, ORIGIN, null), ending);
        assertFalse(ending.isNews());
    }

    @Test
    public void aDamagedFileEndsNothing() throws Exception {
        PushBook.Place club = new PushBook.Place("Club", "club.example", false, 5L);
        keep(Map.of("AAAAAAAAAAA", club));
        sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT, null, null);
        for (String[] each : new String[][] { { TOKEN, "until.0=5", "until.0=5\0\0" }, { TOKEN + ".heard", "answers=1", "answers=" } }) {
            File file = new File(folder.getRoot(), "push/" + each[0]);
            String kept = Files.readString(file.toPath());
            assertTrue(kept, kept.contains(each[1]));
            Files.writeString(file.toPath(), kept.replace(each[1], each[2]));
        }
        assertEquals(Map.of("AAAAAAAAAAA", new PushBook.Place("Club", "club.example", false, null)), book.find(TOKEN).places());
        assertEquals(new PushBook.Heard(AT, null, 0), book.heard(TOKEN));
        sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT, null, null);
        assertEquals(1, book.heard(TOKEN).answers());
    }

    @Test
    public void aWrongTokenChangesNothing() throws Exception {
        byte[] body = WebPushTest.seal(keys, payload("AAAAAAAAAAA", "message"));
        for (String token : new String[] { null, "", "cd".repeat(32), "../push/" + TOKEN, TOKEN.toUpperCase(), TOKEN + ".heard" }) {
            for (String action : new String[] { Pushes.NEW_ENDPOINT, Pushes.MESSAGE, Pushes.UNREGISTERED, Pushes.REGISTRATION_FAILED }) {
                Pushes.Outcome outcome = sent(action, token, null, AT, body, "NETWORK");
                assertNull(outcome.entry());
                assertNull(outcome.notice());
            }
        }
        assertEquals(new PushBook.Heard(null, null, 0), book.heard(TOKEN));
        assertEquals(1, new File(folder.getRoot(), "push").list().length);
    }

    @Test
    public void anotherAppThanTheChosenOneIsNotHeard() throws Exception {
        byte[] body = WebPushTest.seal(keys, payload("AAAAAAAAAAA", "message"));
        assertNull(sent(Pushes.MESSAGE, TOKEN, "com.example.other", null, body, null).entry());
        assertNull(sent(Pushes.NEW_ENDPOINT, TOKEN, "com.example.other", AT, null, null).entry());
        assertNull(book.heard(TOKEN).endpoint());
        assertNotNull(sent(Pushes.MESSAGE, TOKEN, "io.heckel.ntfy", null, body, null).notice());
        assertNull(sent("org.unifiedpush.android.connector.OTHER", TOKEN, null, AT, body, null).entry());
        assertNull(sent(null, TOKEN, null, AT, body, null).entry());
    }

    @Test
    public void aPushTheHomeDidNotSealShowsNothing() throws Exception {
        assertNull(sent(Pushes.MESSAGE, TOKEN, null, null, payload("AAAAAAAAAAA", "message").getBytes(), null).notice());
        assertNull(sent(Pushes.MESSAGE, TOKEN, null, null, null, null).notice());
        assertNull(sent(Pushes.MESSAGE, TOKEN, null, null, WebPushTest.seal(WebPush.make(), payload("AAAAAAAAAAA", "account")), null).notice());
    }

    @Test
    public void whatArrivedIsNewsUntilItsPageIsSeen() throws Exception {
        assertFalse(book.news(ORIGIN));
        book.arrived(TOKEN);
        assertTrue(book.news(ORIGIN));
        assertFalse(book.news("https://other.example"));
        book.seen("https://other.example");
        assertTrue(book.news(ORIGIN));
        book.seen(ORIGIN);
        assertFalse(book.news(ORIGIN));
        // Nothing of it stays once the pushes end, whichever comes first.
        book.arrived(TOKEN);
        book.forget(TOKEN);
        book.arrived(TOKEN);
        assertEquals(0, new File(folder.getRoot(), "push").list().length);
        assertTrue(new Pushes.Notice(Pushes.What.MENTION, ORIGIN, null).isNews());
        assertFalse(new Pushes.Notice(Pushes.What.STOPPED, ORIGIN, null).isNews());
    }

    @Test
    public void mutesAndDoNotDisturbHoldButNotForTheAccount() throws Exception {
        for (Long until : new Long[] { 0L, NOW + 1 }) {
            Map<String, PushBook.Place> places = new LinkedHashMap<>();
            places.put("AAAAAAAAAAA", new PushBook.Place("Club", "club.example", false, until));
            places.put("BBBBBBBBBBB", new PushBook.Place("Ada", "k", true, null));
            keep(places);
            assertNull(push(payload("AAAAAAAAAAA", "mention")));
            assertNotNull(push(payload("BBBBBBBBBBB", "message")));
            places.put("quiet", new PushBook.Place(null, "", false, until));
            keep(places);
            for (String kind : new String[] { "message", "mention", "all" }) {
                assertNull(push(payload("BBBBBBBBBBB", kind)));
                assertNull(push(payload("", kind)));
            }
            assertEquals(Pushes.What.ACCOUNT, push(payload("", "account")).what());
            assertEquals(Pushes.What.SIGN_IN, push(payload("", "sign-in")).what());
        }
        keep(Map.of("AAAAAAAAAAA", new PushBook.Place("Club", "club.example", false, NOW), "quiet", new PushBook.Place(null, "", false, NOW)));
        assertNotNull(push(payload("AAAAAAAAAAA", "message")));
    }

    @Test
    public void whereNothingMayBeNamedAMentionLooksLikeAnyMessage() throws Exception {
        keep(Map.of("AAAAAAAAAAA", new PushBook.Place("Club", "club.example", false, null), "plain", new PushBook.Place(null, "", false, null)));
        for (String kind : new String[] { "message", "mention", "all" }) {
            Pushes.Notice notice = push(payload("AAAAAAAAAAA", kind));
            assertEquals(Pushes.What.MESSAGE, notice.what());
            assertEquals(new PushBook.Place(null, "club.example", false, null), notice.place());
        }
        assertEquals(Pushes.What.SIGN_IN, push(payload("", "sign-in")).what());
    }

    @Test
    public void anAddressIsKeptAndOnlyAnotherOneIsSaid() throws Exception {
        assertNull(sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT, null, null).notice());
        assertEquals(AT, book.heard(TOKEN).endpoint());
        book.keep(book.find(TOKEN).gave(AT));
        assertNull(sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT, null, null).notice());
        // A failure after an address doesn't count.
        assertNotNull(sent(Pushes.REGISTRATION_FAILED, TOKEN, null, null, null, "NETWORK").entry());
        // Said again it is an answer all the same.
        assertEquals(new PushBook.Heard(AT, null, 2), book.heard(TOKEN));
        assertEquals(Pushes.What.STOPPED, sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT + "2", null, null).notice().what());
        assertEquals(AT + "2", book.heard(TOKEN).endpoint());
        assertEquals(Pushes.What.STOPPED, sent(Pushes.UNREGISTERED, TOKEN, null, null, null, null).notice().what());
        assertNull(sent(Pushes.UNREGISTERED, TOKEN, null, null, null, null).notice());
        assertEquals(new PushBook.Heard(null, "gone", 5), book.heard(TOKEN));
    }

    @Test
    public void anAddressThatIsNoneIsNotTaken() throws Exception {
        for (String at : new String[] { null, "", "ftp://push.example/a", "https://", "https://a b", "https://a\"b", "https://a\\b", "https://a\nb", "https://" + "a".repeat(1000) }) {
            assertNull(sent(Pushes.NEW_ENDPOINT, TOKEN, null, at, null, null).entry());
        }
        assertNull(book.heard(TOKEN).endpoint());
    }

    @Test
    public void theAppIsToldWhenPushesComeElsewhereOrAgain() throws Exception {
        assertTrue(sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT, null, null).news());
        assertFalse(sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT, null, null).news());
        book.keep(book.find(TOKEN).gave(AT));
        // Its server is down: the address stays, and it says so again later.
        Pushes.Outcome down = sent(Pushes.TEMP_UNAVAILABLE, TOKEN, null, null, null, null);
        assertTrue(down.news());
        assertFalse(sent(Pushes.TEMP_UNAVAILABLE, TOKEN, null, null, null, null).news());
        assertNotNull(down.entry());
        assertNull(down.notice());
        assertEquals(new PushBook.Heard(AT, "wait", 4), book.heard(TOKEN));
        assertTrue(sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT, null, null).news());
        assertEquals(new PushBook.Heard(AT, null, 5), book.heard(TOKEN));
        assertTrue(sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT + "2", null, null).news());
        assertTrue(sent(Pushes.UNREGISTERED, TOKEN, null, null, null, null).news());
    }

    @Test
    public void anAddressWithoutHttpsIsSaidToBeOne() throws Exception {
        Pushes.Outcome first = sent(Pushes.NEW_ENDPOINT, TOKEN, null, "http://192.168.1.2/up", null, null);
        assertNull(first.notice());
        // Said to the page as the answer to its own question, not as news: it would ask again without end.
        assertFalse(first.news());
        assertEquals(new PushBook.Heard(null, "insecure", 1), book.heard(TOKEN));
        book.keep(book.find(TOKEN).gave(AT));
        assertTrue(sent(Pushes.NEW_ENDPOINT, TOKEN, null, "http://192.168.1.2/up", null, null).news());
    }

    @Test
    public void aWriteCutShortLeavesNoKeys() throws Exception {
        File at = new File(folder.getRoot(), "push");
        // Android ended the app in the middle of one.
        for (String each : new String[] { TOKEN, "cd".repeat(32), TOKEN + ".heard" }) Files.write(new File(at, each + ".new").toPath(), new byte[] { 1 });
        book.forget(TOKEN);
        assertArrayEquals(new String[0], at.list());
        // One that no entry is there for goes with the next one that is kept.
        Files.write(new File(at, "cd".repeat(32) + ".new").toPath(), new byte[] { 1 });
        keep(Map.of());
        assertArrayEquals(new String[] { TOKEN }, at.list());
        book.forget(TOKEN);
        // It failed: something else is where the entry goes.
        Files.createDirectories(new File(at, "ef".repeat(32) + "/in").toPath());
        PushBook.Entry entry = new PushBook.Entry("ef".repeat(32), ORIGIN, "io.heckel.ntfy", "key", keys, null, Map.of(), null);
        assertThrows(IOException.class, () -> book.keep(entry));
        assertArrayEquals(new String[] { "ef".repeat(32) }, at.list());
    }

    @Test
    public void whatComesLateLeavesTheAppsOwnWritesAlone() throws Exception {
        File writing = new File(folder.getRoot(), "push/" + "cd".repeat(32) + ".new");
        Files.write(writing.toPath(), new byte[] { 1 });
        book.hear("ef".repeat(32), AT, null);
        assertTrue(writing.exists());
        assertFalse(new File(folder.getRoot(), "push/" + "ef".repeat(32) + ".heard").exists());
    }

    @Test
    public void openedAServerTakesAwayItsOwnNotificationsOnly() {
        String own = Notices.tag(ORIGIN, "k"), other = Notices.tag("https://chat.example.org", "k");
        assertTrue(Notices.shownBy(ORIGIN, own, Notices.MESSAGE_ID));
        assertTrue(Notices.shownBy(ORIGIN, Notices.tag(ORIGIN, null), Notices.STOPPED_ID));
        assertFalse(Notices.shownBy(ORIGIN, own, Notices.ACCOUNT_ID));
        assertFalse(Notices.shownBy(ORIGIN, other, Notices.MESSAGE_ID));
        assertFalse(Notices.shownBy(ORIGIN, null, Notices.MESSAGE_ID));
    }

    @Test
    public void nothingStaysOfWhatIsForgotten() throws Exception {
        sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT, null, null);
        book.forget(TOKEN);
        assertNull(sent(Pushes.NEW_ENDPOINT, TOKEN, null, AT, null, null).entry());
        book.hear(TOKEN, AT, null);
        assertEquals(0, new File(folder.getRoot(), "push").list().length);
        assertNull(book.of(ORIGIN));
    }

    @Test
    public void nothingIsWrittenBeforeNotificationsAreOn() throws Exception {
        PushBook none = new PushBook(new File(folder.getRoot(), "none"));
        none.front(ORIGIN);
        assertNull(none.front());
        assertFalse(new File(folder.getRoot(), "none").exists());
        book.front(ORIGIN);
        assertEquals(ORIGIN, book.front());
        assertTrue(new File(folder.getRoot(), "push/front").exists());
    }

    @Test
    public void theOldestMessageMakesRoomForANewOne() {
        List<Notices.Shown> all = new ArrayList<>();
        all.add(new Notices.Shown(ORIGIN + " ", Notices.ACCOUNT_ID, 1));
        for (int i = 1; i < Notices.MOST; i++) all.add(new Notices.Shown(ORIGIN + " p" + i, Notices.MESSAGE_ID, 1_000 - i));
        assertEquals(List.of(), Notices.tooMany(all.subList(0, Notices.MOST - 1), ORIGIN + " new", Notices.MESSAGE_ID));
        assertEquals(List.of(all.get(Notices.MOST - 1)), Notices.tooMany(all, ORIGIN + " new", Notices.MESSAGE_ID));
        assertEquals(List.of(), Notices.tooMany(all, ORIGIN + " p5", Notices.MESSAGE_ID));
        assertEquals(1, Notices.tooMany(all, ORIGIN + " p5", Notices.ACCOUNT_ID).size());
    }
}
