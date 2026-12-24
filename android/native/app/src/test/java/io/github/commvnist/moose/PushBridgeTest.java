package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Base64;
import java.util.List;
import java.util.Map;
import java.util.Queue;
import java.util.Set;
import java.util.function.Consumer;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

/** The page's calls for notifications, over a phone that is stood in for. */
public class PushBridgeTest {
    private static final String ORIGIN = "https://chat.example";
    private static final String VAPID = "B".repeat(87);
    private static final String AT = "https://push.example/up";

    @Rule
    public final TemporaryFolder folder = new TemporaryFolder();
    private final Queue<Runnable> work = new ArrayDeque<>();
    private PushBook book;
    private PushBridge bridge;
    private Fake phone;

    private final class Fake implements PushBridge.Phone {
        List<String> there = List.of("ntfy");
        boolean allowed = true;
        /** What the distributor says to a registration; null: nothing. */
        PushBook.Heard says = new PushBook.Heard(AT, null);
        String chosen = "sunup";
        final List<String> did = new ArrayList<>();

        @Override
        public List<String> distributors() {
            return there;
        }

        @Override
        public String label(String distributor) {
            return "\"" + distributor + "\"";
        }

        @Override
        public void choose(List<String> distributors, Consumer<String> to) {
            did.add("choose " + distributors);
            to.accept(chosen);
        }

        @Override
        public void register(PushBook.Entry entry, boolean raise) {
            did.add((raise ? "raise and register " : "register ") + entry.distributor());
            if (says == null) return;
            try {
                book.hear(entry.token(), says);
            } catch (IOException e) {
                throw new AssertionError(e);
            }
        }

        @Override
        public void unregister(PushBook.Entry entry) {
            did.add("unregister " + entry.distributor());
        }

        @Override
        public boolean allowed() {
            return allowed;
        }

        @Override
        public boolean asks() {
            return true;
        }

        @Override
        public void ask(Consumer<Boolean> asked) {
            did.add("ask");
            asked.accept(false);
        }

        @Override
        public void show(String origin, String place, boolean conversation, String title, String body) {
            did.add(String.join("|", origin, place, "" + conversation, title, body));
        }

        @Override
        public void close(String origin, String place) {
            did.add("close " + place);
        }

        @Override
        public void clear(String origin) {
            did.add("clear");
        }

        @Override
        public void settings() {
            did.add("settings");
        }
    }

    @Before
    public void start() {
        book = new PushBook(new File(folder.getRoot(), "push"));
        phone = new Fake();
        bridge = new PushBridge(book, phone, Set.of(ORIGIN));
    }

    private String say(String call, String... with) {
        return sayFrom(ORIGIN, call, with);
    }

    private String sayFrom(String origin, String call, String... with) {
        StringBuilder text = new StringBuilder("1 " + call);
        for (String each : with) text.append(' ').append(Base64.getEncoder().encodeToString(each.getBytes(StandardCharsets.UTF_8)));
        List<String> answers = new ArrayList<>();
        bridge.answer(work::add, origin, text.toString(), answers::add);
        while (!work.isEmpty()) work.remove().run();
        assertEquals(1, answers.size());
        return answers.get(0);
    }

    @Test
    public void registersWithTheOneAppThereIs() throws Exception {
        String answer = say("register", VAPID, "0");
        PushBook.Entry entry = book.of(ORIGIN);
        assertEquals("{\"id\":\"1\",\"endpoint\":\"" + AT + "\",\"p256dh\":\"" + entry.keys().p256dh() + "\",\"auth\":\"" + entry.keys().auth()
                + "\",\"by\":\"\\u0022ntfy\\u0022\"}", answer);
        assertEquals(AT, entry.given());
        assertTrue(entry.token().matches("[0-9a-f]{64}"));
        // Again, as at each start: the same token and keys.
        assertEquals(answer, say("register", VAPID, "0"));
        assertEquals(entry, book.of(ORIGIN));
        assertEquals("{\"id\":\"1\",\"allowed\":\"yes\",\"endpoint\":\"" + AT + "\",\"by\":\"\\u0022ntfy\\u0022\"}", say("state"));
    }

    @Test
    public void asksWhichOnlyWhenThePersonTurnsItOn() {
        phone.there = List.of("ntfy", "sunup");
        assertEquals("{\"id\":\"1\",\"error\":\"choose\"}", say("register", VAPID, "0"));
        assertTrue(phone.did.isEmpty());
        say("register", VAPID, "1");
        assertEquals("sunup", book.of(ORIGIN).distributor());
        say("register", VAPID, "0");
        assertEquals(List.of("choose [ntfy, sunup]", "raise and register sunup", "register sunup"), phone.did);
        say("off");
        phone.chosen = null;
        assertEquals("{\"id\":\"1\",\"error\":\"choose\"}", say("register", VAPID, "1"));
        assertNull(book.of(ORIGIN));
    }

    @Test
    public void bringsTheAppUpForItsFirstRegistrationAndNotAgainByItself() throws IOException {
        phone.says = null;
        // The page asks again when it is back in sight, which this brings about.
        say("register", VAPID, "0");
        say("register", VAPID, "0");
        phone.says = new PushBook.Heard(null, "failed");
        say("register", VAPID, "0");
        say("register", VAPID, "0");
        assertEquals(List.of("raise and register ntfy", "register ntfy", "register ntfy", "unregister ntfy", "register ntfy"), phone.did);
        // The person turns it on again, or installed the app anew.
        phone.did.clear();
        phone.says = new PushBook.Heard(AT, null);
        say("off");
        say("register", VAPID, "1");
        say("register", VAPID, "1");
        assertEquals(List.of("unregister ntfy", "clear", "raise and register ntfy", "register ntfy"), phone.did);
        phone.there = List.of();
        say("register", VAPID, "0");
        phone.there = List.of("ntfy");
        phone.did.clear();
        say("register", VAPID, "0");
        assertEquals(List.of("raise and register ntfy"), phone.did);
        // It gives another address once it was installed anew unnoticed.
        phone.did.clear();
        String token = book.of(ORIGIN).token();
        book.hear(token, new PushBook.Heard("https://push.example/other", null));
        say("register", VAPID, "0");
        say("register", VAPID, "0");
        assertEquals(List.of("unregister ntfy", "raise and register ntfy", "register ntfy"), phone.did);
        assertNotEquals(token, book.of(ORIGIN).token());
    }

    @Test
    public void saysWhyThereIsNoAddress() {
        phone.there = List.of();
        assertEquals("{\"id\":\"1\",\"error\":\"none\"}", say("register", VAPID, "1"));
        phone.there = List.of("ntfy");
        phone.says = null;
        assertEquals("{\"id\":\"1\",\"error\":\"failed\",\"by\":\"\\u0022ntfy\\u0022\"}", say("register", VAPID, "1"));
        phone.says = new PushBook.Heard(null, "action");
        assertEquals("{\"id\":\"1\",\"error\":\"action\",\"by\":\"\\u0022ntfy\\u0022\"}", say("register", VAPID, "1"));
        assertEquals("{\"id\":\"1\",\"error\":\"refused\"}", say("register", "short", "1"));
    }

    @Test
    public void takesANewTokenOnceTheOldOneEnded() throws Exception {
        say("register", VAPID, "1");
        String first = book.of(ORIGIN).token();
        book.hear(first, new PushBook.Heard(null, "gone"));
        say("register", VAPID, "0");
        String second = book.of(ORIGIN).token();
        assertNotEquals(first, second);
        // The home's own key changed.
        say("register", "C".repeat(87), "0");
        assertNotEquals(second, book.of(ORIGIN).token());
        assertNull(book.find(first));
        assertNull(book.find(second));
        // The app that was chosen is gone, and another one is there.
        phone.there = List.of("sunup");
        say("register", VAPID, "0");
        assertEquals("sunup", book.of(ORIGIN).distributor());
    }

    @Test
    public void namesAreKeptWholeAndOnlyWhilePushesCome() throws Exception {
        String[] names = { "id1", "Büro", "chat.example", "0", "", "id2", "", "k", "1", "0" };
        say("names", names);
        assertNull(book.of(ORIGIN));
        say("register", VAPID, "0");
        say("names", names);
        assertEquals(Map.of("id1", new PushBook.Place("Büro", "chat.example", false, null), "id2", new PushBook.Place(null, "k", true, 0L)), book.of(ORIGIN).places());
        // Locked, with message text off: no name stays.
        say("names", "id1", "", "chat.example", "0", "");
        for (File each : new File(folder.getRoot(), "push").listFiles()) assertTrue(!new String(Files.readAllBytes(each.toPath()), StandardCharsets.ISO_8859_1).contains("B\\u00FC"));
        assertEquals("{\"id\":\"1\",\"error\":\"failed\"}", say("names", "id1", "a"));
        assertEquals(1, book.of(ORIGIN).places().size());
        say("names");
        assertTrue(book.of(ORIGIN).places().isEmpty());
        say("off");
        assertNull(book.of(ORIGIN));
        assertEquals(List.of("raise and register ntfy", "unregister ntfy", "clear"), phone.did);
    }

    @Test
    public void eachServersPageHasItsOwn() {
        say("register", VAPID, "0");
        sayFrom("https://b.example", "register", VAPID, "0");
        assertNotEquals(book.of(ORIGIN).token(), book.of("https://b.example").token());
        sayFrom("https://b.example", "off");
        assertNull(book.of("https://b.example"));
        assertEquals(ORIGIN, book.of(ORIGIN).origin());
        assertEquals("https://b.example", book.front());
        say("off");
        assertEquals(0, new File(folder.getRoot(), "push").list().length);
    }

    @Test
    public void tellsWhetherAndroidAllowsIt() {
        assertEquals("{\"id\":\"1\",\"allowed\":\"yes\",\"endpoint\":null,\"by\":null}", say("allow"));
        phone.allowed = false;
        assertEquals("{\"id\":\"1\",\"allowed\":\"ask\",\"endpoint\":null,\"by\":null}", say("state"));
        // Android answered for the person.
        assertEquals("{\"id\":\"1\",\"allowed\":\"no\",\"endpoint\":null,\"by\":null}", say("allow"));
        assertEquals(List.of("ask"), phone.did);
    }

    @Test
    public void showsThePagesOwnAndRefusesTheRest() {
        assertEquals("{\"id\":\"1\",\"ok\":true}", say("show", "k", "1", "Ada", "a \"b\"\nc"));
        say("close", "k");
        assertEquals(List.of(ORIGIN + "|k|true|Ada|a \"b\"\nc", "close k"), phone.did);
        assertEquals("{\"id\":\"1\",\"error\":\"refused\"}", say("show", "k"));
        assertEquals("{\"id\":\"1\",\"error\":\"refused\"}", say("else"));
        List<String> answers = new ArrayList<>();
        bridge.answer(work::add, ORIGIN, "1 show !!! a", answers::add);
        assertEquals(List.of("{\"id\":\"1\",\"error\":\"failed\"}"), answers);
        bridge.answer(work::add, ORIGIN, "\"} state", answers::add);
        bridge.answer(work::add, ORIGIN, "state", answers::add);
        assertEquals(1, answers.size());
    }
}
