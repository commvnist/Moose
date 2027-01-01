package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;

import java.util.ArrayList;
import java.util.List;
import org.junit.Test;

/** Which page may do what with the list of servers. */
public class ServersBridgeTest {
    private String shown;
    private final List<String> done = new ArrayList<>();
    private final ServersBridge bridge = new ServersBridge(
            () -> shown, "https://chat.example"::equals, origin -> done.add("remember " + origin), origin -> done.add("forget " + origin), to -> done.add("setup " + to), Runnable::run);

    private List<String> all(String at) {
        shown = at;
        done.clear();
        bridge.signedIn();
        bridge.show("b.example");
        bridge.forget("https://chat.example");
        return List.copyOf(done);
    }

    @Test
    public void anAppPageIsRememberedByItsOwnOriginAndTakesNoServerOff() {
        assertEquals(List.of("remember https://chat.example", "setup b.example"), all("https://chat.example/"));
        assertEquals(List.of("remember https://chat.example", "setup b.example"), all("https://chat.example/invite#code"));
    }

    @Test
    public void aServerTheViewWasNotOpenedForIsNotRemembered() {
        assertEquals(List.of("setup b.example"), all("https://other.example/"));
    }

    @Test
    public void theSetupPageTakesServersOffAndNothingElse() {
        assertEquals(List.of("forget https://chat.example"), all("https://localhost/?servers=https%3A%2F%2Fchat.example"));
    }

    @Test
    public void anyOtherPageDoesNothing() {
        assertEquals(List.of(), all("https://chat.example/v1/x"));
        assertEquals(List.of(), all("https://localhost.example/x"));
        assertEquals(List.of(), all("http://chat.example/"));
        assertEquals(List.of(), all(null));
    }
}
