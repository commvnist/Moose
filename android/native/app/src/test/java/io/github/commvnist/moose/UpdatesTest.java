package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;

import org.junit.Test;

/** What the app takes from the answer to "which release is the newest?" (desktop/tests/update.test.js). */
public class UpdatesTest {
    private static final String TAG = "https://github.com/commvnist/Moose/releases/tag/";

    @Test
    public void onlyANewerVersionOfMooseIsTold() {
        assertEquals("0.10.0", Updates.newerVersion(TAG + "v0.10.0", "0.9.1"));
        assertEquals("1.0.0", Updates.newerVersion(TAG + "v1.0.0", "0.9.1"));
        for (String same : new String[] {"v0.9.1", "v0.9.0", "v0.8.12"}) {
            assertNull(same, Updates.newerVersion(TAG + same, "0.9.1"));
        }
    }

    @Test
    public void nothingButAVersionNumberIsTakenFromTheAnswer() {
        for (String answer : new String[] {
            "https://github.com/commvnist/Moose/releases", "https://github.com/other/Moose/releases/tag/v9.0.0",
            "https://github.com.evil.example/commvnist/Moose/releases/tag/v9.0.0", TAG + "v9.0.0/../../evil",
            TAG + "v9.0.0 is out, get it at evil.example", TAG + "v9.0.0\n", TAG + "v9.0.0-rc.1", "", null,
        }) {
            assertNull(answer, Updates.newerVersion(answer, "0.9.1"));
        }
    }
}
