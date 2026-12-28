package io.github.commvnist.moose;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertThrows;
import static org.junit.Assert.assertTrue;

import java.security.GeneralSecurityException;
import java.security.InvalidKeyException;
import java.security.ProviderException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.List;
import java.util.Set;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import org.junit.Test;

/** The phone's key store as the page meets it, over a key store in memory. */
public class SystemKeyTest {
    private static final String ORIGIN = "https://chat.example";
    private static final byte[] SECRET = new byte[32];
    private static final KeyBridge.Disk DISK = () -> 1;

    static {
        for (int i = 0; i < SECRET.length; i++) SECRET[i] = (byte) (i * 7);
    }

    static final class Memory implements SystemKey.Keys, SystemKey.Notes {
        SecretKey key;
        int made;
        /** What finding the key fails with, once a test sets it. */
        Exception fails;
        /** Whether that means the key is dead. */
        boolean dead;

        /** How often finding the key gives none although it is there. */
        int hidden;
        boolean sure = true;
        boolean noted;
        int failedRuns;
        String lastFailedRun;

        @Override
        public boolean isSure() {
            return sure;
        }

        @Override
        public boolean made() {
            return noted;
        }

        @Override
        public void setMade() {
            noted = true;
        }

        @Override
        public int failedRuns() {
            return failedRuns;
        }

        @Override
        public String lastFailedRun() {
            return lastFailedRun;
        }

        @Override
        public void setFailedRuns(int runs, String last) {
            failedRuns = runs;
            lastFailedRun = last;
        }

        @Override
        public SecretKey find() throws GeneralSecurityException {
            if (hidden > 0) {
                hidden--;
                return null;
            }
            if (fails instanceof ProviderException) throw (ProviderException) fails;
            if (fails != null && !dead) throw (GeneralSecurityException) fails;
            // Android hands a dead key out, and refuses its use.
            return fails == null ? key : new javax.crypto.spec.SecretKeySpec(new byte[5], "AES");
        }

        @Override
        public SecretKey make() throws GeneralSecurityException {
            made++;
            fails = null;
            KeyGenerator generator = KeyGenerator.getInstance("AES");
            generator.init(256);
            return key = generator.generateKey();
        }

        @Override
        public boolean isDead(Exception e) {
            return dead && e instanceof InvalidKeyException;
        }
    }

    private final Memory keys = new Memory();
    private final SystemKey system = new SystemKey(keys, keys, "a run");

    private static void refused(String word, org.junit.function.ThrowingRunnable run) {
        assertEquals(word, assertThrows(SystemKey.Refusal.class, run).getMessage());
    }

    @Test
    public void aSealedSecretOpensForItsOriginAlone() throws Exception {
        byte[] blob = system.seal(ORIGIN, SECRET);
        assertArrayEquals(SECRET, system.open(ORIGIN, blob));
        refused("lost", () -> system.open("https://other.example", blob));
        byte[] changed = blob.clone();
        changed[20] ^= 1;
        refused("lost", () -> system.open(ORIGIN, changed));
        // One key for them all, and never the same bytes twice.
        assertFalse(Arrays.equals(blob, system.seal(ORIGIN, SECRET)));
        assertEquals(1, keys.made);
    }

    @Test
    public void openingNeverMakesAKey() throws Exception {
        byte[] blob = system.seal(ORIGIN, SECRET);
        keys.key = null;
        refused("lost", () -> system.open(ORIGIN, blob));
        assertEquals(1, keys.made);
        assertNull(keys.key);
    }

    @Test
    public void aKeyThatOnlyFailedIsKeptAndNotCalledLost() throws Exception {
        byte[] blob = system.seal(ORIGIN, SECRET);
        for (Exception e : new Exception[] {new GeneralSecurityException("busy"), new ProviderException("busy")}) {
            keys.fails = e;
            refused("later", () -> system.open(ORIGIN, blob));
            refused("later", () -> system.seal(ORIGIN, SECRET));
        }
        keys.fails = null;
        // One that is found, and then can't be used.
        SecretKey kept = keys.key;
        keys.key = new javax.crypto.spec.SecretKeySpec(new byte[5], "AES");
        refused("later", () -> system.open(ORIGIN, blob));
        refused("later", () -> system.seal(ORIGIN, SECRET));
        keys.key = kept;
        assertEquals(1, keys.made);
        assertArrayEquals(SECRET, system.open(ORIGIN, blob));
    }

    /** Before Android 12 a Keystore that fails says that there is no key. */
    @Test
    public void aKeyThatWasMadeAndIsntFoundIsNeitherLostNorReplaced() throws Exception {
        keys.sure = false;
        byte[] blob = system.seal(ORIGIN, SECRET);
        keys.hidden = 1;
        refused("later", () -> system.open(ORIGIN, blob));
        assertArrayEquals(SECRET, system.open(ORIGIN, blob));
        keys.hidden = 1;
        refused("later", () -> system.seal(ORIGIN, SECRET));
        assertEquals(1, keys.made);
        assertArrayEquals(SECRET, system.open(ORIGIN, blob));
        // One from before this was noted is noted when found.
        keys.noted = false;
        assertArrayEquals(SECRET, system.open(ORIGIN, blob));
        assertTrue(keys.noted);
    }

    @Test
    public void aKeyThatFailsInRunAfterRunIsToldAsLostAndStillKept() throws Exception {
        byte[] blob = system.seal(ORIGIN, SECRET);
        keys.fails = new GeneralSecurityException("broken");
        for (int run = 1; run <= SystemKey.GIVEN_UP; run++) {
            String word = run < SystemKey.GIVEN_UP ? "later" : "lost";
            // Android makes the window, and this with it, anew within a run.
            for (int window = 0; window < 7; window++) {
                SystemKey its = new SystemKey(keys, keys, "run " + run);
                for (int again = 0; again < 2; again++) refused(word, () -> its.open(ORIGIN, blob));
                refused("later", () -> its.seal(ORIGIN, SECRET));
            }
        }
        assertEquals(1, keys.made);
        // Once it works again, all is as before.
        keys.fails = null;
        assertArrayEquals(SECRET, new SystemKey(keys, keys, "a later run").open(ORIGIN, blob));
        assertEquals(0, keys.failedRuns);
    }

    @Test
    public void aDeadKeyIsLostAndMakesWayForANewOne() throws Exception {
        byte[] blob = system.seal(ORIGIN, SECRET);
        keys.dead = true;
        keys.fails = new InvalidKeyException("dead");
        refused("lost", () -> system.open(ORIGIN, blob));
        assertEquals(1, keys.made);
        assertArrayEquals(SECRET, system.open(ORIGIN, system.seal(ORIGIN, SECRET)));
        assertEquals(2, keys.made);
    }

    @Test
    public void otherSizesAreRefused() {
        refused("refused", () -> system.seal(ORIGIN, new byte[31]));
        refused("refused", () -> system.seal(ORIGIN, new byte[33]));
        refused("refused", () -> system.open(ORIGIN, new byte[0]));
        refused("refused", () -> system.open(ORIGIN, new byte[4097]));
        refused("lost", () -> system.open(ORIGIN, new byte[12]));
        assertEquals(0, keys.made);
    }

    @Test
    public void onlyTheAppsOwnPageInTheViewItselfSpeaks() {
        Set<String> origins = Set.of(ORIGIN, "https://b.example:8443");
        assertEquals(ORIGIN, KeyBridge.pageOrigin(ORIGIN, true, ORIGIN + "/", origins));
        assertEquals(ORIGIN, KeyBridge.pageOrigin(ORIGIN + ":443", true, ORIGIN + "/invite#abc", origins));
        assertEquals("https://b.example:8443", KeyBridge.pageOrigin("https://b.example:8443", true, "https://b.example:8443/", origins));
        // The page an account moves to keeps its device's key there too.
        assertEquals(ORIGIN, KeyBridge.pageOrigin(ORIGIN, true, ORIGIN + "/move", origins));
        assertNull(KeyBridge.pageOrigin(ORIGIN, true, ORIGIN + "/move/x", origins));
        // A frame within the page.
        assertNull(KeyBridge.pageOrigin(ORIGIN, false, ORIGIN + "/", origins));
        for (String other : new String[] {"https://other.example", "http://chat.example", "https://chat.example:8443", Routes.SETUP_ORIGIN, "null", ""}) {
            assertNull(other, KeyBridge.pageOrigin(other, true, other + "/", origins));
        }
        // The server's own answer rather than the app's file, and a page being left.
        assertNull(KeyBridge.pageOrigin(ORIGIN, true, ORIGIN + "/v1/media/1", origins));
        assertNull(KeyBridge.pageOrigin(ORIGIN, true, "https://b.example:8443/", origins));
        assertNull(KeyBridge.pageOrigin(ORIGIN, true, null, origins));
    }

    @Test
    public void messagesAreAnsweredUnderTheirId() {
        String secret = Base64.getEncoder().encodeToString(SECRET);
        String store = KeyBridge.answer(system, DISK, ORIGIN, "a-1 keyStore");
        assertTrue(store, store.matches("\\{\"id\":\"a-1\",\"kind\":\"android\",\"run\":\"[0-9a-f-]{36}\"\\}"));
        assertEquals(store, KeyBridge.answer(system, DISK, ORIGIN, "a-1 keyStore"));
        String sealed = KeyBridge.answer(system, DISK, ORIGIN, "2 sealKey " + secret);
        assertTrue(sealed, sealed.startsWith("{\"id\":\"2\",\"blob\":\""));
        String blob = sealed.substring(sealed.indexOf("blob\":\"") + 7, sealed.length() - 2);
        assertEquals("{\"id\":\"3\",\"secret\":\"" + secret + "\",\"again\":false}", KeyBridge.answer(system, DISK, ORIGIN, "3 openKey " + blob));
        assertEquals("{\"id\":\"4\",\"error\":\"lost\"}", KeyBridge.answer(system, DISK, "https://b.example", "4 openKey " + blob));
    }

    @Test
    public void theRoomOnTheDiskIsTheSystemsNumberOrNone() {
        assertEquals("{\"id\":\"1\",\"bytes\":5000000000}", KeyBridge.answer(system, () -> 5_000_000_000L, ORIGIN, "1 freeSpace"));
        assertEquals("{\"id\":\"1\",\"bytes\":0}", KeyBridge.answer(system, () -> 0, ORIGIN, "1 freeSpace"));
        String later = "{\"id\":\"1\",\"error\":\"later\"}";
        assertEquals(later, KeyBridge.answer(system, () -> -1, ORIGIN, "1 freeSpace"));
        KeyBridge.Disk gone = () -> {
            throw new IllegalArgumentException("Invalid path: /data/user/0/an.app");
        };
        assertEquals(later, KeyBridge.answer(system, gone, ORIGIN, "1 freeSpace"));
    }

    @Test
    public void thePageLearnsWhatCameOfMendingTheDatabases() {
        List<String> asked = new ArrayList<>();
        String[] error = { null };
        Mend.Came[] came = { new Mend.Came(2, true) };
        KeyBridge.Disk disk = new KeyBridge.Disk() {
            @Override
            public long free() {
                return 1;
            }

            @Override
            public Mend.Came mend(String when, String origin) {
                asked.add(when + " " + origin);
                if ("a mistake".equals(error[0])) throw new IllegalStateException();
                return error[0] == null ? came[0] : new Mend.Came(error[0]);
            }
        };
        List<String> calls = List.of("mendStart", "mendAgain", "mendKeep", "mendAnyway", "mendOver", "mendTold 1700000000000", "mendLost", "mendNew", "mendLeaves a-b_C9", "mendStays", "mendGone a-b_C9", "mendDrop", "mendKept", "mendTime 1800000000000");
        for (String call : calls) {
            assertEquals("{\"id\":\"1\",\"mended\":2,\"whole\":true}", KeyBridge.answer(system, disk, ORIGIN, "1 " + call));
            assertEquals("{\"id\":\"1\",\"error\":\"refused\"}", KeyBridge.answer(system, disk, null, "1 " + call));
        }
        for (String call : new String[] { "mendNext", "mendRead", "mendTold", "mendTold a", "mendTime", "mendTime a", "mendTime 1234567890123456", "mendDrop 1", "mendLeaves", "mendLeaves a+b", "mendGone", "mendGone a+b", "mendStays a" }) {
            assertEquals(call, "{\"id\":\"1\",\"error\":\"refused\"}", KeyBridge.answer(system, disk, ORIGIN, "1 " + call));
        }
        assertEquals(calls.size(), asked.size());
        error[0] = Mend.FULL;
        assertEquals("{\"id\":\"1\",\"error\":\"full\"}", KeyBridge.answer(system, disk, ORIGIN, "1 mendStart"));
        for (int n = 0; n < calls.size(); n++) assertEquals(calls.get(n) + " " + ORIGIN, asked.get(n));
        // The page opens nothing until it is answered.
        error[0] = "a mistake";
        assertEquals("{\"id\":\"1\",\"error\":\"unread\"}", KeyBridge.answer(system, disk, ORIGIN, "1 mendStart"));
        error[0] = null;
        came[0].back = 1_700_000_000_000L;
        came[0].out = "";
        assertEquals("{\"id\":\"1\",\"mended\":2,\"whole\":true,\"back\":1700000000000,\"out\":true}", KeyBridge.answer(system, disk, ORIGIN, "1 mendStart"));
        came[0].out = "a-b_C9";
        assertEquals("{\"id\":\"1\",\"mended\":2,\"whole\":true,\"back\":1700000000000,\"out\":\"a-b_C9\"}", KeyBridge.answer(system, disk, ORIGIN, "1 mendStart"));
    }

    @Test
    public void whatIsntTheAppsPageOrACallGetsNothing() {
        String secret = Base64.getEncoder().encodeToString(SECRET);
        String refused = "{\"id\":\"1\",\"error\":\"refused\"}";
        for (String call : new String[] {"keyStore", "sealKey " + secret, "openKey " + secret, "freeSpace"}) {
            assertEquals(refused, KeyBridge.answer(system, DISK, null, "1 " + call));
        }
        for (String call : new String[] {"sealKey", "openKey", "sealKey a=b", "deleteKey " + secret, "keyStore " + secret, "freeSpace " + secret}) {
            assertEquals(call, refused, KeyBridge.answer(system, DISK, ORIGIN, "1 " + call));
        }
        // Nothing to answer to, and nothing that could end the answer's text.
        for (String text : new String[] {null, "", "keyStore", "\"1 keyStore", "1\" keyStore", "1  keyStore", "x".repeat(65) + " keyStore"}) {
            assertNull(text, KeyBridge.answer(system, DISK, ORIGIN, text));
        }
        assertEquals(0, keys.made);
    }
}
