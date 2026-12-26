package io.github.commvnist.moose;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class BackStepsTest {
    private final BackSteps steps = new BackSteps();

    @Test
    public void goesBackWithinThePageAlone() {
        assertFalse(steps.can());
        // The setup page, and from there a server's.
        steps.loads();
        steps.shows(0);
        assertFalse(steps.can());
        steps.loads();
        assertFalse("while it loads", steps.can());
        steps.shows(1);
        assertFalse("not to the setup page", steps.can());
        // A channel, and a dialog over it.
        steps.shows(2);
        steps.shows(3);
        assertTrue(steps.can());
        steps.shows(2);
        assertTrue(steps.can());
        steps.shows(1);
        assertFalse(steps.can());
        steps.shows(2);
        assertTrue(steps.can());
    }

    @Test
    public void startsAnewWithAPageLoadedAnew() {
        steps.loads();
        steps.shows(0);
        steps.shows(1);
        steps.shows(2);
        steps.loads();
        steps.shows(2);
        assertFalse(steps.can());
        // The page takes back the entry of a dialog that isn't open any more, and opens another.
        steps.shows(1);
        assertFalse(steps.can());
        steps.shows(2);
        assertTrue(steps.can());
    }
}
