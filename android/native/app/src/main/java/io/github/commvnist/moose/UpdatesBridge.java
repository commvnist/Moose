package io.github.commvnist.moose;

import android.webkit.JavascriptInterface;

/** The page's button for the app's own window about updates, as `mooseUpdates` (web/src/phoneSettings.tsx). It can open it, and nothing more. */
final class UpdatesBridge {
    private final Runnable open;

    UpdatesBridge(Runnable open) {
        this.open = open;
    }

    @JavascriptInterface
    public void open() {
        open.run();
    }
}
