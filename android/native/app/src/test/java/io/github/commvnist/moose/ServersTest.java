package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.util.List;
import org.junit.Test;

public class ServersTest {
    private static final String A = "https://a.example";
    private static final String B = "https://b.example";
    private List<String> list = List.of();
    private List<String> removed = List.of();

    /** The list as the app has it once started. */
    private Servers started() {
        return new Servers(list, removed, (list, removed) -> {
            this.list = List.copyOf(list);
            this.removed = List.copyOf(removed);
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
}
