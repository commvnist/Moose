package io.github.commvnist.moose;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Properties;
import java.util.regex.Pattern;

/**
 * What this phone keeps to be woken by pushes, in files both of the app's
 * processes read: a file for each server's page that turned notifications on,
 * named by the token its distributor knows it by. The app writes those, and
 * PushReceiver, in its own process, writes what it hears beside them, so no
 * file has two writers. A mark for news is a file without content.
 */
final class PushBook {
    private static final Pattern TOKEN = Pattern.compile("[0-9a-f]{64}");
    private static final String HEARD = ".heard";
    private static final String NEWS = ".news";
    private static final String FRONT = "front";
    private static final String NEXT = ".new";

    /** What a tag the phone is woken by is of, as the page says; `name` is null where none may be kept. */
    record Place(String name, String place, boolean conversation, Long until) {
        /** Whether nothing of it may show: until a time, or (0) until that is changed. */
        boolean quiet(long now) {
            return until != null && (until == 0 || until > now);
        }
    }

    /** One server's page. `given`: the address its home was last given; `door`: the cookie of a server that shows itself to nobody else. */
    record Entry(String token, String origin, String distributor, String vapid, WebPush keys, String given, Map<String, Place> places, String door) {
        Entry gave(String endpoint) {
            return new Entry(token, origin, distributor, vapid, keys, endpoint, places, door);
        }

        Entry named(Map<String, Place> now) {
            return new Entry(token, origin, distributor, vapid, keys, given, now, door);
        }

        Entry through(String now) {
            return new Entry(token, origin, distributor, vapid, keys, given, places, now);
        }

        /** Where pushes come over the app's own line, as its home knows it. */
        String line() {
            return PushLine.SCHEME + token;
        }

        /** Whether the app itself listens for this one: its home took the line. */
        boolean listens() {
            return line().equals(given);
        }
    }

    /**
     * What the distributor said last: an address, or why there is none, or
     * "wait" beside the address while its server is down. `answers` counts all
     * it said, also the same again: only that tells an answer to a registration
     * from what was there before it.
     */
    record Heard(String endpoint, String failed, long answers) {}

    private final File at;

    /** In the folder `at`, made when it is first needed. */
    PushBook(File at) {
        this.at = at;
    }

    /** The entry `token` belongs to, or null. */
    Entry find(String token) {
        if (token == null || !TOKEN.matcher(token).matches()) return null;
        Properties kept = read(token);
        if (kept == null || kept.getProperty("origin") == null || kept.getProperty("distributor") == null) return null;
        Map<String, Place> places = new LinkedHashMap<>();
        for (int i = 0; kept.getProperty("id." + i) != null; i++) {
            String until = kept.getProperty("until." + i);
            places.put(kept.getProperty("id." + i), new Place(kept.getProperty("name." + i), kept.getProperty("place." + i, ""),
                    kept.getProperty("conversation." + i) != null, number(until, null)));
        }
        WebPush keys = new WebPush(kept.getProperty("secret"), kept.getProperty("p256dh"), kept.getProperty("auth"));
        return new Entry(token, kept.getProperty("origin"), kept.getProperty("distributor"), kept.getProperty("vapid", ""), keys, kept.getProperty("given"), places, kept.getProperty("door"));
    }

    /** The entry of the page at `origin`, or null. */
    Entry of(String origin) {
        for (Entry entry : all()) if (entry.origin().equals(origin)) return entry;
        return null;
    }

    List<Entry> all() {
        List<Entry> all = new ArrayList<>();
        String[] names = at.list();
        if (names == null) return all;
        for (String name : names) {
            Entry entry = find(name);
            if (entry != null) all.add(entry);
        }
        return all;
    }

    /** Those the app listens for itself: not where the server ended it, until the page registers anew. */
    List<Entry> listening() {
        List<Entry> all = all();
        all.removeIf(entry -> !entry.listens() || heard(entry.token()).failed() != null);
        return all;
    }

    void keep(Entry entry) throws IOException {
        sweep();
        Properties kept = new Properties();
        put(kept, "origin", entry.origin());
        put(kept, "distributor", entry.distributor());
        put(kept, "vapid", entry.vapid());
        put(kept, "secret", entry.keys().secret());
        put(kept, "p256dh", entry.keys().p256dh());
        put(kept, "auth", entry.keys().auth());
        put(kept, "given", entry.given());
        put(kept, "door", entry.door());
        int i = 0;
        for (Map.Entry<String, Place> each : entry.places().entrySet()) {
            Place place = each.getValue();
            put(kept, "id." + i, each.getKey());
            put(kept, "name." + i, place.name());
            put(kept, "place." + i, place.place());
            put(kept, "conversation." + i, place.conversation() ? "yes" : null);
            put(kept, "until." + i, place.until() == null ? null : place.until().toString());
            i++;
        }
        write(entry.token(), kept);
    }

    /** Leaves nothing of `token`: what comes with it from now on is nobody's. */
    void forget(String token) throws IOException {
        Files.deleteIfExists(new File(at, token).toPath());
        Files.deleteIfExists(new File(at, token + HEARD).toPath());
        Files.deleteIfExists(new File(at, token + HEARD + NEXT).toPath());
        Files.deleteIfExists(new File(at, token + NEWS).toPath());
        sweep();
        String[] left = at.list();
        if (left != null && Arrays.stream(left).noneMatch(name -> TOKEN.matcher(name).matches())) Files.deleteIfExists(new File(at, FRONT).toPath());
    }

    Heard heard(String token) {
        Properties kept = read(token + HEARD);
        return kept == null ? new Heard(null, null, 0) : new Heard(kept.getProperty("endpoint"), kept.getProperty("failed"), number(kept.getProperty("answers"), 0L));
    }

    void hear(String token, String endpoint, String failed) throws IOException {
        long before = heard(token).answers();
        Properties kept = new Properties();
        put(kept, "endpoint", endpoint);
        put(kept, "failed", failed);
        put(kept, "answers", Long.toString(before + 1));
        write(token + HEARD, kept);
        // Forgotten meanwhile. What the app writes is left alone: this runs in the other process.
        if (!new File(at, token).exists()) Files.deleteIfExists(new File(at, token + HEARD).toPath());
    }

    /** A push came that the person didn't see on the page it is for. An empty file says so: one process makes it, the other deletes it. */
    void arrived(String token) throws IOException {
        File file = new File(at, token + NEWS);
        file.createNewFile();
        // Forgotten meanwhile.
        if (!new File(at, token).exists()) Files.deleteIfExists(file.toPath());
    }

    /** Whether one came for the page at `origin` since `seen`. */
    boolean news(String origin) {
        Entry entry = of(origin);
        return entry != null && new File(at, entry.token() + NEWS).exists();
    }

    void seen(String origin) throws IOException {
        Entry entry = of(origin);
        if (entry != null) Files.deleteIfExists(new File(at, entry.token() + NEWS).toPath());
    }

    /** The server whose page the app shows, or showed last; kept only where there are pushes. */
    String front() {
        Properties kept = read(FRONT);
        return kept == null ? null : kept.getProperty("origin");
    }

    void front(String origin) throws IOException {
        if (!at.isDirectory() || origin.equals(front())) return;
        Properties kept = new Properties();
        put(kept, "origin", origin);
        write(FRONT, kept);
    }

    /** Deletes what a write of an entry left that was cut short: it holds the keys. Only the app writes those, one after the other. */
    private void sweep() throws IOException {
        String[] names = at.list();
        if (names == null) return;
        for (String name : names) {
            if (name.endsWith(NEXT) && TOKEN.matcher(name.substring(0, name.length() - NEXT.length())).matches()) Files.deleteIfExists(new File(at, name).toPath());
        }
    }

    /** `otherwise` where a damaged file has no number: an error here would end the app at each start. */
    private static Long number(String kept, Long otherwise) {
        try {
            return kept == null ? otherwise : Long.valueOf(kept);
        } catch (NumberFormatException e) {
            return otherwise;
        }
    }

    private static void put(Properties kept, String name, String value) {
        if (value != null) kept.setProperty(name, value);
    }

    /** What the file `name` holds, or null where there is none that can be read. */
    private Properties read(String name) {
        File file = new File(at, name);
        if (!file.isFile()) return null;
        Properties kept = new Properties();
        try (InputStream in = Files.newInputStream(file.toPath())) {
            kept.load(in);
            return kept;
        } catch (IOException | IllegalArgumentException e) {
            return null;
        }
    }

    /** Whole or not at all, as another process may read it, or this one or the phone may end. */
    private void write(String name, Properties kept) throws IOException {
        Files.createDirectories(at.toPath());
        File next = new File(at, name + NEXT);
        try {
            try (FileOutputStream out = new FileOutputStream(next)) {
                kept.store(out, null);
                out.getFD().sync();
            }
            Files.move(next.toPath(), new File(at, name).toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE);
        } finally {
            Files.deleteIfExists(next.toPath());
        }
    }
}
