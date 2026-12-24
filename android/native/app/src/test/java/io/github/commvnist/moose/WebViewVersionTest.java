package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class WebViewVersionTest {
    @Test
    public void theFirstNumberCounts() {
        assertEquals(58, WebViewVersion.number("58.0.3029.125"));
        assertEquals(124, WebViewVersion.number("124.0.6367.219"));
        assertEquals(145, WebViewVersion.number("145"));
    }

    @Test
    public void whatCantBeReadKeepsNobodyOut() {
        for (String odd : new String[] { null, "", "dev", "x.124" }) assertTrue(WebViewVersion.works(WebViewVersion.number(odd)));
    }

    @Test
    public void theOldOnesAreKeptFromACrashOrAnEmptyScreen() {
        for (int old : new int[] { 0, 58, 91, 101 }) assertFalse(WebViewVersion.works(old));
        for (int good : new int[] { WebViewVersion.TRIED, 124, 145 }) assertTrue(WebViewVersion.works(good));
    }
}
