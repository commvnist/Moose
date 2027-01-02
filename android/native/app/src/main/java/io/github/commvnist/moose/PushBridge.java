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
import java.util.ArrayList;
import java.util.Base64;
import java.util.HashMap;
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
 * to show one, and to be woken by pushes, over the app's own line to the server
 * (PushLine) or through an app the person chose for it (UnifiedPush). A message listener like KeyBridge, for the same reasons,
 * and answered only to the app's own page.
 *
 * The page sends "&lt;id&gt; &lt;call&gt;" and the call's values, each in
 * base64 after a space, and gets JSON with the same id:
 *
 *   state                     whether Android lets the app notify, which app brings pushes, to what address, and whether that one waits for its server
 *   allow                     the same, once the person was asked
 *   register vapid ask way    the address and keys for the home, or why there are none; only with ask "1" may it ask the person. Way "own" is the app's own line, "other" another app, and "" what there is, or the own
 *   listens                   the home took the address: the own line opens
 *   battery                   has Android ask whether the app may run while the phone sleeps, then as state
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
    /** What Pushes hears while the distributor's server is down. */
    private static final String WAIT = "wait";
    /** The reasons for no address that the page has its own words for. */
    private static final Set<String> TOLD = Set.of("action", "insecure", WAIT);
    private static final SecureRandom RANDOM = new SecureRandom();
    /** One at a time, so that no two calls write one file, also over an activity made again. */
    private static final ScheduledExecutorService WORK = Executors.newSingleThreadScheduledExecutor();

    /** What the bridge needs of Android. */
    interface Phone {
        /** The packages that can deliver pushes. */
        List<String> distributors();
        /** When `distributor` was installed, or 0 if it isn't there. */
        long installed(String distributor);
        /** What the person knows `distributor` by. */
        String label(String distributor);
        /** Asks which of `distributors` to use; null if none was chosen. */
        void choose(List<String> distributors, Consumer<String> chosen);
        /** Brings `distributor` before the person for a moment; then, or if that can't be, runs `up` once. */
        void raise(String distributor, Runnable up);
        void register(PushBook.Entry entry);
        void unregister(PushBook.Entry entry);
        boolean allowed();
        /** Whether Android may still ask the person. */
        boolean asks();
        /** Has it ask, then says whether it did. */
        void ask(Consumer<Boolean> asked);
        void show(String origin, String place, boolean conversation, String title, String body);
        void close(String origin, String place);
        void clear(String origin);
        /** The page of `origin` is there now: if the person looks at it, it shows itself what is new. */
        void opened(String origin);
        void settings();
        /** The app's own name as a package. */
        String own();
        /** Opens and ends the app's own lines, as the book has them now. */
        void lines();
        /** The cookie of `origin`, or null. */
        String door(String origin);
        /** Whether the app may use the network while the phone sleeps. */
        boolean awake();
        /** Has Android ask for that, then runs `asked`. */
        void keepAwake(Runnable asked);
    }

    /** A registration the distributor hasn't answered yet, and the page's calls that wait for that. */
    private static final class Asked {
        final String origin;
        final String token;
        final List<Consumer<String>> waiting = new ArrayList<>();
        boolean raised;
        /** Counts how often it was begun: only the last one is looked at. */
        int round;

        Asked(PushBook.Entry entry) {
            origin = entry.origin();
            token = entry.token();
        }
    }

    private final PushBook book;
    private final Phone phone;
    private final Set<String> appOrigins;
    /** The distributors that were brought before the person since the app started. */
    private final Set<String> raised = new HashSet<>();
    /** What waits until a distributor is up. Registered before, it would begin out of sight, which being brought up then doesn't mend. */
    private final Map<String, List<Runnable>> rising = new HashMap<>();
    /** By the page's origin. */
    private final Map<String, Asked> open = new HashMap<>();
    /** When the distributor that last answered for an origin was installed. */
    private final Map<String, Long> installs = new HashMap<>();
    /** The distributor of the page that ended its pushes last: that of an account which moves goes on to the next one's. */
    private String last;
    /** Whether Android answered for the person, who refused for good. */
    private boolean refused;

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
        phone.opened(origin);
        WORK.execute(() -> {
            try {
                book.front(origin);
                book.seen(origin);
                throughDoor(origin);
            } catch (IOException e) {
                // At worst a push shows for the page the person looks at.
            }
        });
    }

    /** The person looks at the page of `origin`, or left it for good: nothing there is news any more. */
    void seen(String origin) {
        WORK.execute(() -> {
            try {
                book.seen(origin);
            } catch (IOException e) {
                // At worst its mark stays until the next time.
            }
        });
    }

    /** Whether pushes came for `origin` that its page hasn't shown. */
    boolean news(String origin) {
        return book.news(origin);
    }

    /** The app goes out of sight: from now on the line needs the door the page of `origin` has by now. */
    void left(String origin) {
        WORK.execute(() -> {
            try {
                if (throughDoor(origin)) phone.lines();
            } catch (IOException e) {
                // The next time, then: the line says so if it stays shut.
            }
        });
    }

    /** Keeps the door of a private server for the line, which may be another since: whether it is. */
    private boolean throughDoor(String origin) throws IOException {
        PushBook.Entry entry = book.of(origin);
        String door = phone.door(origin);
        if (entry == null || !isOwn(entry) || door == null || door.equals(entry.door())) return false;
        book.keep(entry.through(door));
        return true;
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

    private void attempt(Asked asked, Step step) {
        attempt(answer -> answer(asked, answer), step);
    }

    private void answer(Asked asked, String fields) {
        asked.round++;
        open.remove(asked.origin, asked);
        List<Consumer<String>> waiting = List.copyOf(asked.waiting);
        asked.waiting.clear();
        for (Consumer<String> each : waiting) each.accept(fields);
    }

    private void call(Executor work, String origin, String call, String[] with, Consumer<String> done) throws IOException, GeneralSecurityException {
        String ok = "\"ok\":true";
        switch (call.equals("names") ? call : call + " " + with.length) {
            case "state 0" -> done.accept(state(origin));
            case "allow 0" -> {
                if (phone.allowed()) done.accept(state(origin));
                else phone.ask(asked -> work.execute(() -> attempt(done, () -> {
                    refused = !asked;
                    done.accept(state(origin));
                })));
            }
            case "register 3" -> register(work, origin, with[0], with[1].equals("1"), with[2], done);
            case "listens 0" -> {
                PushBook.Entry entry = book.of(origin);
                if (entry != null && isOwn(entry) && !entry.listens()) book.keep(entry.gave(entry.line()));
                throughDoor(origin);
                phone.lines();
                done.accept(ok);
            }
            case "battery 0" -> phone.keepAwake(() -> work.execute(() -> attempt(done, () -> done.accept(state(origin)))));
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
                if (entry != null) {
                    last = entry.distributor();
                    drop(entry);
                }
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

    private String state(String origin) {
        PushBook.Entry entry = book.of(origin);
        PushBook.Heard heard = entry == null ? null : book.heard(entry.token());
        // Gone or installed anew since it answered, it brings nothing there any
        // more: the page registers again.
        Long since = installs.get(origin);
        boolean same = heard != null && (since == null || since == phone.installed(entry.distributor()));
        boolean allowed = phone.allowed();
        if (allowed) refused = false;
        return "\"allowed\":\"" + (allowed ? "yes" : phone.asks() && !refused ? "ask" : "no") + "\",\"endpoint\":" + quoted(same ? heard.endpoint() : null)
                + ",\"by\":" + by(entry) + ",\"waits\":" + (heard != null && WAIT.equals(heard.failed()))
                + ",\"own\":" + (entry != null && isOwn(entry)) + ",\"others\":" + !phone.distributors().isEmpty() + ",\"awake\":" + phone.awake();
    }

    private boolean isOwn(PushBook.Entry entry) {
        return entry.distributor().equals(phone.own());
    }

    private void register(Executor work, String origin, String vapid, boolean ask, String way, Consumer<String> done) throws IOException, GeneralSecurityException {
        if (!VAPID.matcher(vapid).matches()) {
            done.accept("\"error\":\"refused\"");
            return;
        }
        List<String> there = phone.distributors();
        raised.retainAll(there);
        PushBook.Entry entry = book.of(origin);
        String kind = entry == null ? last : entry.distributor();
        if (way.equals("own") || (way.isEmpty() && (kind == null || !there.contains(kind)))) {
            own(entry, origin, vapid, done);
            return;
        }
        String kept = entry != null && there.contains(entry.distributor()) ? entry.distributor() : null;
        String failed = entry == null ? null : book.heard(entry.token()).failed();
        // A token that failed or ended isn't used again.
        if (entry != null && (kept == null || !entry.vapid().equals(vapid) || (failed != null && !failed.equals(WAIT)))) {
            drop(entry);
            entry = null;
        }
        if (entry != null) {
            begin(work, entry, ask, done);
        } else if (there.isEmpty()) {
            done.accept("\"error\":\"none\"");
        } else if (kept != null || there.size() == 1) {
            begin(work, make(origin, kept != null ? kept : there.get(0), vapid), ask, done);
        } else if (!ask && last != null && there.contains(last)) {
            begin(work, make(origin, last, vapid), false, done);
        } else if (!ask) {
            done.accept("\"error\":\"choose\"");
        } else {
            phone.choose(there, chosen -> work.execute(() -> attempt(done, () -> {
                if (chosen == null) done.accept("\"error\":\"choose\"");
                else begin(work, make(origin, chosen, vapid), true, done);
            })));
        }
    }

    /** The app's own line: the home is given its token, and it opens once the home has that (listens). */
    private void own(PushBook.Entry before, String origin, String vapid, Consumer<String> done) throws IOException, GeneralSecurityException {
        PushBook.Entry entry = before;
        if (entry == null || !isOwn(entry) || !entry.vapid().equals(vapid) || book.heard(entry.token()).failed() != null) {
            entry = make(origin, phone.own(), vapid);
            String door = phone.door(origin);
            if (door != null) book.keep(entry = entry.through(door));
            book.hear(entry.token(), entry.line(), null);
        }
        installs.remove(origin);
        book.front(origin);
        done.accept(given(entry, entry.line()));
    }

    private PushBook.Entry make(String origin, String distributor, String vapid) throws IOException, GeneralSecurityException {
        PushBook.Entry before = book.of(origin);
        if (before != null) drop(before);
        byte[] random = new byte[32];
        RANDOM.nextBytes(random);
        StringBuilder token = new StringBuilder();
        for (byte each : random) token.append(String.format("%02x", each));
        PushBook.Entry entry = new PushBook.Entry(token.toString(), origin, distributor, vapid, WebPush.make(), null, Map.of(), null);
        book.keep(entry);
        return entry;
    }

    private void drop(PushBook.Entry entry) throws IOException {
        book.forget(entry.token());
        if (isOwn(entry)) phone.lines();
        else phone.unregister(entry);
    }

    /**
     * Registers with the distributor, also where it knows the app already, and
     * hands on the address it gives. Android lets an app begin to run for good
     * only while the person sees it, or just after, and a distributor does so
     * with its first registration: without that, ntfy gave an address and
     * fetched nothing until it was next opened. So it is brought up for that,
     * but by itself only once, as the page asks again when it is back in sight.
     * One registration at a time: who asks meanwhile gets the same answer.
     */
    private void begin(Executor work, PushBook.Entry entry, boolean ask, Consumer<String> done) throws IOException {
        book.front(entry.origin());
        Asked before = open.get(entry.origin());
        boolean joins = before != null && before.token.equals(entry.token());
        Asked asked = joins ? before : new Asked(entry);
        if (!joins) open.put(entry.origin(), asked);
        asked.waiting.add(done);
        if (joins && asked.raised) return;
        String by = entry.distributor();
        boolean raise = book.heard(entry.token()).endpoint() == null && (raised.add(by) || ask);
        if (joins && !raise) return;
        asked.raised = raise;
        int round = ++asked.round;
        Runnable register = () -> attempt(asked, () -> send(work, asked, round));
        if (rising.containsKey(by)) {
            rising.get(by).add(register);
        } else if (raise) {
            rising.put(by, new ArrayList<>(List.of(register)));
            phone.raise(by, () -> work.execute(() -> rising.remove(by).forEach(Runnable::run)));
        } else {
            register.run();
        }
    }

    private void send(Executor work, Asked asked, int round) throws IOException, GeneralSecurityException {
        if (asked.round != round) return;
        PushBook.Entry entry = book.find(asked.token);
        // Turned off meanwhile, it isn't registered after all.
        long before = book.heard(asked.token).answers();
        if (entry != null) phone.register(entry);
        look(work, asked, round, before, LOOKS);
    }

    /** Waits until the distributor said something after `before`: what it said earlier may be from before it was installed anew. */
    private void look(Executor work, Asked asked, int round, long before, int left) throws IOException, GeneralSecurityException {
        if (asked.round != round) return;
        PushBook.Entry entry = book.find(asked.token);
        PushBook.Heard heard = book.heard(asked.token);
        boolean answered = heard.answers() != before;
        if (entry != null && !answered && left > 0) {
            Runnable again = () -> attempt(asked, () -> look(work, asked, round, before, left - 1));
            if (work instanceof ScheduledExecutorService timed) timed.schedule(again, LOOK_MS, TimeUnit.MILLISECONDS);
            else work.execute(again);
            return;
        }
        if (entry == null || heard.failed() != null || !answered) {
            String why = entry != null && heard.failed() != null && TOLD.contains(heard.failed()) ? heard.failed() : "failed";
            answer(asked, "\"error\":\"" + why + "\",\"by\":" + by(entry));
            return;
        }
        if (entry.given() != null && !heard.endpoint().equals(entry.given())) {
            // It was installed anew, or lost what it had, and began again out
            // of sight: once more from the start, with it in sight.
            raised.remove(entry.distributor());
            open.remove(asked.origin, asked);
            PushBook.Entry next = make(entry.origin(), entry.distributor(), entry.vapid());
            for (Consumer<String> each : asked.waiting) attempt(each, () -> begin(work, next, false, each));
            return;
        }
        installs.put(asked.origin, phone.installed(entry.distributor()));
        if (entry.given() == null) book.keep(entry.gave(heard.endpoint()));
        answer(asked, given(entry, heard.endpoint()));
    }

    /** What the home is given for `entry`. */
    private String given(PushBook.Entry entry, String endpoint) {
        return "\"endpoint\":" + quoted(endpoint) + ",\"p256dh\":" + quoted(entry.keys().p256dh())
                + ",\"auth\":" + quoted(entry.keys().auth()) + ",\"by\":" + by(entry);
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
    static String quoted(String text) {
        if (text == null) return "null";
        StringBuilder out = new StringBuilder("\"");
        for (char c : text.toCharArray()) {
            if (c == '"' || c == '\\' || c < ' ') out.append(String.format("\\u%04x", (int) c));
            else out.append(c);
        }
        return out.append('"').toString();
    }
}
