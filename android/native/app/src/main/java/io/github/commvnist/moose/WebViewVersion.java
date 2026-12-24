package io.github.commvnist.moose;

import android.content.Context;
import android.content.pm.PackageInfo;
import androidx.webkit.WebViewCompat;
import java.util.Set;

/** Which version of Android's WebView, that shows the app's pages, the phone has. Asking starts no WebView. */
final class WebViewVersion {
    /** Below 102 the app was seen not to start; 103 is the first with AbortSignal.timeout, which it needs. */
    static final int LOWEST = 103;
    /** The lowest one that the app was tried with and works in. */
    static final int TRIED = 113;

    /** Those that go by Chromium's numbers. Others, such as com.huawei.webview, count in their own, which say nothing here. */
    private static final Set<String> CHROMIUM = Set.of("com.google.android.webview", "com.google.android.webview.beta", "com.google.android.webview.dev",
            "com.google.android.webview.canary", "com.android.webview", "com.android.chrome", "com.chrome.beta", "com.chrome.dev", "com.chrome.canary");

    /** The app that brings it, or null where the phone has none, or has it turned off. */
    final String by;
    final int number;

    private WebViewVersion(String by, int number) {
        this.by = by;
        this.number = number;
    }

    static WebViewVersion of(Context context) {
        PackageInfo has = WebViewCompat.getCurrentWebViewPackage(context);
        return has == null ? new WebViewVersion(null, 0) : new WebViewVersion(has.packageName, number(has.packageName, has.versionName));
    }

    /** 124 for "124.0.6367.219". One that can't be read, or isn't Chromium's, keeps nobody out. */
    static int number(String by, String version) {
        if (!CHROMIUM.contains(by)) return Integer.MAX_VALUE;
        try {
            return Integer.parseInt(version.split("\\.", 2)[0].trim());
        } catch (NumberFormatException | NullPointerException e) {
            return Integer.MAX_VALUE;
        }
    }

    static boolean works(int number) {
        return number >= LOWEST;
    }

    boolean works() {
        return works(number);
    }
}
