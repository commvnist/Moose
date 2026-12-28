package io.github.commvnist.moose;

import android.net.Uri;
import android.webkit.WebView;
import androidx.annotation.NonNull;
import androidx.webkit.JavaScriptReplyProxy;
import androidx.webkit.WebMessageCompat;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;
import java.util.Base64;
import java.util.HashSet;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * The page's way to the phone's key store (SystemKey), as `mooseKeys`: a
 * message listener, which unlike a JavaScript interface tells which origin
 * and frame speaks. Only the app's own page in the view itself is answered.
 * An older WebView has no such listener, and the page then finds no store.
 *
 * The page sends "&lt;id&gt; keyStore", "&lt;id&gt; sealKey &lt;base64&gt;",
 * "&lt;id&gt; openKey &lt;base64&gt;" or "&lt;id&gt; freeSpace", and gets JSON
 * with the same id. The last is the room on the disk that holds the app's
 * data, for before the page writes much of it anew. "mendStart" and the
 * like are about what a full disk left of the databases (Mend).
 */
final class KeyBridge implements WebViewCompat.WebMessageListener {
    private static final String NAME = "mooseKeys";
    /**
     * This run of the app: what the page sealed counts for it only once it
     * has opened in another run. Android may make the activity again within
     * one.
     */
    static final String RUN = UUID.randomUUID().toString();
    /** One at a time, so that two calls never both make a key. */
    private static final ExecutorService WORK = Executors.newSingleThreadExecutor();
    private static final Pattern MESSAGE = Pattern.compile("([A-Za-z0-9-]{1,64}) ([A-Za-z]{1,16})(?: ([A-Za-z0-9+/=_-]{0,8192}))?");

    private static final Set<String> MENDS = Set.of("mendStart", "mendAgain", "mendKeep", "mendAnyway", "mendOver", "mendLost", "mendNew", "mendStays", "mendDrop", "mendKept");

    /** The disk that holds the app's data. */
    interface Disk {
        /** The bytes the app may still use. Throws where the system doesn't say. */
        long free();

        /** What came of mending the databases. */
        default Mend.Came mend(String when, String origin) {
            throw new UnsupportedOperationException();
        }
    }

    private final SystemKey key;
    private final Disk disk;
    private final Set<String> appOrigins;

    KeyBridge(SystemKey key, Disk disk, Set<String> appOrigins) {
        this.key = key;
        this.disk = disk;
        this.appOrigins = appOrigins;
    }

    /**
     * Gives the pages of every app origin the object, from the next page
     * loaded on. The page shown now can't reach it any more, so this is only
     * for when another is about to load.
     */
    void listen(WebView view) {
        if (appOrigins.isEmpty() || !WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return;
        WebViewCompat.removeWebMessageListener(view, NAME);
        WebViewCompat.addWebMessageListener(view, NAME, new HashSet<>(appOrigins), this);
    }

    @Override
    public void onPostMessage(
            @NonNull WebView view,
            @NonNull WebMessageCompat message,
            @NonNull Uri sourceOrigin,
            boolean isMainFrame,
            @NonNull JavaScriptReplyProxy reply) {
        if (message.getType() != WebMessageCompat.TYPE_STRING) return;
        String text = message.getData();
        String origin = pageOrigin(sourceOrigin.toString(), isMainFrame, view.getUrl(), appOrigins);
        // A mending may take a while, and waits for no key.
        (text != null && text.contains(" mend") ? Mend.WORK : WORK).execute(() -> {
            String answer = answer(key, disk, origin, text);
            if (answer == null) return;
            view.post(() -> {
                // The page may have been left meanwhile.
                if (origin != null && !origin.equals(Routes.appOrigin(view.getUrl()))) return;
                reply.postMessage(answer);
            });
        });
    }

    /**
     * The origin of the app's own page that speaks, or null: for a frame
     * within it, and for a page that isn't the app's or isn't one of those
     * it shows from its own files, the one an account moves to among them.
     */
    static String pageOrigin(String source, boolean isMainFrame, String page, Set<String> appOrigins) {
        String origin = Routes.appOrigin(source);
        if (!isMainFrame || origin == null || !appOrigins.contains(origin)) return null;
        return (Routes.isAppPage(page) || Routes.isMovePage(page)) && origin.equals(Routes.appOrigin(page)) ? origin : null;
    }

    /** The answer to `text` for the page at `origin` (null: not the app's own), or null where there is no id to answer to. */
    static String answer(SystemKey key, Disk disk, String origin, String text) {
        Matcher message = text == null ? null : MESSAGE.matcher(text);
        if (message == null || !message.matches()) return null;
        String id = message.group(1);
        try {
            return "{\"id\":\"" + id + "\"," + result(key, disk, origin, message.group(2), message.group(3)) + "}";
        } catch (SystemKey.Refusal e) {
            return "{\"id\":\"" + id + "\",\"error\":\"" + e.getMessage() + "\"}";
        }
    }

    private static String result(SystemKey key, Disk disk, String origin, String call, String value) throws SystemKey.Refusal {
        if (origin == null) throw new SystemKey.Refusal(SystemKey.REFUSED);
        if (call.equals("keyStore") && value == null) return "\"kind\":\"android\",\"run\":\"" + RUN + "\"";
        if (call.equals("freeSpace") && value == null) return "\"bytes\":" + free(disk);
        // With a time in ms: the server's, or that of the loss which was read.
        boolean isTime = (call.equals("mendTime") || call.equals("mendTold")) && value != null && value.matches("[0-9]{1,15}");
        // With the mark of a sign-in.
        boolean isSign = (call.equals("mendLeaves") || call.equals("mendGone")) && value != null && value.matches("[A-Za-z0-9_-]{1,64}");
        if (value == null && MENDS.contains(call) || isTime || isSign) {
            Mend.Came came;
            try {
                came = disk.mend(isTime || isSign ? call + " " + value : call, origin);
            } catch (RuntimeException | OutOfMemoryError e) {
                // The page opens nothing until it is answered.
                throw new SystemKey.Refusal(Mend.UNREAD);
            }
            if (came.error != null) throw new SystemKey.Refusal(came.error);
            return "\"mended\":" + came.mended + ",\"whole\":" + came.whole
                    + (came.back > 0 ? ",\"back\":" + came.back : "")
                    + (came.out == null ? "" : came.out.isEmpty() ? ",\"out\":true" : ",\"out\":\"" + came.out + "\"");
        }
        if (value == null) throw new SystemKey.Refusal(SystemKey.REFUSED);
        byte[] bytes;
        try {
            bytes = Base64.getDecoder().decode(value);
        } catch (IllegalArgumentException e) {
            throw new SystemKey.Refusal(SystemKey.REFUSED);
        }
        if (call.equals("sealKey")) return "\"blob\":\"" + base64(key.seal(origin, bytes)) + "\"";
        if (call.equals("openKey")) return "\"secret\":\"" + base64(key.open(origin, bytes)) + "\",\"again\":false";
        throw new SystemKey.Refusal(SystemKey.REFUSED);
    }

    private static long free(Disk disk) throws SystemKey.Refusal {
        try {
            long bytes = disk.free();
            if (bytes >= 0) return bytes;
        } catch (RuntimeException e) {
            // Told below, without the reason.
        }
        throw new SystemKey.Refusal(SystemKey.LATER);
    }

    private static String base64(byte[] bytes) {
        return Base64.getEncoder().encodeToString(bytes);
    }
}
