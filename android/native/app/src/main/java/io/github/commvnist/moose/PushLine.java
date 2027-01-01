package io.github.commvnist.moose;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.SocketTimeoutException;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Deque;
import java.util.Iterator;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import java.util.regex.Pattern;

/**
 * The app's own line to one server: a request that is answered with a push
 * each time there is one, and with an empty line every few minutes
 * (crates/server/src/notify/push_line.rs). It is opened again whenever it ends, until
 * the server says that this phone gets no pushes there any more.
 *
 * Its token does nothing but this. Whoever stole it could take the line from
 * the phone again and again, so one that is taken away three times within an
 * hour is given up, and the page gets another with the account's sign-in.
 *
 * Each thing the server says wakes the phone for a moment. One that says more
 * than notifications need is left alone for a while, longer each time.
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
    /** Pushes named at once as heard: the most the server takes. */
    private static final int HEARD_MOST = 100;
    /** What the server may say: 30 pushes a minute, of three lines each, and 500 that waited. */
    private static final double LINES_PER_MS = 90 / 60_000.0;
    private static final double LINES_MOST = 1_500;
    /** How long a server that says more is left alone at first, and at most. */
    private static final long REST_MS = 5 * 60_000;
    private static final int REST_DOUBLED_MOST = 4;
    /** How long the server may take to hear that, from one piece of its answer to the next. */
    private static final int SAYING_MS = 10_000;
    /** What each millisecond costs of that which the phone stays awake to say what it has. */
    private static final double LINES_PER_MS_AWAKE = 10 / 1000.0;
    /** Once no line opened for so long with a network, the person is told. */
    private static final long SHUT_MS = 3 * HOUR_MS;
    /** What counts at most from one try to the next, as the network may have been gone between them. */
    private static final long SHUT_STEP_MS = 30 * 60_000;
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
        /** A connection that waits `readMs` at most for more to read. */
        HttpURLConnection open(URL url, int readMs) throws IOException;
        /** Whether the phone is in any network. */
        boolean network();
        /** No line has opened for hours, and perhaps none will until the app is opened. */
        void silent();
    }

    private enum End { AGAIN, TAKEN, GONE, TOO_MUCH }

    private final String origin;
    private final String token;
    private final Phone phone;
    private final Set<String> known = new LinkedHashSet<>();
    private final Deque<Long> taken = new ArrayDeque<>();
    private int every = EVERY;
    private double mayLines = LINES_MOST;
    private long lastLine;
    /** For how long no line opened though there was a network, and when that was last seen, or -1. */
    private long shutFor;
    private long shutAt = -1;
    private boolean saidShut;

    // Below: shared with the threads that look at it, under the lock of this.
    private HttpURLConnection open;
    /** The one that says what the phone has. */
    private HttpURLConnection saying;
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
        HttpURLConnection[] over;
        synchronized (this) {
            stopped = true;
            over = wake();
        }
        cut(over);
    }

    /** The phone is in another network, or may be: what goes over the last one is of no use. */
    void anew() {
        HttpURLConnection[] over;
        synchronized (this) {
            poked = true;
            over = wake();
        }
        cut(over);
    }

    /** Opens the line again if it went silent, or waits to be opened: the phone may have slept over both. */
    void look() {
        HttpURLConnection[] over;
        synchronized (this) {
            if (open != null && phone.now() - heard <= (listens ? silent() : 2 * TIMEOUT_MS)) return;
            if (listens) every = Math.max(EVERY_LEAST, every / 2);
            poked = true;
            over = wake();
        }
        cut(over);
    }

    private long silent() {
        return (2L * every + 30) * 1000;
    }

    /** Wakes the line, under the lock of this, and names what is over: what it opens once awake is not. */
    private HttpURLConnection[] wake() {
        notifyAll();
        return new HttpURLConnection[] { open, saying };
    }

    private static void cut(HttpURLConnection[] over) {
        // Closes its socket, which ends a read of it.
        for (HttpURLConnection each : over) if (each != null) each.disconnect();
    }

    @Override
    public void run() {
        long wait = FIRST_WAIT_MS;
        int rests = 0;
        lastLine = phone.now();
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
            if (end == End.TOO_MUCH) {
                rest(REST_MS << Math.min(rests++, REST_DOUBLED_MOST));
                continue;
            }
            if (phone.now() - began > HOUR_MS) rests = 0;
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

    /** No line opened. Says once that none does: an old door, say, that the server forgot, which only the page can renew. */
    private void shut() {
        if (!phone.network()) {
            shutAt = -1;
            return;
        }
        long now = phone.now();
        if (shutAt >= 0) shutFor += Math.min(now - shutAt, SHUT_STEP_MS);
        shutAt = now;
        if (shutFor > SHUT_MS && !saidShut) {
            saidShut = true;
            phone.silent();
        }
    }

    /** Waits, whatever else happens but the end. */
    private synchronized void rest(long ms) {
        long until = phone.now() + ms;
        try {
            while (!stopped && phone.now() < until) wait(Math.max(1, until - phone.now()));
        } catch (InterruptedException e) {
            stopped = true;
        }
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
        boolean opened = false;
        try {
            connection = connect("/v1/push/listen?every=" + every, (int) silent());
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
            opened = true;
            return read(connection.getInputStream());
        } catch (SocketTimeoutException e) {
            // It went silent, as look() finds it where the phone slept.
            synchronized (this) {
                if (opened) every = Math.max(EVERY_LEAST, every / 2);
            }
            return End.AGAIN;
        } catch (IOException | RuntimeException e) {
            // Any of the platform's own: a line that can't be read is over.
            return End.AGAIN;
        } finally {
            synchronized (this) {
                open = null;
                listens = false;
            }
            if (opened) {
                shutFor = 0;
                shutAt = -1;
                saidShut = false;
            } else {
                shut();
            }
            if (connection != null) connection.disconnect();
            phone.busy(false);
        }
    }

    private HttpURLConnection connect(String path, int readMs) throws IOException {
        HttpURLConnection connection = phone.open(new URL(origin + path), readMs);
        connection.setInstanceFollowRedirects(false);
        connection.setUseCaches(false);
        connection.setConnectTimeout(TIMEOUT_MS);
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
        List<String> got = new ArrayList<>();
        while (true) {
            // Together those that came together.
            if (got.size() == HEARD_MOST || (!got.isEmpty() && in.available() == 0)) heard(got);
            phone.busy(false);
            String line = line(in);
            phone.busy(true);
            if (line == null || !mayLine()) {
                heard(got);
                return line == null ? End.AGAIN : End.TOO_MUCH;
            }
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
                if (id != null && data != null && ID.matcher(id).matches() && take(id, data)) got.add(id);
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

    private boolean mayLine() {
        long now = phone.now();
        mayLines = Math.min(LINES_MOST, mayLines + (now - lastLine) * LINES_PER_MS) - 1;
        lastLine = now;
        return mayLines >= 0;
    }

    /** Whether this was a push, also one that came before. */
    private boolean take(String id, String data) {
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
                return false;
            }
            phone.push(body);
        }
        return true;
    }

    /** Tells the server which pushes the phone has. */
    private void heard(List<String> ids) {
        if (ids.isEmpty()) return;
        // Where this fails it comes again with the next line, and is known then.
        HttpURLConnection connection = null;
        long from = phone.now();
        try {
            connection = connect("/v1/push/heard", SAYING_MS);
            synchronized (this) {
                if (stopped || poked) return;
                saying = connection;
            }
            connection.setRequestMethod("POST");
            connection.setDoOutput(true);
            connection.setRequestProperty("Content-Type", "application/json");
            try (OutputStream out = connection.getOutputStream()) {
                out.write(("{\"ids\":[\"" + String.join("\",\"", ids) + "\"]}").getBytes(StandardCharsets.UTF_8));
            }
            connection.getResponseCode();
        } catch (IOException | RuntimeException e) {
            // As above.
        } finally {
            synchronized (this) {
                saying = null;
            }
            if (connection != null) connection.disconnect();
            ids.clear();
            // The phone was awake for it: a server that takes its time is one that says too much.
            mayLines -= (phone.now() - from) * LINES_PER_MS_AWAKE;
        }
    }
}
