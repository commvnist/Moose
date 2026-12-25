package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;

import java.util.ArrayList;
import java.util.Base64;
import java.util.List;
import java.util.Set;
import java.util.function.Consumer;
import org.junit.Test;

/** What the page can ask of the phone's fingerprint, and what it is told. */
public class FingerBridgeTest {
    private static final String ORIGIN = "https://chat.example";
    private static final String SEALED = Base64.getEncoder().encodeToString(new byte[68]);

    private final List<String> did = new ArrayList<>();
    private FingerBridge.Answer says = new FingerBridge.Answer(new byte[] { 1 }, null, null);

    private final FingerBridge bridge = new FingerBridge(new FingerBridge.Phone() {
        @Override
        public String state() {
            return "enrol";
        }

        @Override
        public void make(String origin, Consumer<FingerBridge.Answer> done) {
            did.add("make " + origin);
            done.accept(says);
        }

        @Override
        public void open(String origin, byte[] sealed, Consumer<FingerBridge.Answer> done) {
            did.add("open " + origin + " " + sealed.length);
            done.accept(says);
        }

        @Override
        public void off(String origin) {
            did.add("off " + origin);
        }
    }, Set.of(ORIGIN));

    private List<String> ask(String origin, String text) {
        List<String> answers = new ArrayList<>();
        bridge.answer(origin, text, answers::add);
        return answers;
    }

    @Test
    public void opensForTheServerWhosePageAsks() {
        assertEquals(List.of("{\"id\":\"1\",\"state\":\"enrol\"}"), ask(ORIGIN, "1 state"));
        assertEquals(List.of("{\"id\":\"1\",\"opened\":\"AQ==\"}"), ask(ORIGIN, "1 open " + SEALED));
        says = new FingerBridge.Answer(new byte[] { 1 }, new byte[] { 2 }, null);
        assertEquals(List.of("{\"id\":\"1\",\"opened\":\"AQ==\",\"sealed\":\"Ag==\"}"), ask(ORIGIN, "1 make"));
        assertEquals(List.of("{\"id\":\"1\",\"ok\":true}"), ask(ORIGIN, "1 off"));
        says = FingerBridge.Answer.failed(FingerBridge.CHANGED);
        assertEquals(List.of("{\"id\":\"1\",\"error\":\"changed\"}"), ask(ORIGIN, "1 open " + SEALED));
        assertEquals(List.of("open " + ORIGIN + " 68", "make " + ORIGIN, "off " + ORIGIN, "open " + ORIGIN + " 68"), did);
    }

    @Test
    public void nobodyElseIsAnswered() {
        for (String text : new String[] { "1 state", "1 make", "1 off", "1 open " + SEALED }) assertEquals(List.of("{\"id\":\"1\",\"error\":\"refused\"}"), ask(null, text));
        for (String text : new String[] { "1 open", "1 make " + SEALED, "1 off AA==", "1 open =A=A" }) assertEquals(List.of("{\"id\":\"1\",\"error\":\"refused\"}"), ask(ORIGIN, text));
        for (String text : new String[] { null, "", "make", "1 make ", "1 unlock", "\"1 make", "1 open " + "A".repeat(257) }) assertEquals(List.of(), ask(ORIGIN, text));
        assertEquals(List.of(), did);
    }
}
