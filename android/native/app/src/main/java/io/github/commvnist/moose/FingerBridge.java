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
import java.util.function.Consumer;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * The page's way to the fingerprint or face the phone knows, as
 * `mooseFinger`, for the lock of this device (web/src/finger.ts): a listener
 * as KeyBridge is, and for the same pages only. "&lt;id&gt; &lt;call&gt;
 * [&lt;base64&gt;]" is answered with JSON of the same id:
 *
 *   state        whether the phone can, "yes", "enrol" while it knows no
 *                finger or face, or "no"
 *   make         asks for the finger, and gives 32 new random bytes and what
 *                seals them
 *   open sealed  asks for the finger, and gives the bytes
 *   off          forgets the key of this page's server
 */
final class FingerBridge implements WebViewCompat.WebMessageListener {
    private static final String NAME = "mooseFinger";
    private static final Pattern MESSAGE = Pattern.compile("([A-Za-z0-9-]{1,64}) (state|make|open|off)(?: ([A-Za-z0-9+/=]{1,256}))?");

    /** Why there is no answer: the words the page knows them by. */
    static final String REFUSED = "refused";
    /** The phone's fingers or faces changed, or the key is gone: what was sealed never opens again. */
    static final String CHANGED = "changed";
    static final String CANCELLED = "cancelled";
    /** Too many wrong tries: Android waits, or wants the phone's own PIN first. */
    static final String LOCKED = "locked";
    static final String LATER = "later";

    /** What a finger gave, or why it gave nothing. `sealed` only where the bytes are new. */
    record Answer(byte[] opened, byte[] sealed, String error) {
        static Answer failed(String error) {
            return new Answer(null, null, error);
        }
    }

    interface Phone {
        /** "yes", "enrol" or "no". */
        String state();

        void make(String origin, Consumer<Answer> done);

        void open(String origin, byte[] sealed, Consumer<Answer> done);

        void off(String origin);
    }

    private final Phone phone;
    private final Set<String> appOrigins;

    FingerBridge(Phone phone, Set<String> appOrigins) {
        this.phone = phone;
        this.appOrigins = appOrigins;
    }

    /** As KeyBridge's. */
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
        String origin = KeyBridge.pageOrigin(sourceOrigin.toString(), isMainFrame, view.getUrl(), appOrigins);
        answer(origin, message.getData(), answer -> view.post(() -> {
            // The page may have been left while the finger was asked for.
            if (origin != null && !origin.equals(Routes.appOrigin(view.getUrl()))) return;
            reply.postMessage(answer);
        }));
    }

    void answer(String origin, String text, Consumer<String> done) {
        Matcher message = text == null ? null : MESSAGE.matcher(text);
        if (message == null || !message.matches()) return;
        String id = "{\"id\":\"" + message.group(1) + "\",";
        String value = message.group(3);
        String call = message.group(2);
        Consumer<Answer> then = answer -> done.accept(id + (answer.error() != null
                ? "\"error\":\"" + answer.error() + "\"}"
                : "\"opened\":\"" + base64(answer.opened()) + "\"" + (answer.sealed() == null ? "" : ",\"sealed\":\"" + base64(answer.sealed()) + "\"") + "}"));
        if (origin == null || call.equals("open") != (value != null)) {
            then.accept(Answer.failed(REFUSED));
            return;
        }
        switch (call) {
            case "state" -> done.accept(id + "\"state\":\"" + phone.state() + "\"}");
            case "make" -> phone.make(origin, then);
            case "off" -> {
                phone.off(origin);
                done.accept(id + "\"ok\":true}");
            }
            default -> {
                byte[] sealed;
                try {
                    sealed = Base64.getDecoder().decode(value);
                } catch (IllegalArgumentException e) {
                    then.accept(Answer.failed(REFUSED));
                    return;
                }
                phone.open(origin, sealed, then);
            }
        }
    }

    private static String base64(byte[] bytes) {
        return Base64.getEncoder().encodeToString(bytes);
    }
}
