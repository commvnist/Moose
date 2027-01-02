package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import org.junit.Test;

/** Which page may do what with the list of servers. */
public class ServersBridgeTest {
    private static final String CHAT = "https://chat.example";
    private static final String B = "https://b.example";

    private String shown;
    private final List<String> done = new ArrayList<>();
    private final Set<String> news = new HashSet<>();
    private final Servers servers = new Servers(List.of(), List.of(), List.of(), Map.of(), (list, removed, signedOut, names) -> {});
    private final ServersBridge bridge = new ServersBridge(new ServersBridge.View() {
        @Override
        public String shown() {
            return shown;
        }

        @Override
        public boolean opened(String origin) {
            return origin.equals(CHAT) || origin.equals(B);
        }

        @Override
        public void open(String url) {
            done.add("open " + url);
        }

        @Override
        public void setup(String text) {
            done.add("setup " + text);
        }

        @Override
        public void run(String script) {
            done.add(script);
        }

        @Override
        public void post(Runnable work) {
            work.run();
        }
    }, servers, news::contains, news::remove);

    private List<String> does(String at, Runnable asks) {
        shown = at;
        done.clear();
        asks.run();
        return List.copyOf(done);
    }

    private static String tells(String to, String list) {
        return "if(location.origin===\"" + to + "\")dispatchEvent(new CustomEvent('mooseservers',{detail:\"" + list.replace("\"", "\\u0022") + "\"}))";
    }

    private static String server(String origin, String name, boolean news) {
        return "{\"origin\":\"" + origin + "\",\"name\":\"" + name + "\",\"news\":" + news + "}";
    }

    @Test
    public void anAppPageIsRememberedByItsOwnOriginAndTakesNoServerOff() {
        assertEquals(List.of(tells(CHAT, "[]")), does(CHAT + "/", bridge::signedIn));
        assertEquals(List.of(CHAT), servers.list());
        does(B + "/invite#code", bridge::signedIn);
        assertEquals(List.of(B, CHAT), servers.list());
        does(CHAT + "/", () -> bridge.forget(CHAT));
        assertEquals(List.of(B, CHAT), servers.list());
        assertEquals(List.of("setup b.example"), does(CHAT + "/", () -> bridge.show("b.example")));
    }

    @Test
    public void aServerTheViewWasNotOpenedForIsNotRemembered() {
        does("https://other.example/", bridge::signedIn);
        assertEquals(List.of(), servers.list());
    }

    @Test
    public void theSetupPageTakesServersOffAndNothingElse() {
        servers.remember(CHAT);
        assertEquals(List.of(), does("https://localhost/?servers=x", () -> everything()));
        assertEquals(List.of(), servers.list());
    }

    private void everything() {
        bridge.signedIn();
        bridge.signedOut();
        bridge.called("x");
        bridge.list();
        bridge.open(B + "/invite#code");
        bridge.show("b.example");
        bridge.forget(CHAT);
    }

    @Test
    public void anyOtherPageDoesNothing() {
        servers.remember(CHAT);
        for (String at : new String[] { CHAT + "/v1/x", "https://localhost.example/x", "http://chat.example/", null }) {
            assertEquals(at, List.of(), does(at, this::everything));
            assertEquals(List.of(CHAT), servers.others(B));
        }
    }

    @Test
    public void onlyAServerOnTheListHearsOfTheOthers() {
        servers.remember(CHAT);
        assertEquals(List.of(), does(B + "/", bridge::list));
        servers.remember(B);
        does(CHAT + "/", () -> bridge.called("Book club"));
        assertEquals(List.of(tells(B, "[" + server(CHAT, "Book club", false) + "]")), does(B + "/", bridge::list));
        news.add(CHAT);
        assertEquals(List.of(tells(B, "[" + server(CHAT, "Book club", true) + "]")), does(B + "/", bridge::tell));
        // Signed out of, it goes, and its mark with it. The other one stays.
        does(CHAT + "/", bridge::signedOut);
        assertEquals(Set.of(), news);
        assertEquals(List.of(tells(B, "[]")), does(B + "/", bridge::list));
        assertEquals(List.of(B, CHAT), servers.list());
    }

    @Test
    public void aListedServersPageOpensOneOfTheListOrAnInvite() {
        assertEquals(List.of(), does(CHAT + "/", () -> bridge.open(B + "/invite#code")));
        servers.remember(CHAT);
        assertEquals(List.of("open " + B + "/invite#code&name=Ada"), does(CHAT + "/", () -> bridge.open(B + "/invite#code&name=Ada")));
        for (String link : new String[] { B + "/", B + "/claim#code", B + "/friend#code", B + "/v1/x", "http://b.example/invite#code", "https://localhost/", "moose://b.example/invite#code", "", null }) {
            assertEquals(link, List.of(), does(CHAT + "/", () -> bridge.open(link)));
        }
        servers.remember(B);
        assertEquals(List.of("open " + B + "/"), does(CHAT + "/", () -> bridge.open(B)));
    }
}
