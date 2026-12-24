package io.github.commvnist.moose;

import android.net.Uri;
import android.webkit.WebView;
import androidx.annotation.NonNull;
import androidx.webkit.JavaScriptReplyProxy;
import androidx.webkit.WebMessageCompat;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.SecureRandom;
import java.util.Base64;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.Executor;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;
import java.util.regex.Pattern;

/**
 * The page's way to notifications, as `moosePush`, since a WebView has none:
 * to show one, and to be woken by pushes through an app the person chose for
 * it (UnifiedPush). A message listener like KeyBridge, for the same reasons,
 * and answered only to the app's own page.
 *
 * The page sends "&lt;id&gt; &lt;call&gt;" and the call's values, each in
 * base64 after a space, and gets JSON with the same id:
 *
 *   state                     whether Android lets the app notify, which app brings pushes and to what address
 *   allow                     the same, once the person was asked
 *   register vapid ask        the address and keys for the home, or why there are none; only with ask "1" may it ask the person
 *   names (id name place conversation until)*   what a push's places are called
 *   show place conversation title body
 *   close place
 *   off                       ends the pushes and forgets all of the above
 *   settings                  opens Android's page of the app's notifications
 */
final class PushBridge implements WebViewCompat.WebMessageListener {
    private static final String NAME = "moosePush";
    private static final Pattern ID = Pattern.compile("[A-Za-z0-9-]{1,64}");
    private static final Pattern VAPID = Pattern.compile("[A-Za-z0-9_-]{87}");
    /** Far above the 2,000 places a home keeps tokens for. */
    private static final int MOST_PLACES = 5_000;
    private static final int LONGEST = 1_000;
    /** How often, and how many times, an address is looked for: a distributor may have to reach its server first. */
    private static final long LOOK_MS = 250;
    private static final int LOOKS = 60;
    private static final SecureRandom RANDOM = new SecureRandom();
    /** One at a time, so that no two calls write one file, also over an activity made again. */
    private static final ScheduledExecutorService WORK = Executors.newSingleThreadScheduledExecutor();

    /** What the bridge needs of Android. */
    interface Phone {
        /** The packages that can deliver pushes. */
        List<String> distributors();
        /** What the person knows `distributor` by. */
        String label(String distributor);
        /** Asks which of `distributors` to use; null if none was chosen. */
        void choose(List<String> distributors, Consumer<String> chosen);
        /** `raise`: brings the distributor before the person for a moment first. */
        void register(PushBook.Entry entry, boolean raise);
        void unregister(PushBook.Entry entry);
        boolean allowed();
        /** Whether Android may still ask the person. */
        boolean asks();
        /** Has it ask, then says whether it did. */
        void ask(Consumer<Boolean> asked);
        void show(String origin, String place, boolean conversation, String title, String body);
        void close(String origin, String place);
        void clear(String origin);
        void settings();
    }

    private final PushBook book;
    private final Phone phone;
    private final Set<String> appOrigins;
    /** The distributors that were brought before the person since the app started. */
    private final Set<String> raised = new HashSet<>();

    PushBridge(PushBook book, Phone phone, Set<String> appOrigins) {
        this.book = book;
        this.phone = phone;
        this.appOrigins = appOrigins;
    }

    /** As KeyBridge's. */
    void listen(WebView view) {
        if (appOrigins.isEmpty() || !WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return;
        WebViewCompat.removeWebMessageListener(view, NAME);
        WebViewCompat.addWebMessageListener(view, NAME, new HashSet<>(appOrigins), this);
    }

    /** The app shows the page of `origin`. */
    void front(String origin) {
        WORK.execute(() -> {
            try {
                book.front(origin);
            } catch (IOException e) {
                // At worst a push shows for the page the person looks at.
            }
        });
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
        String text = message.getData();
        if (origin == null || text == null) return;
        WORK.execute(() -> answer(WORK, origin, text, answer -> view.post(() -> {
            // The page may have been left meanwhile.
            if (origin.equals(Routes.appOrigin(view.getUrl()))) reply.postMessage(answer);
        })));
    }

    /** Answers `text` of the page at `origin`, once what it asks for is done on `work`. */
    void answer(Executor work, String origin, String text, Consumer<String> reply) {
        String[] said = text.split(" ", -1);
        if (said.length < 2 || !ID.matcher(said[0]).matches()) return;
        Consumer<String> done = fields -> reply.accept("{\"id\":\"" + said[0] + "\"," + fields + "}");
        attempt(done, () -> {
            String[] values = new String[said.length - 2];
            for (int i = 0; i < values.length; i++) values[i] = new String(Base64.getDecoder().decode(said[i + 2]), StandardCharsets.UTF_8);
            call(work, origin, said[1], values, done);
        });
    }

    private interface Step {
        void run() throws IOException, GeneralSecurityException;
    }

    private static void attempt(Consumer<String> done, Step step) {
        try {
            step.run();
        } catch (IOException | GeneralSecurityException | RuntimeException e) {
            done.accept("\"error\":\"failed\"");
        }
    }

    private void call(Executor work, String origin, String call, String[] with, Consumer<String> done) throws IOException, GeneralSecurityException {
        String ok = "\"ok\":true";
        switch (call.equals("names") ? call : call + " " + with.length) {
            case "state 0" -> done.accept(state(origin, phone.asks()));
            case "allow 0" -> {
                if (phone.allowed()) done.accept(state(origin, true));
                else phone.ask(asked -> work.execute(() -> attempt(done, () -> done.accept(state(origin, asked)))));
            }
            case "register 2" -> register(work, origin, with[0], with[1].equals("1"), done);
            case "names" -> {
                names(origin, with);
                done.accept(ok);
            }
            case "show 4" -> {
                phone.show(origin, cut(with[0]), with[1].equals("1"), cut(with[2]), cut(with[3]));
                done.accept(ok);
            }
            case "close 1" -> {
                phone.close(origin, cut(with[0]));
                done.accept(ok);
            }
            case "off 0" -> {
                PushBook.Entry entry = book.of(origin);
                if (entry != null) drop(entry);
                phone.clear(origin);
                done.accept(ok);
            }
            case "settings 0" -> {
                phone.settings();
                done.accept(ok);
            }
            default -> done.accept("\"error\":\"refused\"");
        }
    }

    private String state(String origin, boolean asks) {
        PushBook.Entry entry = book.of(origin);
        String endpoint = entry == null ? null : book.heard(entry.token()).endpoint();
        return "\"allowed\":\"" + (phone.allowed() ? "yes" : asks ? "ask" : "no") + "\",\"endpoint\":" + quoted(endpoint) + ",\"by\":" + by(entry);
    }

    private void register(Executor work, String origin, String vapid, boolean ask, Consumer<String> done) throws IOException, GeneralSecurityException {
        if (!VAPID.matcher(vapid).matches()) {
            done.accept("\"error\":\"refused\"");
            return;
        }
        List<String> there = phone.distributors();
        raised.retainAll(there);
        PushBook.Entry entry = book.of(origin);
        String kept = entry != null && there.contains(entry.distributor()) ? entry.distributor() : null;
        // Another address than the one it gave: it was installed anew, or lost
        // what it had. It began again out of sight, so once more from the start.
        boolean anew = kept != null && movedOn(entry);
        if (anew) raised.remove(kept);
        // A token that failed or ended isn't used again.
        if (entry != null && (kept == null || anew || !entry.vapid().equals(vapid) || book.heard(entry.token()).failed() != null)) {
            drop(entry);
            entry = null;
        }
        if (entry != null) {
            begin(work, entry, ask, done);
        } else if (there.isEmpty()) {
            done.accept("\"error\":\"none\"");
        } else if (kept != null || there.size() == 1) {
            begin(work, make(origin, kept != null ? kept : there.get(0), vapid), ask, done);
        } else if (!ask) {
            done.accept("\"error\":\"choose\"");
        } else {
            phone.choose(there, chosen -> work.execute(() -> attempt(done, () -> {
                if (chosen == null) done.accept("\"error\":\"choose\"");
                else begin(work, make(origin, chosen, vapid), true, done);
            })));
        }
    }

    private boolean movedOn(PushBook.Entry entry) {
        String now = book.heard(entry.token()).endpoint();
        return now != null && entry.given() != null && !now.equals(entry.given());
    }

    private PushBook.Entry make(String origin, String distributor, String vapid) throws IOException, GeneralSecurityException {
        PushBook.Entry before = book.of(origin);
        if (before != null) drop(before);
        byte[] random = new byte[32];
        RANDOM.nextBytes(random);
        StringBuilder token = new StringBuilder();
        for (byte each : random) token.append(String.format("%02x", each));
        PushBook.Entry entry = new PushBook.Entry(token.toString(), origin, distributor, vapid, WebPush.make(), null, Map.of());
        book.keep(entry);
        return entry;
    }

    private void drop(PushBook.Entry entry) throws IOException {
        book.forget(entry.token());
        phone.unregister(entry);
    }

    /**
     * Registers with the distributor, also where it knows the app already, and
     * hands on the address it gives. Android lets an app begin to run for good
     * only while the person sees it, or just after, and a distributor does so
     * with its first registration: without that, ntfy gave an address and
     * fetched nothing until it was next opened. So it is brought up for that,
     * but by itself only once, as the page asks again when it is back in sight.
     */
    private void begin(Executor work, PushBook.Entry entry, boolean ask, Consumer<String> done) throws IOException {
        book.front(entry.origin());
        boolean first = book.heard(entry.token()).endpoint() == null;
        phone.register(entry, first && (raised.add(entry.distributor()) || ask));
        look(work, entry.token(), LOOKS, done);
    }

    private void look(Executor work, String token, int left, Consumer<String> done) throws IOException {
        PushBook.Entry entry = book.find(token);
        PushBook.Heard heard = book.heard(token);
        if (entry == null || heard.failed() != null || (heard.endpoint() == null && left == 0)) {
            done.accept("\"error\":\"" + ("action".equals(heard.failed()) ? "action" : "failed") + "\",\"by\":" + by(entry));
            return;
        }
        if (heard.endpoint() == null) {
            Runnable again = () -> attempt(done, () -> look(work, token, left - 1, done));
            if (work instanceof ScheduledExecutorService timed) timed.schedule(again, LOOK_MS, TimeUnit.MILLISECONDS);
            else work.execute(again);
            return;
        }
        if (!heard.endpoint().equals(entry.given())) book.keep(entry.gave(heard.endpoint()));
        done.accept("\"endpoint\":" + quoted(heard.endpoint()) + ",\"p256dh\":" + quoted(entry.keys().p256dh())
                + ",\"auth\":" + quoted(entry.keys().auth()) + ",\"by\":" + by(entry));
    }

    /** Kept only where pushes come: elsewhere nothing reads them. */
    private void names(String origin, String[] with) throws IOException {
        PushBook.Entry entry = book.of(origin);
        if (entry == null) return;
        if (with.length % 5 != 0 || with.length / 5 > MOST_PLACES) throw new IllegalArgumentException("not five values each");
        Map<String, PushBook.Place> places = new LinkedHashMap<>();
        for (int i = 0; i < with.length; i += 5) {
            places.put(cut(with[i]), new PushBook.Place(with[i + 1].isEmpty() ? null : cut(with[i + 1]), cut(with[i + 2]), with[i + 3].equals("1"),
                    with[i + 4].isEmpty() ? null : Long.valueOf(with[i + 4])));
        }
        if (!places.equals(entry.places())) book.keep(entry.named(places));
    }

    private String by(PushBook.Entry entry) {
        return quoted(entry == null ? null : phone.label(entry.distributor()));
    }

    private static String cut(String text) {
        return text.length() > LONGEST ? text.substring(0, LONGEST) : text;
    }

    /** `text` as JSON. */
    private static String quoted(String text) {
        if (text == null) return "null";
        StringBuilder out = new StringBuilder("\"");
        for (char c : text.toCharArray()) {
            if (c == '"' || c == '\\' || c < ' ') out.append(String.format("\\u%04x", (int) c));
            else out.append(c);
        }
        return out.append('"').toString();
    }
}
