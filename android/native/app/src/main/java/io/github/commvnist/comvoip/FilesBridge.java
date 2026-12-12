package io.github.commvnist.comvoip;

import android.webkit.JavascriptInterface;
import java.io.IOException;

/**
 * The page's way to save a file, as `comvoipFiles`: the WebView ignores
 * download links. It can only add new files to Downloads, named safely, so
 * it gives a page nothing to read; and the WebView shows only the app's
 * own pages (AppWebViewClient). Each call answers what it gives, or "!"
 * and why it failed, since the WebView passes a Java exception to the page
 * only as a generic error.
 */
final class FilesBridge {
    private final Saves saves;

    FilesBridge(Saves saves) {
        this.saves = saves;
    }

    @JavascriptInterface
    public String open(String name, String type) {
        try {
            return saves.open(name, type);
        } catch (IOException e) {
            return failed(e);
        }
    }

    @JavascriptInterface
    public String write(String handle, String base64) {
        try {
            saves.write(handle, base64);
            return "";
        } catch (IOException e) {
            return failed(e);
        }
    }

    @JavascriptInterface
    public String finish(String handle) {
        try {
            return saves.finish(handle);
        } catch (IOException e) {
            return failed(e);
        }
    }

    @JavascriptInterface
    public void abort(String handle) {
        saves.abort(handle);
    }

    private static String failed(IOException e) {
        String why = e.getMessage();
        return "!" + (why == null || why.isEmpty() ? "The file couldn't be saved." : why);
    }
}
