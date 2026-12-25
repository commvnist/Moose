package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

import java.io.IOException;
import org.junit.Test;

/** What the app takes from the answer to "which release is the newest?" (desktop/tests/update.test.js). */
public class UpdatesTest {
    private static final String TAG = "https://github.com/commvnist/Moose/releases/tag/";

    @Test
    public void nothingButAVersionNumberIsTakenFromTheAnswer() {
        assertEquals("0.10.0", Updates.versionAt(TAG + "v0.10.0"));
        for (String answer : new String[] {
            "https://github.com/commvnist/Moose/releases", "https://github.com/other/Moose/releases/tag/v9.0.0",
            "https://github.com.evil.example/commvnist/Moose/releases/tag/v9.0.0", TAG + "v9.0.0/../../evil",
            TAG + "v9.0.0 is out, get it at evil.example", TAG + "v9.0.0\n", TAG + "v9.0.0-rc.1", "", null,
        }) {
            assertNull(answer, Updates.versionAt(answer));
        }
    }

    @Test
    public void whateverAndroidThrowsIsAReason() throws Exception {
        assertEquals(UpdateFailure.Why.BLOCKED, thrown(new SecurityException("not allowed"), false));
        assertEquals(UpdateFailure.Why.OTHER, thrown(new IllegalStateException("too many"), false));
        assertEquals(UpdateFailure.Why.OTHER, thrown(new IOException("cut"), false));
        assertEquals(UpdateFailure.Why.FULL, thrown(new IOException("no room"), true));
        AppUpdate.install(() -> { }, () -> true);
    }

    private static UpdateFailure.Why thrown(Exception e, boolean full) {
        try {
            AppUpdate.install(() -> {
                if (e instanceof IOException io) throw io;
                throw (RuntimeException) e;
            }, () -> full);
        } catch (UpdateFailure failure) {
            return failure.why;
        }
        return null;
    }
}
