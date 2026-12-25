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

    private final Moves moves = new Moves(new Moves.Phone() {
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
        public void open(String url, String untold) {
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
    });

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
        moves.making(true);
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
        moves.making(true);
        moves.making(false);
        assertTrue(moves.mayStop());
        assertEquals(List.of(), did());
        moves.left();
        assertEquals(List.of("close", "ended"), did());

        // Without the page that holds the account, there is nothing to try again with.
        opened();
        moves.making(true);
        moves.left();
        moves.making(false);
        assertEquals(List.of("close", "ended"), did());
        moves.making(true);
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
    public void aRefusalAfterALostAnswerEndsNothingThoughThePageThatAskedIsGone() {
        opened();
        moves.making(true);
        moves.lost();
        moves.left();
        moves.making(true);
        moves.making(false);
        assertEquals(List.of(), did());
        assertTrue(moves.mayStop() && moves.unsure());
        moves.stop();
        assertEquals(List.of("close", "ended"), did());
    }

    @Test
    public void saidAgainTheMinuteGoesOn() {
        opened();
        moves.making(true);
        after(Moves.MAKES_MS / 2);
        moves.making(true);
        after(Moves.MAKES_MS / 2);
        assertTrue(moves.mayStop() && moves.unsure());
    }

    @Test
    public void loadedAnewThePageHearsNoAnswerToWhatItAskedFor() {
        opened();
        // As at first.
        moves.reloaded();
        assertFalse(moves.unsure());
        moves.making(true);
        moves.reloaded();
        assertTrue(moves.mayStop() && moves.unsure());
        after(60_000);
        assertEquals(List.of(), did());
        moves.stop();
        did.clear();

        opened();
        moves.making(true);
        after(Moves.MAKES_MS);
        moves.reloaded();
        assertTrue(moves.unsure());
        moves.reloaded();
        moves.making(true);
        moves.making(false);
        assertTrue(moves.unsure());
    }

    @Test
    public void whileNoAnswerComesThePersonIsNotHeldForLong() {
        opened();
        moves.making(true);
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

        // Nor does the loss of the page that asked end the window then.
        opened();
        moves.making(true);
        moves.left();
        after(Moves.MAKES_MS);
        assertEquals(List.of(), did());
        assertTrue(moves.mayStop());
        moves.stop();
        assertEquals(List.of("close", "ended"), did());

        // Also where it goes only after that.
        opened();
        moves.making(true);
        after(Moves.MAKES_MS);
        moves.left();
        assertEquals(List.of(), did());
        moves.lost();
        assertEquals(List.of(), did());
        moves.stop();
        did.clear();

        // A refusal that comes late is an answer.
        opened();
        moves.making(true);
        after(Moves.MAKES_MS);
        moves.making(false);
        assertFalse(moves.unsure());
        moves.stop();
        did.clear();

        // An answer in time leaves nothing of it.
        opened();
        moves.making(true);
        moves.making(false);
        after(Moves.MAKES_MS);
        assertFalse(moves.unsure());
    }

    @Test
    public void anAnswerThatNeverCameIsRememberedUntilTheWindowEnds() {
        opened();
        moves.making(true);
        assertFalse(moves.unsure());
        moves.lost();
        assertTrue(moves.mayStop() && moves.unsure());
        // Tried again, the server may refuse, as it has the account.
        moves.making(true);
        moves.making(false);
        assertTrue(moves.unsure());
        moves.stop();
        assertFalse(moves.unsure());
        opened();
        assertFalse(moves.unsure());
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
