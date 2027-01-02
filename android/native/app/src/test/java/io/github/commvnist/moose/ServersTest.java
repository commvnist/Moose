package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.util.List;
import java.util.Map;
import org.junit.Test;

public class ServersTest {
    private static final String A = "https://a.example";
    private static final String B = "https://b.example";
    private List<String> list = List.of();
    private List<String> removed = List.of();
    private List<String> signedOut = List.of();
    private Map<String, String> names = Map.of();

    /** The list as the app has it once started. */
    private Servers started() {
        return new Servers(list, removed, signedOut, names, (list, removed, signedOut, names) -> {
            this.list = List.copyOf(list);
            this.removed = List.copyOf(removed);
            this.signedOut = List.copyOf(signedOut);
            this.names = Map.copyOf(names);
        });
    }

    @Test
    public void theLatestServerIsFirst() {
        Servers servers = started();
        assertFalse(servers.hold());
        servers.remember(A);
        servers.remember(B);
        servers.remember(A);
        assertEquals(List.of(A, B), servers.list());
        assertEquals(List.of(A, B), started().list());
    }

    @Test
    public void aServerTakenOffTheListIsStillKnown() {
        Servers servers = started();
        servers.remember(A);
        servers.forget(B);
        assertFalse(servers.knows(B));
        servers.forget(A);
        for (Servers each : List.of(servers, started())) {
            assertEquals(List.of(), each.list());
            assertTrue(each.hold());
            assertTrue(each.knows(A));
            assertFalse(each.knows(B));
        }
        servers.remember(A);
        assertEquals(List.of(A), servers.list());
        assertTrue(servers.knows(A));
    }

    @Test
    public void aServerSignedOutOfIsNoLongerAmongTheOthersUntilSomebodySignsIn() {
        Servers servers = started();
        servers.remember(A);
        servers.remember(B);
        servers.called(A, "Book club");
        assertEquals(List.of(A), servers.others(B));
        servers.signedOut(A);
        for (Servers each : List.of(servers, started())) {
            assertEquals(List.of(B, A), each.list());
            assertEquals(List.of(), each.others(B));
            assertEquals(List.of(B), each.others(A));
            assertEquals("", each.name(A));
        }
        servers.remember(A);
        assertEquals(List.of(A), servers.others(B));
        // Also where it is the first on the list.
        servers.signedOut(A);
        servers.remember(A);
        assertEquals(List.of(A), started().others(B));
    }

    @Test
    public void onlyAServerOnTheListHasAName() {
        Servers servers = started();
        servers.called(A, "Book club");
        assertEquals("", servers.name(A));
        servers.remember(A);
        servers.called(A, "x".repeat(500));
        assertEquals(100, servers.name(A).length());
        servers.called(A, "Book club");
        assertEquals("Book club", started().name(A));
        servers.called(A, "");
        assertEquals("", started().name(A));
        servers.called(A, "Book club");
        servers.forget(A);
        assertEquals("", started().name(A));
    }
}
