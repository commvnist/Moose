package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class WebViewVersionTest {
    @Test
    public void theFirstNumberCounts() {
        assertEquals(58, WebViewVersion.number("com.android.webview", "58.0.3029.125"));
        assertEquals(124, WebViewVersion.number("com.android.webview", "124.0.6367.219"));
        assertEquals(145, WebViewVersion.number("com.android.webview", "145"));
    }

    @Test
    public void whatCantBeReadKeepsNobodyOut() {
        for (String odd : new String[] { null, "", "dev", "x.124" }) assertTrue(WebViewVersion.works(WebViewVersion.number("com.android.webview", odd)));
    }

    @Test
    public void oneWithNumbersOfItsOwnKeepsNobodyOut() {
        assertTrue(WebViewVersion.works(WebViewVersion.number("com.huawei.webview", "14.0.2.306")));
        for (String known : new String[] { "com.google.android.webview", "com.android.chrome", "com.chrome.beta" })
            assertFalse(WebViewVersion.works(WebViewVersion.number(known, "91.0.4472.114")));
    }

    @Test
    public void theOldOnesAreKeptFromACrashOrAnEmptyScreen() {
        for (int old : new int[] { 0, 58, 91, 101, 102 }) assertFalse(WebViewVersion.works(old));
        for (int good : new int[] { WebViewVersion.TRIED, 124, 145 }) assertTrue(WebViewVersion.works(good));
    }
}
