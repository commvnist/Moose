package io.github.commvnist.moose;

import android.content.Context;
import android.content.pm.PackageInfo;
import androidx.webkit.WebViewCompat;

/** Which version of Android's WebView, that shows the app's pages, the phone has. Asking starts no WebView. */
final class WebViewVersion {
    /** Below this the app was seen not to start. */
    static final int LOWEST = 102;
    /** The lowest one that the app was tried with and works in. */
    static final int TRIED = 113;

    /** The app that brings it, or null where the phone has none, or has it turned off. */
    final String by;
    final int number;

    private WebViewVersion(String by, int number) {
        this.by = by;
        this.number = number;
    }

    static WebViewVersion of(Context context) {
        PackageInfo has = WebViewCompat.getCurrentWebViewPackage(context);
        return has == null ? new WebViewVersion(null, 0) : new WebViewVersion(has.packageName, number(has.versionName));
    }

    /** 124 for "124.0.6367.219". One that can't be read keeps nobody out. */
    static int number(String version) {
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
