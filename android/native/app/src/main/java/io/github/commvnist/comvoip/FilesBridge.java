package io.github.commvnist.comvoip;

import android.webkit.JavascriptInterface;
import java.io.IOException;

/**
 * The page's way to save a file, as `comvoipFiles`: the WebView ignores
 * download links. It can only add new files to Downloads, named safely, so
 * it gives a page nothing to read; and the WebView shows only the app's
 * own pages (AppWebViewClient). A failure reaches the page as an exception.
 */
final class FilesBridge {
    private final Saves saves;

    FilesBridge(Saves saves) {
        this.saves = saves;
    }

    @JavascriptInterface
    public String open(String name, String type) throws IOException {
        return saves.open(name, type);
    }

    @JavascriptInterface
    public void write(String handle, String base64) throws IOException {
        saves.write(handle, base64);
    }

    @JavascriptInterface
    public String finish(String handle) throws IOException {
        return saves.finish(handle);
    }

    @JavascriptInterface
    public void abort(String handle) {
        saves.abort(handle);
    }
}
