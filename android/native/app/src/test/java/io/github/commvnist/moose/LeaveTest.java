package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import org.junit.Test;

/** Leaving a call from its notification, with a page that leaves, one that doesn't, and one that hangs. */
public class LeaveTest {
    private final List<String> did = new ArrayList<>();
    private final Map<Runnable, Long> waiting = new LinkedHashMap<>();
    private long now;
    private Runnable answer;

    private final Leave leave = new Leave(new Leave.Phone() {
        @Override
        public void tell(Runnable answered) {
            did.add("told");
            answer = answered;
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
        public void reload() {
            did.add("loaded anew");
        }

        @Override
        public void end() {
            did.add("ended");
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

    private void did(String... expected) {
        assertEquals(Arrays.asList(expected), did);
    }

    @Test
    public void aPageThatLeavesIsLeftAlone() {
        leave.ask();
        after(2_900);
        answer.run();
        leave.over();
        after(60_000);
        did("told");
    }

    @Test
    public void aPageThatAnswersButStaysIsLoadedAnew() {
        leave.ask();
        after(100);
        answer.run();
        after(2_900);
        did("told", "loaded anew");
        // Its page starts, so the call is over.
        after(4_000);
        leave.over();
        after(60_000);
        did("told", "loaded anew");
    }

    @Test
    public void aPageThatAnswersAndThenHangsIsEnded() {
        leave.ask();
        answer.run();
        after(3_000);
        after(4_900);
        did("told", "loaded anew");
        after(100);
        did("told", "loaded anew", "ended");
    }

    @Test
    public void aPageThatAnswersOnceLoadedAnewAndThenHangsIsEnded() {
        leave.ask();
        after(3_000);
        after(1_900);
        answer.run();
        after(4_900);
        did("told", "loaded anew");
        after(100);
        did("told", "loaded anew", "ended");
    }

    @Test
    public void aSlowPageThatAnswersInTimeIsNotEnded() {
        leave.ask();
        after(4_900);
        answer.run();
        after(1_000);
        leave.over();
        after(60_000);
        did("told", "loaded anew");
    }

    @Test
    public void aPageThatHangsIsEnded() {
        leave.ask();
        after(3_000);
        after(1_900);
        did("told", "loaded anew");
        after(100);
        did("told", "loaded anew", "ended");
    }

    @Test
    public void askedTwiceTheLatestCounts() {
        leave.ask();
        Runnable first = answer;
        after(2_000);
        leave.ask();
        first.run();
        after(3_000);
        after(2_000);
        did("told", "told", "loaded anew", "ended");
    }

    @Test
    public void nobodyAskedNothingEnds() {
        after(60_000);
        did();
    }
}
