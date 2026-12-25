package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import org.junit.Test;

/** Which window an account's page gets, what that loads, and what shows after. */
public class MovesTest {
    private static final String OLD = "https://chat.example/";
    private static final String MOVE = "https://b.example/move";
    private static final String NEW = "https://b.example/";
    private static final String UNTOLD = ", untold https://chat.example";

    private final List<String> did = new ArrayList<>();
    private final Map<Runnable, Long> waiting = new LinkedHashMap<>();
    private long now;

    /** What the phone keeps. */
    private String unclear;
    private String untold;

    private final Moves.Phone phone = new Moves.Phone() {
        @Override
        public void windows(boolean may) {
            did.add(may ? "windows" : "no windows");
        }

        @Override
        public void tell(String what) {
            did.add(what);
        }

        @Override
        public void arrived(String origin) {
            did.add("at " + origin);
        }

        @Override
        public void close() {
            did.add("close");
        }

        @Override
        public void open(String url) {
            did.add("open " + url + (untold == null ? "" : ", untold " + untold));
        }

        @Override
        public void later(Runnable what, long ms) {
            waiting.put(what, now + ms);
        }

        @Override
        public void forget(Runnable what) {
            waiting.remove(what);
        }

        @Override
        public String unclear() {
            return unclear;
        }

        @Override
        public void unclear(String origin) {
            unclear = origin;
        }

        @Override
        public String untold() {
            return untold;
        }

        @Override
        public void untold(String origin) {
            untold = origin;
        }
    };
    private Moves moves = new Moves(phone);

    /** The process ends without a word, and the app starts again. */
    private void killed() {
        waiting.clear();
        did.clear();
        moves = new Moves(phone);
    }

    private void after(long ms) {
        now += ms;
        for (Map.Entry<Runnable, Long> each : new ArrayList<>(waiting.entrySet())) {
            if (each.getValue() > now) continue;
            waiting.remove(each.getKey());
            each.getKey().run();
        }
    }

    /** What was done since this was last asked. */
    private List<String> did() {
        List<String> all = List.copyOf(did);
        did.clear();
        return all;
    }

    private void opened() {
        moves.ask(OLD, MOVE);
        assertTrue(moves.opens(true));
        assertTrue(moves.loads(MOVE));
        did.clear();
    }

    @Test
    public void thePageGetsTheOneWindowItAskedFor() {
        assertFalse(moves.opens(true));
        moves.ask(OLD, MOVE);
        assertEquals(List.of("windows", "ready"), did());
        assertNull(moves.to());
        assertTrue(moves.opens(true));
        assertEquals(List.of("no windows"), did());
        assertEquals("https://b.example", moves.to());
        assertFalse(moves.opens(true));
        // A second one while there is one is refused, and the first stays.
        moves.ask(OLD, "https://c.example/move");
        assertEquals(List.of("refused"), did());
        after(60_000);
        assertEquals(List.of(), did());
        assertEquals("https://b.example", moves.to());
    }

    @Test
    public void noOtherPageGetsOneAndNoneOpensByItself() {
        moves.ask("https://chat.example/invite#x", MOVE);
        moves.ask(OLD, "https://chat.example/move");
        moves.ask(OLD, NEW);
        assertEquals(List.of("refused", "refused", "refused"), did());
        assertFalse(moves.opens(true));
        moves.ask(OLD, MOVE);
        did.clear();
        assertFalse(moves.opens(false));
        assertEquals(List.of("no windows", "close", "ended"), did());
        assertFalse(moves.opens(true));
    }

    @Test
    public void aWindowNotOpenedInTimeOrInTheViewItselfIsNone() {
        moves.ask(OLD, MOVE);
        after(Moves.OPENS_MS);
        assertEquals(List.of("windows", "ready", "no windows", "close", "ended"), did());
        assertFalse(moves.opens(true));
        assertFalse(moves.strays(MOVE));
        moves.ask(OLD, MOVE);
        did.clear();
        assertFalse(moves.strays("https://news.example/"));
        assertTrue(moves.strays(MOVE));
        assertEquals(List.of("no windows", "close", "ended"), did());
    }

    @Test
    public void theWindowLoadsNothingButThePageItWasOpenedFor() {
        assertFalse(moves.loads(MOVE));
        opened();
        for (String other : new String[] { NEW, MOVE + "#x", MOVE + "?x=1", "https://c.example/move", "https://chat.example/move", "about:blank", null }) {
            assertFalse(other, moves.loads(other));
        }
        assertTrue(moves.loads(MOVE));
    }

    @Test
    public void theAppGoesOnAtTheNewHomeOnceTheOldOneIsTold() {
        opened();
        moves.shows(MOVE);
        moves.shows("https://c.example/");
        assertEquals(List.of(), did());
        moves.shows(NEW);
        moves.shows(NEW);
        assertEquals(List.of("at https://b.example"), did());
        assertTrue(moves.arrived());
        assertFalse(moves.loads(MOVE));
        moves.told(true);
        assertEquals(List.of("close", "open " + NEW), did());
        assertNull(moves.to());
        after(60_000);
        // The view's next page is no reason to stop anything.
        moves.stop();
        assertEquals(List.of(), did());
    }

    @Test
    public void theOldHomesPageMayBeDoneFirstOrNever() {
        opened();
        moves.told(true);
        assertEquals(List.of(), did());
        moves.shows(NEW);
        assertEquals(List.of("at https://b.example", "close", "open " + NEW), did());

        opened();
        moves.shows(NEW);
        after(Moves.TELLS_MS - 1);
        assertEquals(List.of("at https://b.example"), did());
        after(1);
        assertEquals(List.of("close", "open " + NEW + UNTOLD), did());
        // What one move heard counts for no other.
        opened();
        moves.shows(NEW);
        assertEquals(List.of("at https://b.example"), did());
    }

    @Test
    public void nothingEndsAnAccountThatIsBeingMade() {
        opened();
        assertTrue(moves.mayStop());
        moves.making();
        assertFalse(moves.mayStop());
        // Not the loss of the page that asked, either; nobody is left to wait for.
        moves.left();
        assertEquals(List.of(), did());
        moves.shows(NEW);
        assertEquals(List.of("at https://b.example", "close", "open " + NEW + UNTOLD), did());

        opened();
        moves.shows(NEW);
        did.clear();
        moves.left();
        assertEquals(List.of(), did());
        after(0);
        assertEquals(List.of("close", "open " + NEW + UNTOLD), did());
        after(60_000);
        assertEquals(List.of(), did());
    }

    @Test
    public void anAccountThatCouldNotBeMadeMayBeTriedAgainOrStopped() {
        opened();
        moves.making();
        moves.failed();
        assertTrue(moves.mayStop());
        assertEquals(List.of(), did());
        moves.left();
        assertEquals(List.of("close", "ended"), did());

        // Without the page that holds the account, there is nothing to try again with.
        opened();
        moves.making();
        moves.left();
        moves.failed();
        assertEquals(List.of("close", "ended"), did());
        moves.making();
        assertTrue(moves.mayStop());
    }

    @Test
    public void anOldHomeThatCouldNotBeToldIsNamed() {
        opened();
        moves.shows(NEW);
        moves.told(false);
        assertEquals(List.of("at https://b.example", "close", "open " + NEW + UNTOLD), did());
        opened();
        moves.shows(NEW);
        moves.told(true);
        assertEquals(List.of("at https://b.example", "close", "open " + NEW), did());
    }

    @Test
    public void aLostAnswerKeepsTheWindowWhileThePageThatAskedIsThere() {
        opened();
        moves.making();
        moves.lost();
        // Tried again and refused: the window's page knows of the first try, and says so.
        moves.making();
        moves.lost();
        assertEquals(List.of(), did());
        assertTrue(moves.mayStop() && moves.unsure());
        // The page that asked locks itself: the keys in the window go too, and the app says what is unclear.
        moves.left();
        assertEquals(List.of("close", "ended"), did());
        assertEquals("https://b.example", moves.owed());

        // Gone while the account was being made, the window ends once that is over, or takes long.
        for (Runnable how : List.<Runnable>of(() -> moves.lost(), () -> after(Moves.MAKES_MS))) {
            opened();
            moves.making();
            moves.left();
            assertEquals(List.of(), did());
            how.run();
            assertEquals(List.of("close", "ended"), did());
            assertEquals("https://b.example", moves.owed());
        }
    }

    @Test
    public void loadedAnewThePageHearsNoAnswerToWhatItAskedFor() {
        opened();
        // As at first.
        moves.reloaded();
        assertFalse(moves.unsure());
        moves.making();
        moves.reloaded();
        assertTrue(moves.mayStop() && moves.unsure());
        after(60_000);
        assertEquals(List.of(), did());

        moves.making();
        after(Moves.MAKES_MS);
        moves.reloaded();
        assertTrue(moves.mayStop() && moves.unsure());
        // It keeps the tries itself, and none is left.
        moves.failed();
        assertFalse(moves.unsure());
    }

    @Test
    public void whatIsUnclearIsToldOfAfterTheWindowIsGoneUntilItWasRead() {
        opened();
        assertNull(moves.owed());
        moves.making();
        // Not while the window is there, whose page says it.
        assertNull(moves.owed());
        moves.lost();
        assertNull(moves.owed());
        moves.stop();
        assertEquals("https://b.example", moves.owed());
        moves.read();
        assertNull(moves.owed());
    }

    @Test
    public void aProcessThatEndedForgetsNothingUnclear() {
        opened();
        killed();
        assertNull(moves.owed());

        opened();
        moves.making();
        killed();
        assertEquals("https://b.example", moves.owed());
        killed();
        assertEquals("https://b.example", moves.owed());
        // Another window there, before its page said a word: nothing is promised.
        opened();
        assertTrue(moves.unsure());
        assertFalse(moves.untouched());
        moves.lost();
        killed();
        assertEquals("https://b.example", moves.owed());
        moves.read();
        killed();
        assertNull(moves.owed());

        // One that got its answer leaves nothing.
        opened();
        moves.making();
        moves.failed();
        killed();
        assertNull(moves.owed());
        opened();
        moves.making();
        moves.shows(NEW);
        killed();
        assertNull(moves.owed());
    }

    @Test
    public void anOldHomeThatMayNotKnowIsNamedAlsoAfterTheProcessEnded() {
        opened();
        moves.shows(NEW);
        // Not while it may still be told.
        assertNull(moves.untold());
        killed();
        assertEquals("https://chat.example", moves.untold());
        killed();
        assertEquals("https://chat.example", moves.untold());
        moves.readUntold();
        killed();
        assertNull(moves.untold());

        // It knows: told before the account's page is here, or after.
        opened();
        moves.told(true);
        moves.shows(NEW);
        killed();
        assertNull(moves.untold());
        opened();
        moves.shows(NEW);
        moves.told(true);
        killed();
        assertNull(moves.untold());
    }

    @Test
    public void whatIsUnclearAtOneServerStaysSoWhateverAnotherSays() {
        opened();
        moves.making();
        moves.lost();
        moves.stop();
        moves.ask(OLD, "https://c.example/move");
        assertTrue(moves.opens(true));
        assertFalse(moves.unsure());
        moves.failed();
        moves.stop();
        assertEquals("https://b.example", moves.owed());
    }

    @Test
    public void nothingIsSaidToBeUntouchedBeforeThePageSaidSo() {
        opened();
        assertFalse(moves.untouched());
        moves.failed();
        assertTrue(moves.untouched());
        moves.making();
        assertFalse(moves.untouched());
        moves.lost();
        assertFalse(moves.untouched());
        moves.stop();
        opened();
        assertFalse(moves.untouched());
    }

    @Test
    public void whileNoAnswerComesThePersonIsNotHeldForLong() {
        opened();
        moves.making();
        after(Moves.MAKES_MS - 1);
        assertFalse(moves.mayStop());
        after(1);
        assertTrue(moves.mayStop() && moves.unsure());
        // It may still come.
        assertEquals(List.of(), did());
        moves.shows(NEW);
        assertEquals(List.of("at https://b.example"), did());
        moves.told(true);
        did.clear();

        // Once the page that asked is gone too, the window ends, and the app says what is unclear.
        opened();
        moves.making();
        after(Moves.MAKES_MS);
        moves.left();
        assertEquals(List.of("close", "ended"), did());
        assertEquals("https://b.example", moves.owed());
    }

    @Test
    public void stoppedNothingOpensAndThePageMayAskAgain() {
        opened();
        moves.stop();
        assertEquals(List.of("close", "ended"), did());
        moves.shows(NEW);
        moves.told(true);
        after(60_000);
        assertEquals(List.of(), did());
        opened();
        assertEquals("https://b.example", moves.to());
    }
}
