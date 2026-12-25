package io.github.commvnist.moose;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.Base64;
import java.util.Deque;
import java.util.Iterator;
import java.util.LinkedHashSet;
import java.util.Set;
import java.util.regex.Pattern;

/**
 * The app's own line to one server: a request that is answered with a push
 * each time there is one, and with an empty line every few minutes
 * (crates/server/src/push_line.rs). It is opened again whenever it ends, until
 * the server says that this phone gets no pushes there any more.
 *
 * Its token does nothing but this. Whoever stole it could take the line from
 * the phone again and again, so one that is taken away three times within an
 * hour is given up, and the page gets another with the account's sign-in.
 */
final class PushLine implements Runnable {
    static final String SCHEME = "moose-line:";

    /** The seconds between two empty lines: fewer once a line went silent, as something on the way may forget it sooner. */
    static final int EVERY = 240;
    static final int EVERY_LEAST = 60;
    private static final int TIMEOUT_MS = 20_000;
    private static final long FIRST_WAIT_MS = 5_000;
    private static final long LONGEST_WAIT_MS = 5 * 60_000;
    private static final long HOUR_MS = 3600_000;
    /** A line that stood this long wasn't refused: the next one is tried soon. */
    private static final long STOOD_MS = 60_000;
    private static final int TAKEN_MOST = 3;
    private static final int LONGEST_LINE = 1_000;
    private static final int LONGEST_ANSWER = 4_096;
    private static final int KNOWN_MOST = 200;
    /** What the server's own refusals say. */
    private static final Pattern NOT_KNOWN = Pattern.compile("\"code\"\\s*:\\s*\"NOT_AUTHENTICATED\"");
    private static final Pattern LIMITED = Pattern.compile("\"code\"\\s*:\\s*\"RATE_LIMITED\"");
    private static final Pattern ID = Pattern.compile("[A-Za-z0-9_-]{1,64}");

    /** What the line needs of the phone. */
    interface Phone {
        /** Milliseconds that go on while the phone sleeps. */
        long now();
        /** A part of 1 by chance. */
        double chance();
        /** Keeps the phone awake for what is done now, a moment at most, or no longer. */
        void busy(boolean busy);
        /** A push of this server's, as it was encrypted. */
        void push(byte[] body);
        /** The token is worth nothing any more. */
        void ended();
        /** The door of a server that shows itself to nobody else, or null. */
        String door();
        HttpURLConnection open(URL url) throws IOException;
    }

    private enum End { AGAIN, TAKEN, GONE }

    private final String origin;
    private final String token;
    private final Phone phone;
    private final Set<String> known = new LinkedHashSet<>();
    private final Deque<Long> taken = new ArrayDeque<>();
    private int every = EVERY;

    // Below: shared with the threads that look at it, under the lock of this.
    private HttpURLConnection open;
    private boolean listens;
    /** When it last said anything, or was begun. */
    private long heard;
    private boolean stopped;
    private boolean poked;

    PushLine(String origin, String token, Phone phone) {
        this.origin = origin;
        this.token = token;
        this.phone = phone;
    }

    /** Ends it for good. */
    void stop() {
        synchronized (this) {
            stopped = true;
            notifyAll();
        }
        cut();
    }

    /** The phone is in another network, or may be: what goes over the last one is of no use. */
    void anew() {
        synchronized (this) {
            poked = true;
            notifyAll();
        }
        cut();
    }

    /** Opens the line again if it went silent, or waits to be opened: the phone may have slept over both. */
    void look() {
        synchronized (this) {
            if (open != null && phone.now() - heard <= (listens ? silent() : 2 * TIMEOUT_MS)) return;
            if (listens) every = Math.max(EVERY_LEAST, every / 2);
        }
        anew();
    }

    private long silent() {
        return (2L * every + 30) * 1000;
    }

    private void cut() {
        HttpURLConnection now;
        synchronized (this) {
            now = open;
        }
        // Closes its socket, which ends a read of it.
        if (now != null) now.disconnect();
    }

    @Override
    public void run() {
        long wait = FIRST_WAIT_MS;
        while (true) {
            synchronized (this) {
                if (stopped) return;
                poked = false;
            }
            long began = phone.now();
            End end = listen();
            synchronized (this) {
                if (stopped) return;
            }
            if (end == End.TAKEN && takenTooOften()) end = End.GONE;
            if (end == End.GONE) {
                phone.ended();
                return;
            }
            if (phone.now() - began > STOOD_MS) wait = FIRST_WAIT_MS;
            if (await((long) (wait * (0.5 + phone.chance() / 2)))) wait = FIRST_WAIT_MS;
            else wait = Math.min(LONGEST_WAIT_MS, wait * 2);
        }
    }

    private boolean takenTooOften() {
        long now = phone.now();
        taken.add(now);
        while (now - taken.peek() > HOUR_MS) taken.remove();
        return taken.size() >= TAKEN_MOST;
    }

    /** Whether something said not to wait any longer. */
    private synchronized boolean await(long ms) {
        long until = phone.now() + ms;
        try {
            while (!stopped && !poked && phone.now() < until) wait(Math.max(1, until - phone.now()));
        } catch (InterruptedException e) {
            stopped = true;
        }
        return poked;
    }

    /** One line, from its opening to its end. */
    private End listen() {
        phone.busy(true);
        HttpURLConnection connection = null;
        try {
            connection = connect("/v1/push/listen?every=" + every);
            connection.setReadTimeout((int) silent());
            synchronized (this) {
                if (stopped || poked) return End.AGAIN;
                open = connection;
                heard = phone.now();
            }
            connection.connect();
            synchronized (this) {
                // Cut before there was anything to cut.
                if (stopped || poked) return End.AGAIN;
            }
            int status = connection.getResponseCode();
            if (status != 200) return refused(status, connection);
            if (connection.getContentType() == null || !connection.getContentType().startsWith("text/event-stream")) return End.AGAIN;
            synchronized (this) {
                listens = true;
                heard = phone.now();
            }
            return read(connection.getInputStream());
        } catch (IOException | RuntimeException e) {
            // Any of the platform's own: a line that can't be read is over.
            return End.AGAIN;
        } finally {
            synchronized (this) {
                open = null;
                listens = false;
            }
            if (connection != null) connection.disconnect();
            phone.busy(false);
        }
    }

    private HttpURLConnection connect(String path) throws IOException {
        HttpURLConnection connection = phone.open(new URL(origin + path));
        connection.setInstanceFollowRedirects(false);
        connection.setUseCaches(false);
        connection.setConnectTimeout(TIMEOUT_MS);
        connection.setReadTimeout(TIMEOUT_MS);
        connection.setRequestProperty("Authorization", "Bearer " + token);
        // Packed, small pieces could be held back until there are more.
        connection.setRequestProperty("Accept-Encoding", "identity");
        connection.setRequestProperty("User-Agent", "Moose");
        String door = phone.door();
        if (door != null) connection.setRequestProperty("Cookie", door);
        return connection;
    }

    /** Only the server's own words end the line: a network's own page, or a server on its way up, may answer anything. */
    private End refused(int status, HttpURLConnection connection) throws IOException {
        if (status != 401 && status != 429) return End.AGAIN;
        InputStream body = connection.getErrorStream();
        if (body == null) return End.AGAIN;
        ByteArrayOutputStream read = new ByteArrayOutputStream();
        for (int each; read.size() < LONGEST_ANSWER && (each = body.read()) >= 0; ) read.write(each);
        String said = new String(read.toByteArray(), StandardCharsets.UTF_8);
        if (status == 401) return NOT_KNOWN.matcher(said).find() ? End.GONE : End.AGAIN;
        // Opened too often, by this phone or by whoever takes the line from
        // it. A server that is only busy names no time.
        return connection.getHeaderField("Retry-After") != null && LIMITED.matcher(said).find() ? End.TAKEN : End.AGAIN;
    }

    private End read(InputStream in) throws IOException {
        String id = null, data = null, event = null;
        while (true) {
            phone.busy(false);
            String line = line(in);
            phone.busy(true);
            if (line == null) return End.AGAIN;
            synchronized (this) {
                heard = phone.now();
            }
            if (line.startsWith("id: ")) {
                id = line.substring(4);
            } else if (line.startsWith("data: ")) {
                data = line.substring(6);
            } else if (line.startsWith("event: ")) {
                event = line.substring(7);
            } else if (line.isEmpty()) {
                if ("replaced".equals(event)) return End.TAKEN;
                if (id != null && data != null && ID.matcher(id).matches()) take(id, data);
                id = data = event = null;
            }
        }
    }

    /** The next line without its end, or null at the end of it all. */
    private static String line(InputStream in) throws IOException {
        StringBuilder line = new StringBuilder();
        while (true) {
            int each = in.read();
            if (each < 0) return null;
            if (each == '\n') return line.toString();
            if (line.length() == LONGEST_LINE) throw new IOException("a line without an end");
            line.append((char) each);
        }
    }

    private void take(String id, String data) {
        if (known.add(id)) {
            if (known.size() > KNOWN_MOST) {
                Iterator<String> oldest = known.iterator();
                oldest.next();
                oldest.remove();
            }
            byte[] body;
            try {
                body = Base64.getUrlDecoder().decode(data);
            } catch (IllegalArgumentException e) {
                return;
            }
            phone.push(body);
        }
        // Where this fails it comes again with the next line, and is known then.
        HttpURLConnection connection = null;
        try {
            connection = connect("/v1/push/heard");
            connection.setRequestMethod("POST");
            connection.setDoOutput(true);
            connection.setRequestProperty("Content-Type", "application/json");
            try (OutputStream out = connection.getOutputStream()) {
                out.write(("{\"ids\":[\"" + id + "\"]}").getBytes(StandardCharsets.UTF_8));
            }
            connection.getResponseCode();
        } catch (IOException | RuntimeException e) {
            // As above.
        } finally {
            if (connection != null) connection.disconnect();
        }
    }
}
