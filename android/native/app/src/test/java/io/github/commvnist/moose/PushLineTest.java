package io.github.commvnist.moose;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;

/** The app's own line, over a server that is stood in for by a socket. */
public class PushLineTest {
    private static final String TOKEN = "ab".repeat(32);
    private static final String STREAM = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n:\n\n";
    private static final String DONE = "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n";

    /** One request the line made, answered by hand. */
    private record Asked(String text, Socket socket) {
        void say(String text) throws IOException {
            socket.getOutputStream().write(text.getBytes(StandardCharsets.ISO_8859_1));
            socket.getOutputStream().flush();
        }

        void end(String text) throws IOException {
            say(text);
            socket.close();
        }
    }

    private static final class Fake implements PushLine.Phone {
        /** Runs ahead of the real time, so that no test waits. */
        final AtomicLong ahead = new AtomicLong();
        final BlockingQueue<byte[]> pushes = new LinkedBlockingQueue<>();
        final AtomicBoolean ended = new AtomicBoolean();
        volatile boolean busy;
        volatile String door;
        volatile int patience = Integer.MAX_VALUE;
        volatile boolean network = true;
        final AtomicInteger silent = new AtomicInteger();

        @Override
        public long now() {
            return System.nanoTime() / 1_000_000 + ahead.get();
        }

        @Override
        public double chance() {
            return 0;
        }

        @Override
        public void busy(boolean now) {
            busy = now;
        }

        @Override
        public void push(byte[] body) {
            pushes.add(body);
        }

        @Override
        public void ended() {
            ended.set(true);
        }

        @Override
        public String door() {
            return door;
        }

        @Override
        public HttpURLConnection open(URL url, int readMs) throws IOException {
            HttpURLConnection connection = (HttpURLConnection) url.openConnection();
            connection.setReadTimeout(Math.min(readMs, patience));
            return connection;
        }

        @Override
        public boolean network() {
            return network;
        }

        @Override
        public void silent() {
            silent.incrementAndGet();
        }
    }

    private final Fake phone = new Fake();
    private final BlockingQueue<Asked> asked = new LinkedBlockingQueue<>();
    private ServerSocket server;
    private PushLine line;
    private Thread runs;

    @Before
    public void start() throws IOException {
        server = new ServerSocket(0, 50, InetAddress.getLoopbackAddress());
        Thread takes = new Thread(() -> {
            try {
                while (true) {
                    Socket socket = server.accept();
                    String request = request(socket.getInputStream());
                    // The line may be cut before it asked anything.
                    if (request != null) asked.add(new Asked(request, socket));
                }
            } catch (IOException e) {
                // Closed.
            }
        });
        takes.setDaemon(true);
        takes.start();
        line = new PushLine("http://127.0.0.1:" + server.getLocalPort(), TOKEN, phone);
        runs = new Thread(line);
        runs.setDaemon(true);
        runs.start();
    }

    @After
    public void stop() throws Exception {
        line.stop();
        server.close();
        runs.join(5_000);
        assertFalse("the line's thread goes on", runs.isAlive());
        assertFalse("the phone is kept awake", phone.busy);
    }

    private static String request(InputStream in) throws IOException {
        ByteArrayOutputStream read = new ByteArrayOutputStream();
        while (!read.toString(StandardCharsets.ISO_8859_1).endsWith("\r\n\r\n")) {
            int each = in.read();
            if (each < 0) return null;
            read.write(each);
        }
        String head = read.toString(StandardCharsets.ISO_8859_1);
        for (String each : head.split("\r\n")) {
            if (each.toLowerCase().startsWith("content-length: ")) {
                int length = Integer.parseInt(each.substring(16));
                for (int i = 0; i < length; i++) read.write(in.read());
            }
        }
        return read.toString(StandardCharsets.ISO_8859_1);
    }

    private Asked next() throws InterruptedException {
        Asked next = asked.poll(20, TimeUnit.SECONDS);
        assertTrue("the line asked nothing", next != null);
        return next;
    }

    /** As `next`, without the wait there may be before it. */
    private Asked soon() throws InterruptedException {
        for (int i = 0; i < 2_000; i++) {
            Asked next = asked.poll(10, TimeUnit.MILLISECONDS);
            if (next != null) return next;
            // Only while it waits: a look just as it asks cuts what is answered here.
            if (runs.getState() == Thread.State.TIMED_WAITING) line.look();
        }
        throw new AssertionError("the line asked nothing");
    }

    /** Until the line has taken in what it was answered, and waits to ask again. */
    private void rests() throws InterruptedException {
        for (int i = 0; i < 2_000; i++) {
            if (runs.getState() == Thread.State.TIMED_WAITING) return;
            Thread.sleep(5);
        }
        throw new AssertionError("the line doesn't wait");
    }

    private static String push(String id, String body) {
        return "id: " + id + "\ndata: " + Base64.getUrlEncoder().withoutPadding().encodeToString(body.getBytes(StandardCharsets.UTF_8)) + "\n\n";
    }

    private void gets(String body) throws InterruptedException {
        assertArrayEquals(body.getBytes(StandardCharsets.UTF_8), phone.pushes.poll(20, TimeUnit.SECONDS));
    }

    @Test
    public void takesInWhatComesAndSaysSo() throws Exception {
        phone.door = "__Host-way=abc";
        Asked open = next();
        assertTrue(open.text(), open.text().startsWith("GET /v1/push/listen?every=240 HTTP/1.1\r\n"));
        String head = open.text().toLowerCase();
        assertTrue(head, head.contains("\r\nauthorization: bearer " + TOKEN + "\r\n"));
        assertTrue(head, head.contains("\r\naccept-encoding: identity\r\n"));
        open.say(STREAM);
        open.say(push("one", "a"));
        gets("a");
        Asked said = next();
        assertTrue(said.text(), said.text().startsWith("POST /v1/push/heard HTTP/1.1\r\n"));
        assertTrue(said.text(), said.text().contains("__Host-way=abc"));
        assertTrue(said.text(), said.text().endsWith("{\"ids\":[\"one\"]}"));
        // Not heard there: it comes again, and is shown no second time.
        said.end("HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\n\r\n");
        open.socket().close();
        Asked again = soon();
        again.say(STREAM);
        again.say(push("one", "a") + push("two", "b"));
        Asked both = next();
        assertTrue(both.text(), both.text().endsWith("{\"ids\":[\"one\",\"two\"]}"));
        both.end(DONE);
        gets("b");
        assertNull(phone.pushes.poll(200, TimeUnit.MILLISECONDS));
    }

    @Test
    public void whatIsNoPushOrNoStreamIsPassedOver() throws Exception {
        for (String answer : new String[] {
            "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 5\r\n\r\nLogin",
            "HTTP/1.1 302 Found\r\nlocation: /elsewhere\r\ncontent-length: 0\r\n\r\n",
            "HTTP/1.1 401 Unauthorized\r\ncontent-length: 5\r\n\r\nLogin",
            "HTTP/1.1 401 Unauthorized\r\n\r\n",
            "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n",
            "HTTP/1.1 429 Too Many Requests\r\ncontent-length: 23\r\n\r\n{\"code\":\"RATE_LIMITED\"}",
            "HTTP/1.1 429 Too Many Requests\r\ncontent-length: 23\r\n\r\n{\"code\":\"RATE_LIMITED\"}",
            "HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\n\r\n",
            "nonsense\r\n\r\n",
            STREAM + "id: one\ndata: AAAA",
            STREAM + "data: AAAA\n\nid: \"\ndata: AAAA\n\nid: one\n\n",
            STREAM + "x".repeat(2_000),
        }) {
            Asked open = soon();
            assertTrue(open.text(), open.text().startsWith("GET /v1/push/listen"));
            open.end(answer);
        }
        Asked open = soon();
        open.say(STREAM + push("one", "a"));
        gets("a");
        next().end(DONE);
        assertFalse(phone.ended.get());
    }

    @Test
    public void endsWhereTheServerKnowsItNoMore() throws Exception {
        String body = "{\"code\":\"NOT_AUTHENTICATED\",\"message\":\"\"}";
        next().end("HTTP/1.1 401 Unauthorized\r\ncontent-length: " + body.length() + "\r\n\r\n" + body);
        runs.join(5_000);
        assertTrue(phone.ended.get());
    }

    @Test
    public void takenAwayThreeTimesWithinAnHourItIsGivenUp() throws Exception {
        next().end(STREAM + "event: replaced\n\n");
        // Taken in, before the hour is over.
        rests();
        phone.ahead.addAndGet(3600_000);
        for (int i = 0; i < 2; i++) soon().end(STREAM + "event: replaced\n\n");
        Asked open = soon();
        assertFalse(phone.ended.get());
        String body = "{\"code\":\"RATE_LIMITED\",\"message\":\"\"}";
        open.end("HTTP/1.1 429 Too Many Requests\r\nretry-after: 60\r\ncontent-length: " + body.length() + "\r\n\r\n" + body);
        runs.join(5_000);
        assertTrue(phone.ended.get());
    }

    @Test
    public void aLineThatWentSilentIsOpenedAgainAndAskedToSayMore() throws Exception {
        Asked open = next();
        open.say(STREAM);
        Thread.sleep(200);
        assertFalse(phone.busy);
        phone.ahead.addAndGet(480_000);
        line.look();
        assertNull("not silent for long enough", asked.poll(300, TimeUnit.MILLISECONDS));
        for (int every : new int[] { 120, 60, 60 }) {
            phone.ahead.addAndGet(600_000);
            line.look();
            open = next();
            assertTrue(open.text(), open.text().contains("?every=" + every + " "));
            open.say(STREAM);
            Thread.sleep(200);
        }
    }

    @Test
    public void inAnotherNetworkItIsOpenedAtOnce() throws Exception {
        next().say(STREAM);
        Thread.sleep(200);
        for (int i = 0; i < 3; i++) {
            line.anew();
            next().say(STREAM);
            Thread.sleep(100);
        }
        assertEquals(0, asked.size());
    }

    @Test
    public void waitsLongerEachTimeItCannotBeOpened() throws Exception {
        next().end("HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\n\r\n");
        // Half of 5 s, by the chance of 0 the phone gives here.
        long began = System.nanoTime();
        next().end("HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\n\r\n");
        long waited = (System.nanoTime() - began) / 1_000_000;
        assertTrue("waited " + waited + " ms", waited > 2_300 && waited < 4_500);
        assertNull(asked.poll(3_500, TimeUnit.MILLISECONDS));
        next();
    }

    @Test
    public void silentInTheMiddleItAsksToBeToldMoreOften() throws Exception {
        phone.patience = 1_200;
        // The first may have been opened before that.
        next().end(SHUT);
        soon().say(STREAM);
        rests();
        for (int every : new int[] { 120, 60, 60 }) {
            Asked open = soon();
            assertTrue(open.text(), open.text().contains("?every=" + every + " "));
            open.say(STREAM);
            rests();
        }
    }

    @Test
    public void whatCameTogetherIsNamedTogether() throws Exception {
        Asked open = next();
        StringBuilder all = new StringBuilder(STREAM);
        for (int i = 0; i < 150; i++) all.append(push("p" + i, "a"));
        open.say(all.toString());
        int named = 0;
        for (int posts = 0; named < 150; posts++) {
            assertTrue(posts + " posts", posts < 20);
            Asked said = next();
            int here = said.text().split("\"p", -1).length - 1;
            assertTrue(here + " at once", here > 0 && here <= 100);
            named += here;
            said.end(DONE);
        }
        assertEquals(150, phone.pushes.size());
    }

    @Test
    public void aServerThatSaysTooMuchIsLeftAlone() throws Exception {
        long rest = 5 * 60_000;
        for (int i = 0; i < 2; i++) {
            next().end(STREAM + "\n".repeat(2_000));
            rests();
            for (int look = 0; look < 30; look++) {
                Thread.sleep(10);
                line.look();
            }
            line.anew();
            assertNull("opened again", asked.poll(300, TimeUnit.MILLISECONDS));
            assertFalse(phone.busy);
            // Longer each time.
            phone.ahead.addAndGet(rest - 10_000);
            line.look();
            assertNull("opened too soon", asked.poll(300, TimeUnit.MILLISECONDS));
            phone.ahead.addAndGet(11_000);
            line.look();
            rest *= 2;
        }
        // It may say what notifications need again.
        Asked open = next();
        open.say(STREAM + push("one", "a"));
        gets("a");
        next().end(DONE);
    }

    @Test
    public void aServerSlowToHearIsLeftAloneToo() throws Exception {
        Asked open = next();
        open.say(STREAM + push("one", "a"));
        Asked said = next();
        // Two and a half minutes awake for one push.
        phone.ahead.addAndGet(150_000);
        said.end(DONE);
        open.say(push("two", "b"));
        next().end(DONE);
        phone.ahead.addAndGet(10);
        open.say(push("three", "c"));
        int answers = 0;
        for (Asked more; (more = asked.poll(500, TimeUnit.MILLISECONDS)) != null; ) {
            assertTrue("goes on answering", ++answers < 20);
            assertTrue("opened again", more.text().startsWith("POST"));
            phone.ahead.addAndGet(20_000);
            more.end(DONE);
            open.say(push("more" + phone.ahead.get(), "d"));
        }
        line.look();
        assertNull("opened again", asked.poll(300, TimeUnit.MILLISECONDS));
        assertFalse(phone.busy);
    }

    private static final String SHUT = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n";

    /** Tries for `minutes`, a quarter of an hour apart. */
    private void shutFor(int minutes) throws Exception {
        for (int i = 0; i < minutes / 15; i++) {
            soon().end(SHUT);
            rests();
            phone.ahead.addAndGet(15 * 60_000);
        }
    }

    @Test
    public void aDoorThatStaysShutIsSaidOnce() throws Exception {
        shutFor(165);
        assertEquals(0, phone.silent.get());
        shutFor(120);
        assertEquals(1, phone.silent.get());
        // Opened, and shut again: told once more after as long.
        soon().end(STREAM);
        shutFor(165);
        assertEquals(1, phone.silent.get());
        shutFor(60);
        assertEquals(2, phone.silent.get());
    }

    @Test
    public void onlyTimeWithANetworkCounts() throws Exception {
        shutFor(120);
        phone.network = false;
        shutFor(600);
        assertEquals("told without a network", 0, phone.silent.get());
        phone.network = true;
        shutFor(45);
        assertEquals("time without a network counted", 0, phone.silent.get());
        shutFor(60);
        assertEquals(1, phone.silent.get());
    }
}
