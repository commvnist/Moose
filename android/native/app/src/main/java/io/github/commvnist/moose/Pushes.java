package io.github.commvnist.moose;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * What the app makes of what a distributor sends it, by UnifiedPush's intents
 * for Android (https://unifiedpush.org/developers/spec/android/, AND_3.1.0).
 * Any app can send those, so one counts only with a token the app gave its
 * distributor, which nobody else learns. Android names the sender only from 14
 * on, and only of an app that lets it, as ntfy doesn't; where it does, one from
 * another app than that distributor is refused as well. A push says by which tag the phone was woken and
 * what kind of wake it is, nothing else (crates/server/src/notify/push.rs, `payload`).
 */
final class Pushes {
    static final String NEW_ENDPOINT = "org.unifiedpush.android.connector.NEW_ENDPOINT";
    static final String MESSAGE = "org.unifiedpush.android.connector.MESSAGE";
    static final String UNREGISTERED = "org.unifiedpush.android.connector.UNREGISTERED";
    static final String TEMP_UNAVAILABLE = "org.unifiedpush.android.connector.TEMP_UNAVAILABLE";
    static final String REGISTRATION_FAILED = "org.unifiedpush.android.connector.REGISTRATION_FAILED";

    /** An address as the bridge can pass it on: no quote and no backslash in it. */
    private static final Pattern ENDPOINT = Pattern.compile("https://[!#-\\[\\]-~]{1,992}");
    private static final Pattern TAG = Pattern.compile("\"t\"\\s*:\\s*\"([A-Za-z0-9_-]{1,64})\"");
    private static final Pattern KIND = Pattern.compile("\"k\"\\s*:\\s*\"([a-z-]{1,32})\"");
    /** Under this name the page keeps until when the account is at Do not disturb. */
    private static final String QUIET = "quiet";
    /** And this, while notifications may say only that something came. */
    private static final String PLAIN = "plain";

    /** An intent, as far as it matters. `sender` is null where Android doesn't name it. */
    record Sent(String action, String token, String sender, String endpoint, byte[] body, String reason) {}

    enum What { MESSAGE, MENTION, ACCOUNT, SIGN_IN, ENDING, STOPPED }

    /** What to show for one, on the page of `origin`; `place` is null where it isn't known. */
    record Notice(What what, String origin, PushBook.Place place) {
        /** Whether something waits on that page, for its mark in the list of servers. */
        boolean isNews() {
            return what != What.STOPPED && what != What.ENDING;
        }
    }

    /** `entry` is null where the intent isn't to be heeded, `notice` where there is nothing to show; `news`: pushes come to another address, or stopped, or come again. */
    record Outcome(PushBook.Entry entry, Notice notice, boolean news) {}

    private static final Outcome IGNORED = new Outcome(null, null, false);

    private Pushes() {}

    static Outcome received(PushBook book, Sent sent, long now) throws IOException {
        PushBook.Entry entry = book.find(sent.token);
        if (entry == null || (sent.sender != null && !sent.sender.equals(entry.distributor())) || sent.action == null) return IGNORED;
        PushBook.Heard before = book.heard(entry.token());
        switch (sent.action) {
            case NEW_ENDPOINT:
                if (sent.endpoint != null && sent.endpoint.startsWith("http://")) {
                    // The home sends to none of those.
                    book.hear(entry.token(), null, "insecure");
                    // No news where none was given yet: the page asked for this one itself.
                    return new Outcome(entry, entry.given() == null ? null : stopped(entry), entry.given() != null);
                }
                if (sent.endpoint == null || !ENDPOINT.matcher(sent.endpoint).matches()) return IGNORED;
                book.hear(entry.token(), sent.endpoint, null);
                // Only the page can tell the home of a new one.
                return new Outcome(entry, entry.given() == null || entry.given().equals(sent.endpoint) ? null : stopped(entry),
                        before.failed() != null || !sent.endpoint.equals(before.endpoint()));
            case TEMP_UNAVAILABLE:
                // It gives the address again once its server is back.
                book.hear(entry.token(), before.endpoint(), "wait");
                return new Outcome(entry, null, !"wait".equals(before.failed()));
            case REGISTRATION_FAILED:
                if (before.endpoint() == null) book.hear(entry.token(), null, "ACTION_REQUIRED".equals(sent.reason) ? "action" : "failed");
                return new Outcome(entry, null, false);
            case UNREGISTERED:
                book.hear(entry.token(), null, "gone");
                return new Outcome(entry, entry.given() == null || before.endpoint() == null ? null : stopped(entry), true);
            case MESSAGE:
                return new Outcome(entry, message(entry, sent.body, now), false);
            default:
                return IGNORED;
        }
    }

    private static Notice stopped(PushBook.Entry entry) {
        return new Notice(What.STOPPED, entry.origin(), null);
    }

    private static Notice message(PushBook.Entry entry, byte[] body, long now) {
        String text;
        try {
            text = new String(entry.keys().open(body), StandardCharsets.UTF_8);
        } catch (GeneralSecurityException | IllegalArgumentException e) {
            // Not from the home, which alone was given the keys.
            return null;
        }
        String kind = first(KIND, text);
        if ("account".equals(kind)) return new Notice(What.ACCOUNT, entry.origin(), null);
        if ("sign-in".equals(kind)) return new Notice(What.SIGN_IN, entry.origin(), null);
        if ("ending".equals(kind)) return new Notice(What.ENDING, entry.origin(), null);
        PushBook.Place quiet = entry.places().get(QUIET);
        String id = first(TAG, text);
        PushBook.Place place = id == null || id.equals(QUIET) || id.equals(PLAIN) ? null : entry.places().get(id);
        if ((quiet != null && quiet.quiet(now)) || (place != null && place.quiet(now))) return null;
        if (entry.places().containsKey(PLAIN)) return new Notice(What.MESSAGE, entry.origin(), place == null ? null : new PushBook.Place(null, place.place(), place.conversation(), place.until()));
        return new Notice("mention".equals(kind) ? What.MENTION : What.MESSAGE, entry.origin(), place);
    }

    private static String first(Pattern pattern, String text) {
        Matcher found = pattern.matcher(text);
        return found.find() ? found.group(1) : null;
    }
}
