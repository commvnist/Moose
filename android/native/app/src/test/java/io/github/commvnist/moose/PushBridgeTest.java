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
        long installed = 1;
        boolean allowed = true;
        /** What the distributor says to a registration: an address and a failure; null: nothing. */
        String[] says = { AT, null };
        /** What it says only once `later` runs, as it is another app. */
        boolean late;
        Runnable later = () -> {};
        String chosen = "sunup";
        String door;
        boolean awake;
        final List<String> did = new ArrayList<>();

        @Override
        public List<String> distributors() {
            return there;
        }

        @Override
        public long installed(String distributor) {
            return there.contains(distributor) ? installed : 0;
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
        public void raise(String distributor, Runnable up) {
            did.add("raise " + distributor);
            if (late) later = up;
            else up.run();
        }

        @Override
        public void register(PushBook.Entry entry) {
            did.add("register " + entry.distributor());
            String[] said = says;
            if (said == null) return;
            Runnable answer = () -> {
                try {
                    book.hear(entry.token(), said[0], said[1]);
                } catch (IOException e) {
                    throw new AssertionError(e);
                }
            };
            if (late) later = answer;
            else answer.run();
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
        public void opened(String origin) {
            did.add("opened " + origin);
        }

        @Override
        public void settings() {
            did.add("settings");
        }

        @Override
        public String own() {
            return "moose";
        }

        @Override
        public void lines() {
            did.add("lines " + book.listening().size());
        }

        @Override
        public String door(String origin) {
            return door;
        }

        @Override
        public boolean awake() {
            return awake;
        }

        @Override
        public void keepAwake(Runnable asked) {
            did.add("battery");
            awake = true;
            asked.run();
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
        String answer = say("register", VAPID, "0", "other");
        PushBook.Entry entry = book.of(ORIGIN);
        assertEquals("{\"id\":\"1\",\"endpoint\":\"" + AT + "\",\"p256dh\":\"" + entry.keys().p256dh() + "\",\"auth\":\"" + entry.keys().auth()
                + "\",\"by\":\"\\u0022ntfy\\u0022\"}", answer);
        assertEquals(AT, entry.given());
        assertTrue(entry.token().matches("[0-9a-f]{64}"));
        // Again, as at each start: the same token and keys.
        assertEquals(answer, say("register", VAPID, "0", "other"));
        assertEquals(entry, book.of(ORIGIN));
        assertEquals("{\"id\":\"1\",\"allowed\":\"yes\",\"endpoint\":\"" + AT + "\",\"by\":\"\\u0022ntfy\\u0022\",\"waits\":false,\"own\":false,\"others\":true,\"awake\":false}", say("state"));
    }

    @Test
    public void theAppsOwnLineOpensOnceTheHomeHasItsToken() throws Exception {
        phone.door = "__Host-way=abc";
        String answer = say("register", VAPID, "0", "");
        PushBook.Entry entry = book.of(ORIGIN);
        assertEquals("{\"id\":\"1\",\"endpoint\":\"moose-line:" + entry.token() + "\",\"p256dh\":\"" + entry.keys().p256dh() + "\",\"auth\":\"" + entry.keys().auth()
                + "\",\"by\":\"\\u0022moose\\u0022\"}", answer);
        assertEquals(List.of(), phone.did);
        assertEquals(List.of(), book.listening());
        assertEquals("__Host-way=abc", entry.door());
        say("listens");
        assertEquals(List.of("lines 1"), phone.did);
        // Again, as at each start: the same token and keys.
        assertEquals(answer, say("register", VAPID, "0", ""));
        assertTrue(say("state").contains("\"own\":true"));
        // The server ended it, or somebody took it: another token, and the old one is forgotten.
        book.hear(entry.token(), null, "gone");
        assertEquals(List.of(), book.listening());
        assertTrue(say("state").contains("\"endpoint\":null"));
        say("register", VAPID, "0", "");
        assertNotEquals(entry.token(), book.of(ORIGIN).token());
        assertNull(book.find(entry.token()));
        say("off");
        assertNull(book.of(ORIGIN));
        assertEquals("lines 0", phone.did.get(phone.did.size() - 2));
    }

    @Test
    public void whoHasAnotherAppForItKeepsThatUntilTheyChoose() {
        say("register", VAPID, "0", "other");
        say("register", VAPID, "0", "");
        assertEquals("ntfy", book.of(ORIGIN).distributor());
        // Also after a move.
        say("off");
        sayFrom("https://b.example", "register", VAPID, "0", "");
        assertEquals("ntfy", book.of("https://b.example").distributor());
        sayFrom("https://b.example", "register", VAPID, "0", "own");
        assertEquals("moose", book.of("https://b.example").distributor());
        assertTrue(phone.did.contains("unregister ntfy"));
        sayFrom("https://b.example", "register", VAPID, "0", "other");
        assertEquals("ntfy", book.of("https://b.example").distributor());
        // Taken off the phone, the app's own line takes its place.
        phone.there = List.of();
        sayFrom("https://b.example", "register", VAPID, "0", "");
        assertEquals("moose", book.of("https://b.example").distributor());
    }

    @Test
    public void aServersNewDoorIsKept() {
        say("register", VAPID, "0", "");
        phone.door = "__Host-way=new";
        bridge.front(ORIGIN);
        long until = System.nanoTime() + 5_000_000_000L;
        while (!"__Host-way=new".equals(book.of(ORIGIN).door()) && System.nanoTime() < until) Thread.onSpinWait();
        assertEquals("__Host-way=new", book.of(ORIGIN).door());
    }

    @Test
    public void asksWhichOnlyWhenThePersonTurnsItOn() {
        phone.there = List.of("ntfy", "sunup");
        assertEquals("{\"id\":\"1\",\"error\":\"choose\"}", say("register", VAPID, "0", "other"));
        assertTrue(phone.did.isEmpty());
        say("register", VAPID, "1", "other");
        assertEquals("sunup", book.of(ORIGIN).distributor());
        say("register", VAPID, "0", "other");
        assertEquals(List.of("choose [ntfy, sunup]", "raise sunup", "register sunup", "register sunup"), phone.did);
        say("off");
        phone.chosen = null;
        assertEquals("{\"id\":\"1\",\"error\":\"choose\"}", say("register", VAPID, "1", "other"));
        assertNull(book.of(ORIGIN));
    }

    /** After a move: the old home's page ends its pushes, and the new one's begins without the person. */
    @Test
    public void anotherServersPageGoesOnWithTheAppOfTheOneThatJustEnded() {
        phone.there = List.of("ntfy", "sunup");
        say("register", VAPID, "1", "other");
        say("off");
        sayFrom("https://b.example", "register", VAPID, "0", "other");
        assertNull(book.of(ORIGIN));
        assertEquals("sunup", book.of("https://b.example").distributor());
    }

    @Test
    public void bringsTheAppUpForItsFirstRegistrationAndNotAgainByItself() throws IOException {
        phone.says = null;
        // The page asks again when it is back in sight, which this brings about.
        say("register", VAPID, "0", "other");
        say("register", VAPID, "0", "other");
        phone.says = new String[] { null, "failed" };
        say("register", VAPID, "0", "other");
        say("register", VAPID, "0", "other");
        assertEquals(List.of("raise ntfy", "register ntfy", "register ntfy", "register ntfy", "unregister ntfy", "register ntfy"), phone.did);
        // The person turns it on again, or installed the app anew.
        phone.did.clear();
        phone.says = new String[] { AT, null };
        say("off");
        say("register", VAPID, "1", "other");
        say("register", VAPID, "1", "other");
        assertEquals(List.of("unregister ntfy", "clear", "raise ntfy", "register ntfy", "register ntfy"), phone.did);
        phone.there = List.of();
        say("register", VAPID, "0", "other");
        phone.there = List.of("ntfy");
        phone.did.clear();
        say("register", VAPID, "0", "other");
        assertEquals(List.of("raise ntfy", "register ntfy"), phone.did);
    }

    private List<String> begin(String call, String... with) {
        return beginFrom(ORIGIN, call, with);
    }

    private List<String> beginFrom(String origin, String call, String... with) {
        StringBuilder text = new StringBuilder("1 " + call);
        for (String each : with) text.append(' ').append(Base64.getEncoder().encodeToString(each.getBytes(StandardCharsets.UTF_8)));
        List<String> answers = new ArrayList<>();
        bridge.answer(work::add, origin, text.toString(), answers::add);
        return answers;
    }

    /** Does what waits, but only so much that nobody gives up. */
    private void workOn() {
        for (int i = 0; i < 10 && !work.isEmpty(); i++) work.remove().run();
    }

    private void later() {
        Runnable next = phone.later;
        phone.later = () -> {};
        next.run();
        workOn();
    }

    @Test
    public void nothingIsRegisteredBeforeTheAppIsUpAndThenOnce() throws Exception {
        for (String[] order : new String[][] { { "1", "0" }, { "0", "1" } }) {
            phone.late = true;
            phone.did.clear();
            bridge = new PushBridge(book, phone, Set.of(ORIGIN));
            List<String> first = begin("register", VAPID, order[0], "other");
            List<String> second = begin("register", VAPID, order[1], "other");
            workOn();
            assertEquals(List.of("raise ntfy"), phone.did);
            later();
            assertEquals(List.of("raise ntfy", "register ntfy"), phone.did);
            assertEquals(List.of(), first);
            // Nor brought up again while it has yet to answer.
            List<String> third = begin("register", VAPID, "1", "other");
            workOn();
            assertEquals(List.of("raise ntfy", "register ntfy"), phone.did);
            later();
            assertEquals(1, first.size());
            assertTrue(first.get(0).contains(AT));
            assertEquals(first, second);
            assertEquals(first, third);
            // Answered, the next one is one of its own.
            begin("register", VAPID, "0", "other");
            workOn();
            assertEquals(List.of("raise ntfy", "register ntfy", "register ntfy"), phone.did);
            later();
            phone.late = false;
            say("off");
        }
    }

    @Test
    public void anotherServersPageWaitsUntilTheAppIsUpToo() {
        phone.late = true;
        begin("register", VAPID, "1", "other");
        beginFrom("https://b.example", "register", VAPID, "0", "other");
        workOn();
        assertEquals(List.of("raise ntfy"), phone.did);
        later();
        assertEquals(List.of("raise ntfy", "register ntfy", "register ntfy"), phone.did);
    }

    @Test
    public void oneThePersonAsksForBringsTheAppUpEvenIfAnotherWaits() {
        phone.says = null;
        say("register", VAPID, "0", "other");
        phone.did.clear();
        phone.late = true;
        List<String> first = begin("register", VAPID, "0", "other");
        workOn();
        assertEquals(List.of("register ntfy"), phone.did);
        List<String> second = begin("register", VAPID, "1", "other");
        phone.says = new String[] { AT, null };
        workOn();
        later();
        assertEquals(List.of("register ntfy", "raise ntfy", "register ntfy"), phone.did);
        later();
        assertEquals(1, first.size());
        assertEquals(first, second);
    }

    @Test
    public void turnedOffWhileTheAppComesUpNothingIsRegistered() {
        phone.late = true;
        List<String> answers = begin("register", VAPID, "1", "other");
        begin("off");
        workOn();
        later();
        assertEquals(List.of("raise ntfy", "unregister ntfy", "clear"), phone.did);
        assertEquals(List.of("{\"id\":\"1\",\"error\":\"failed\",\"by\":null}"), answers);
        assertNull(book.of(ORIGIN));
    }

    @Test
    public void anAddressCountsOnlyOnceTheAppAnsweredThisTime() throws Exception {
        say("register", VAPID, "1", "other");
        String token = book.of(ORIGIN).token();
        phone.late = true;
        List<String> answers = begin("register", VAPID, "0", "other");
        workOn();
        assertEquals(List.of(), answers);
        later();
        assertEquals(1, answers.size());
        assertTrue(answers.get(0).contains(AT));
        // It doesn't answer at all.
        phone.late = false;
        phone.says = null;
        assertEquals("{\"id\":\"1\",\"error\":\"failed\",\"by\":\"\\u0022ntfy\\u0022\"}", say("register", VAPID, "0", "other"));
        assertEquals(token, book.of(ORIGIN).token());
    }

    @Test
    public void installedAnewItIsRegisteredFromTheStartInSight() throws Exception {
        say("register", VAPID, "1", "other");
        String token = book.of(ORIGIN).token();
        phone.did.clear();
        phone.late = true;
        phone.says = new String[] { "https://push.example/other", null };
        List<String> answers = begin("register", VAPID, "0", "other");
        workOn();
        assertEquals(List.of("register ntfy"), phone.did);
        later();
        assertEquals(List.of("register ntfy", "unregister ntfy", "raise ntfy"), phone.did);
        assertEquals(List.of(), answers);
        later();
        later();
        assertEquals(List.of("register ntfy", "unregister ntfy", "raise ntfy", "register ntfy"), phone.did);
        assertEquals(1, answers.size());
        assertTrue(answers.get(0).contains("https://push.example/other"));
        assertNotEquals(token, book.of(ORIGIN).token());
    }

    @Test
    public void thePageRegistersAgainWhereTheAppIsGoneOrInstalledAnew() {
        say("register", VAPID, "1", "other");
        assertTrue(say("state").contains(AT));
        phone.installed = 2;
        assertTrue(say("state").contains("\"endpoint\":null"));
        say("register", VAPID, "0", "other");
        assertTrue(say("state").contains(AT));
        phone.there = List.of();
        assertTrue(say("state").contains("\"endpoint\":null"));
    }

    @Test
    public void whileItsServerIsDownTheTokenStays() throws Exception {
        say("register", VAPID, "1", "other");
        String token = book.of(ORIGIN).token();
        phone.says = new String[] { AT, "wait" };
        assertEquals("{\"id\":\"1\",\"error\":\"wait\",\"by\":\"\\u0022ntfy\\u0022\"}", say("register", VAPID, "0", "other"));
        assertTrue(say("state").contains("\"waits\":true"));
        phone.says = null;
        assertEquals("{\"id\":\"1\",\"error\":\"wait\",\"by\":\"\\u0022ntfy\\u0022\"}", say("register", VAPID, "0", "other"));
        phone.says = new String[] { AT, null };
        assertTrue(say("register", VAPID, "0", "other").contains(AT));
        assertEquals(token, book.of(ORIGIN).token());
    }

    @Test
    public void saysWhyThereIsNoAddress() {
        phone.there = List.of();
        assertEquals("{\"id\":\"1\",\"error\":\"none\"}", say("register", VAPID, "1", "other"));
        phone.there = List.of("ntfy");
        phone.says = null;
        assertEquals("{\"id\":\"1\",\"error\":\"failed\",\"by\":\"\\u0022ntfy\\u0022\"}", say("register", VAPID, "1", "other"));
        phone.says = new String[] { null, "action" };
        assertEquals("{\"id\":\"1\",\"error\":\"action\",\"by\":\"\\u0022ntfy\\u0022\"}", say("register", VAPID, "1", "other"));
        assertEquals("{\"id\":\"1\",\"error\":\"refused\"}", say("register", "short", "1", "other"));
    }

    @Test
    public void takesANewTokenOnceTheOldOneEnded() throws Exception {
        say("register", VAPID, "1", "other");
        String first = book.of(ORIGIN).token();
        book.hear(first, null, "gone");
        say("register", VAPID, "0", "other");
        String second = book.of(ORIGIN).token();
        assertNotEquals(first, second);
        // The home's own key changed.
        say("register", "C".repeat(87), "0", "other");
        assertNotEquals(second, book.of(ORIGIN).token());
        assertNull(book.find(first));
        assertNull(book.find(second));
        // The app that was chosen is gone, and another one is there.
        phone.there = List.of("sunup");
        say("register", VAPID, "0", "other");
        assertEquals("sunup", book.of(ORIGIN).distributor());
    }

    @Test
    public void namesAreKeptWholeAndOnlyWhilePushesCome() throws Exception {
        String[] names = { "id1", "Büro", "chat.example", "0", "", "id2", "", "k", "1", "0" };
        say("names", names);
        assertNull(book.of(ORIGIN));
        say("register", VAPID, "0", "other");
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
        assertEquals(List.of("raise ntfy", "register ntfy", "unregister ntfy", "clear"), phone.did);
    }

    @Test
    public void eachServersPageHasItsOwn() {
        say("register", VAPID, "0", "other");
        sayFrom("https://b.example", "register", VAPID, "0", "other");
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
        assertEquals("{\"id\":\"1\",\"allowed\":\"yes\",\"endpoint\":null,\"by\":null,\"waits\":false,\"own\":false,\"others\":true,\"awake\":false}", say("allow"));
        phone.allowed = false;
        assertEquals("{\"id\":\"1\",\"allowed\":\"ask\",\"endpoint\":null,\"by\":null,\"waits\":false,\"own\":false,\"others\":true,\"awake\":false}", say("state"));
        // Android answered for the person.
        assertEquals("{\"id\":\"1\",\"allowed\":\"no\",\"endpoint\":null,\"by\":null,\"waits\":false,\"own\":false,\"others\":true,\"awake\":false}", say("allow"));
        // Back from elsewhere, that is still so, until it is allowed there.
        assertTrue(say("state").contains("\"no\""));
        phone.allowed = true;
        assertTrue(say("state").contains("\"yes\""));
        phone.allowed = false;
        assertTrue(say("state").contains("\"ask\""));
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
