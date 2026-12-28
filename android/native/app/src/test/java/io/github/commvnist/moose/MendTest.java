package io.github.commvnist.moose;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.RandomAccessFile;
import java.io.UncheckedIOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.nio.file.attribute.FileTime;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Random;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.CyclicBarrier;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.zip.CRC32C;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

/** What a full disk leaves of the WebView's logs, and how it is cut: a wrong cut loses messages, and one too few has the WebView delete them all. */
public class MendTest {
    private static final int BLOCK = 32_768;
    private static final int[] SIZES = { 13, 100_000, 14, 32_750, 15, 40_000, 200 };
    private static final String NAME = "https_chat.example_0.indexeddb.leveldb";
    private static final String ORIGIN = "https://chat.example";
    /** The cases of the desktop app's test, whose head says how they are written. */
    private static final Path CASES = Paths.get("../../../desktop/tests/mend-cases.txt");
    private static final Path LIVES = Paths.get("../../../desktop/tests/mend-lives.txt");

    /** A table: only its end is looked at. */
    private static final byte[] TABLE = joined(text("a table"), new byte[] { 0x57, (byte) 0xfb, (byte) 0x80, (byte) 0x8b, 0x24, 0x75, 0x47, (byte) 0xdb });

    @Rule public TemporaryFolder folder = new TemporaryFolder();

    private boolean[] opened = { false };
    private Path profile;

    /** Puts a record behind `log`, as LevelDB does. */
    private static void lay(ByteArrayOutputStream log, byte[] bytes) {
        lay(log, bytes, 0);
    }

    /** `skew`: how many bytes more the writer takes for written than are there. */
    private static void lay(ByteArrayOutputStream log, byte[] bytes, int skew) {
        int put = 0;
        boolean ends = false;
        for (boolean first = true; !ends; first = false) {
            int room = BLOCK - (log.size() + skew) % BLOCK;
            if (room < 7) {
                log.write(new byte[room], 0, room);
                room = BLOCK;
            }
            int now = Math.min(bytes.length - put, room - 7);
            byte[] part = new byte[7 + now];
            System.arraycopy(bytes, put, part, 7, now);
            put += now;
            ends = put == bytes.length;
            part[6] = (byte) (first ? ends ? 1 : 2 : ends ? 4 : 3);
            ByteBuffer head = ByteBuffer.wrap(part).order(ByteOrder.LITTLE_ENDIAN);
            head.putShort(4, (short) now);
            head.putInt(0, Mend.checksum(part, 6, part.length));
            log.write(part, 0, part.length);
        }
    }

    /** A log as LevelDB writes it, of writes of these sizes. */
    private static byte[] logOf(List<Integer> ends, int... sizes) {
        ByteArrayOutputStream log = new ByteArrayOutputStream();
        for (int n = 0; n < sizes.length; n++) {
            lay(log, write(n + 1, 1, sizes[n]));
            ends.add(log.size());
        }
        return log.toByteArray();
    }

    /** What LevelDB writes for so many changes, which begin with one that stores something. */
    private static byte[] write(long number, int changes, int size) {
        byte[] record = new byte[size];
        Arrays.fill(record, (byte) number);
        ByteBuffer.wrap(record).order(ByteOrder.LITTLE_ENDIAN).putLong(0, number).putInt(8, changes);
        if (size > 12) record[12] = 1;
        return record;
    }

    /** The list of tables as LevelDB begins it, naming one and the log, and then what changes nothing, of these sizes. */
    private static byte[] listOf(int... sizes) {
        ByteArrayOutputStream list = new ByteArrayOutputStream();
        lay(list, new byte[] { 1, 3, 97, 98, 99, 2, 7, 9, 0, 3, 8, 4, (byte) 0x80, 1, 7, 0, 4, 9, 1, 97, 1, 98, 6, 0, 4, 7, 0, 5, (byte) TABLE.length, 1, 97, 1, 98 });
        return edited(list.toByteArray(), sizes);
    }

    /** `list`, and behind it what changes nothing, of these sizes. */
    private static byte[] edited(byte[] list, int... sizes) {
        ByteArrayOutputStream all = new ByteArrayOutputStream();
        all.writeBytes(list);
        for (int size : sizes) {
            byte[] record = new byte[3 + size];
            Arrays.fill(record, (byte) 5);
            record[1] = 1;
            record[2] = (byte) size;
            lay(all, record);
        }
        return all.toByteArray();
    }

    /** `log`, and behind it writes as LevelDB numbers them, each "number:changes:bytes". */
    private static byte[] written(byte[] log, String... writes) {
        return written(0, log, writes);
    }

    private static byte[] written(int skew, byte[] log, String... writes) {
        ByteArrayOutputStream all = new ByteArrayOutputStream();
        all.writeBytes(log);
        for (String write : writes) {
            String[] of = write.split(":");
            lay(all, write(Long.parseLong(of[0]), Integer.parseInt(of[1]), Integer.parseInt(of[2])), skew);
        }
        return all.toByteArray();
    }

    /** A log made as a case says. */
    private static byte[] made(String how) {
        return made(how, new byte[0]);
    }

    /** The same behind what is in `log`. */
    private static byte[] made(String how, byte[] log) {
        log = log.clone();
        int skew = 0;
        for (String step : how.split(";")) {
            String[] words = step.trim().split(" ");
            if (words[0].equals("writes")) {
                log = written(skew, log, Arrays.copyOfRange(words, 1, words.length));
                continue;
            }
            if (words[0].equals("fails")) {
                int from = log.length + skew;
                int got = Integer.parseInt(words[2]);
                byte[] is = written(skew, log, words[1]);
                // The part it failed in counts as written.
                int to = Math.min(from + is.length - log.length, ((from + got) / BLOCK + 1) * BLOCK);
                log = Arrays.copyOf(is, log.length + got);
                skew = to - log.length;
                continue;
            }
            skew = 0;
            if (words[0].equals("holds")) {
                String[] of = words[1].split(":");
                byte[] value = write(Long.parseLong(of[0]), Integer.parseInt(of[1]), Integer.parseInt(of[2]));
                byte[] others = written(new byte[0], Arrays.copyOfRange(words, 3, words.length));
                System.arraycopy(others, 0, value, Integer.parseInt(words[2]), others.length);
                ByteArrayOutputStream all = new ByteArrayOutputStream();
                all.writeBytes(log);
                lay(all, value);
                log = all.toByteArray();
                continue;
            }
            int[] n = Arrays.stream(words).skip(1).mapToInt(Integer::parseInt).toArray();
            switch (words[0]) {
                case "": break;
                case "list": log = listOf(n); break;
                case "edits": log = edited(log, n); break;
                case "foreign":
                    long x = n[2];
                    for (int at = n[0]; at < n[1]; at++) log[at] = (byte) (x = x * 48_271 % 2_147_483_647);
                    break;
                case "cut": log = Arrays.copyOf(log, n[0]); break;
                case "drop": log = joined(Arrays.copyOf(log, n[0]), Arrays.copyOfRange(log, n[1], log.length)); break;
                case "fill": Arrays.fill(log, n[0], n[1], (byte) n[2]); break;
                case "copy": System.arraycopy(log, n[1], log, n[0], n[2]); break;
                case "turn": log[n[0]] ^= (byte) (1 << n[1]); break;
                case "zeros": log = Arrays.copyOf(log, log.length + n[0]); break;
                default: throw new IllegalArgumentException(step);
            }
        }
        return log;
    }

    private static byte[] joined(byte[] a, byte[] b) {
        byte[] both = Arrays.copyOf(a, a.length + b.length);
        System.arraycopy(b, 0, both, a.length, b.length);
        return both;
    }

    /** A profile with such a log and list of tables. */
    private Path profile(byte[] log, byte[] list) throws IOException {
        profile = folder.newFolder().toPath();
        Path at = profile.resolve("IndexedDB").resolve(NAME);
        Path files = profile.resolve("IndexedDB").resolve(NAME.replace(".leveldb", ".blob")).resolve("1");
        Files.createDirectories(at);
        Files.createDirectories(files);
        Files.write(files.resolve("00"), text("a picture"));
        Files.write(at.resolve("CURRENT"), text("MANIFEST-000001\n"));
        Files.write(at.resolve("MANIFEST-000001"), list);
        Files.write(at.resolve("000005.ldb"), TABLE);
        Files.write(at.resolve("LOCK"), new byte[0]);
        Files.write(at.resolve("000007.log"), log);
        return at;
    }

    private Path profile(byte[] log) throws IOException {
        return profile(log, listOf());
    }

    private static byte[] text(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }

    /** `opened` as the test has it, each question the next. */
    private class Asked implements Mend.Phone {
        private int asked = 0;

        @Override
        public boolean opened(Path folder) throws IOException {
            return opened[Math.min(asked++, opened.length - 1)];
        }
    }

    private Mend mend(Mend.Phone phone) {
        return new Mend(profile, text -> {}, phone, 300);
    }

    private Mend mend() {
        return mend(new Asked());
    }

    /** What the page asks, as `Answers` gets it. */
    private static Mend.Came asks(Mend.Answers answers, Mend mend, String when) throws Exception {
        return Mend.WORK.submit(() -> answers.asked(mend, when, ORIGIN)).get();
    }

    private Mend.Came databases() {
        return databases(Set.of());
    }

    private Mend.Came databases(Set<String> anyway) {
        return mend().databases(anyway, null).getOrDefault(NAME, new Mend.Came(0, true));
    }

    private void comes(int mended, String error) {
        Mend.Came came = databases();
        assertEquals(error, came.error);
        assertEquals(mended, came.mended);
    }

    @Test
    public void theChecksumIsLevelDbsOwn() {
        byte[] bytes = new byte[5000];
        new Random(7).nextBytes(bytes);
        for (int to = 0; to <= bytes.length; to += 501) {
            CRC32C crc = new CRC32C();
            crc.update(bytes, 0, to);
            int c = (int) crc.getValue();
            assertEquals((c >>> 15 | c << 17) + 0xa282ead8, Mend.checksum(bytes, 0, to));
        }
    }

    /** Both apps come to the same on each: desktop/tests/mend-cases.test.js. */
    @Test
    public void theDesktopAppsCases() throws Exception {
        int cases = 0;
        for (String line : Files.readAllLines(CASES)) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            String[] of = Arrays.stream(line.split("\\|")).map(String::trim).toArray(String[]::new);
            // The logs, the oldest first: "000007.log // 000008.log".
            String[] hows = of[1].split("//");
            byte[][] logs = new byte[hows.length][];
            byte[] log = new byte[0];
            for (int n = 0; n < logs.length; n++) log = joined(log, logs[n] = made(hows[n].trim()));
            StringBuilder digest = new StringBuilder();
            for (byte b : MessageDigest.getInstance("SHA-256").digest(log)) digest.append(String.format("%02x", b));
            assertEquals(of[0] + ": the same log", of[3], digest.substring(0, 16));
            byte[] list = made(of[2]);
            Path at = profile(logs[0], list);
            for (int n = 1; n < logs.length; n++) Files.write(log(at, n), logs[n]);
            Mend.Came came = databases();
            assertNull(of[0], came.error);
            assertEquals(of[0], of[4], came.mended + (came.whole ? " whole" : " left") + (mend().stateOf(NAME).back > 0 ? " back" : ""));
            byte[] nowList = Files.readAllBytes(at.resolve("MANIFEST-000001"));
            String[] stay = of[5].split("//");
            assertEquals(of[0], logs.length, stay.length);
            for (int n = 0; n < logs.length; n++) {
                String is = stay[n].trim();
                assertArrayEquals(of[0], is.matches("\\d+") ? Arrays.copyOf(logs[n], Integer.parseInt(is)) : made(is), Files.readAllBytes(log(at, n)));
            }
            assertEquals(of[0], of[6], String.valueOf(nowList.length));
            assertArrayEquals(of[0], Arrays.copyOf(list, nowList.length), nowList);
            // Nothing is left to mend.
            assertEquals(of[0], 0, databases().mended);
            cases++;
        }
        assertTrue(String.valueOf(cases), cases >= 40);
    }

    /** What LevelDB reads of `log` as it opens it, each write of it; null where it takes it for damaged. An end that isn't whole is none to it. */
    private static List<String> opens(byte[] log) {
        List<String> all = new ArrayList<>();
        ByteArrayOutputStream parts = null;
        ByteBuffer bytes = ByteBuffer.wrap(log).order(ByteOrder.LITTLE_ENDIAN);
        for (int at = 0; ; ) {
            int block = at + BLOCK - at % BLOCK;
            int end = Math.min(block, log.length);
            if (end - at < 7) {
                if (block > log.length) return all;
                at = block;
                continue;
            }
            int to = at + 7 + (bytes.getShort(at + 4) & 0xffff);
            int kind = log[at + 6];
            if (to > end) return block <= log.length ? null : all;
            if (kind == 0 && to == at + 7) {
                if (parts != null) return null;
                at = block;
                continue;
            }
            if (Mend.checksum(log, at + 6, to) != bytes.getInt(at) || kind > 2 != (parts != null)) return null;
            if (parts == null) parts = new ByteArrayOutputStream();
            parts.write(log, at + 7, to - at - 7);
            at = to;
            if (kind != 1 && kind != 4) continue;
            all.add(new String(parts.toByteArray(), StandardCharsets.ISO_8859_1));
            parts = null;
        }
    }

    /** What a session wrote whole behind `on`: not its last where that was cut off. */
    private static List<String> whole(String steps, byte[] on) {
        if (steps.isEmpty()) return new ArrayList<>();
        List<String> all = opens(made(steps.split(";")[0], on));
        return all.subList(opens(on).size(), all.size() - (steps.contains("cut") ? 1 : 0));
    }

    /** What comes of the start, as the cases say it; whoever uses the app reads then what is told. */
    private String starts() throws IOException {
        Mend.Came came = databases();
        assertNull(came.error);
        String is = came.mended + (came.whole ? " whole" : " left") + (mend().stateOf(NAME).back > 0 ? " back" : "");
        mend().told(NAME, mend().stateOf(NAME).back);
        return is;
    }

    /** The `n`th log, from the oldest. */
    private static Path log(Path at, int n) {
        return at.resolve(String.format(Locale.ROOT, "%06d.log", 7 + n));
    }

    /** Whatever the damage was, all that is written after the mending is there at each later start: desktop/tests/mend-lives.test.js. */
    @Test
    public void theDesktopAppsLives() throws Exception {
        int lives = 0;
        for (String line : Files.readAllLines(LIVES)) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            String[] of = Arrays.stream(line.split("\\|", -1)).map(String::trim).toArray(String[]::new);
            String[] stored = of[1].split("//", -1);
            String[] damage = of[2].split("//", -1);
            byte[] list = made(of[3] + "; " + of[4]);
            // Each log, the oldest first, and the list last.
            List<byte[]> now = new ArrayList<>();
            byte[] all = new byte[0];
            for (int n = 0; n < stored.length; n++) {
                now.add(made(stored[n] + "; " + (n < damage.length ? damage[n] : "")));
                all = joined(all, now.get(n));
            }
            StringBuilder digest = new StringBuilder();
            for (byte b : MessageDigest.getInstance("SHA-256").digest(joined(all, list))) digest.append(String.format("%02x", b));
            assertEquals(line, of[9], digest.substring(0, 16));
            Path at = profile(now.get(0), list);
            Path listFile = at.resolve("MANIFEST-000001");
            for (int n = 1; n < now.size(); n++) Files.write(log(at, n), now.get(n));
            assertEquals(line, of[10], starts());
            String[] stay = of[11].split("//");
            for (int n = 0; n < now.size(); n++) {
                byte[] then = Files.readAllBytes(log(at, n));
                assertArrayEquals(line, Arrays.copyOf(now.get(n), Integer.parseInt(stay[n].trim())), then);
                now.set(n, then);
            }
            byte[] nowList = Files.readAllBytes(listFile);
            assertArrayEquals(line, Arrays.copyOf(list, Integer.parseInt(of[12])), nowList);
            lives++;
            if (!of[10].contains("left")) {
                List<String> writes = new ArrayList<>();
                for (byte[] log : now) writes.addAll(opens(log));
                List<String> edits = new ArrayList<>(opens(nowList));
                for (String[] session : new String[][] { { "", "" }, { of[5], of[6] }, { of[7], of[8] }, { "", "" } }) {
                    if (session[0].startsWith("new; ")) {
                        now.add(new byte[0]);
                        session[0] = session[0].substring(5);
                    }
                    int last = now.size() - 1;
                    writes.addAll(whole(session[0], now.get(last)));
                    edits.addAll(whole(session[1], nowList));
                    now.set(last, made(session[0], now.get(last)));
                    nowList = made(session[1], nowList);
                    Files.write(log(at, last), now.get(last));
                    Files.write(listFile, nowList);
                    boolean isCut = (session[0] + session[1]).contains("cut");
                    assertEquals(line, (isCut ? 1 : 0) + " whole", starts());
                    List<String> found = new ArrayList<>();
                    for (int n = 0; n <= last; n++) {
                        byte[] then = Files.readAllBytes(log(at, n));
                        if (!isCut) assertArrayEquals(line, now.get(n), then);
                        now.set(n, then);
                        found.addAll(opens(then));
                    }
                    assertEquals(line, writes, found);
                    assertEquals(line, edits, opens(nowList = Files.readAllBytes(listFile)));
                }
            }
            delete(profile);
        }
        assertTrue(String.valueOf(lives), lives >= 200);
    }

    @Test
    public void aCutThatIsntMadeAfterAllSaysNothingOfALoss() throws IOException {
        byte[][] logs = several();
        Path at = profile(logs[0]);
        // Something opens it just before the cut.
        opened = new boolean[] { false, true };
        Mend.Came came = databases(Set.of(NAME));
        opened = new boolean[] { false };
        assertTrue(came.error == null && came.mended == 0 && !came.whole);
        assertArrayEquals(logs[0], Files.readAllBytes(at.resolve("000007.log")));
        assertEquals("", mend().stateOf(NAME).toString());
        comes(1, null);
        assertTrue(mend().stateOf(NAME).back > 0);
    }

    @Test
    public void whatOthersChoseBehindABrokenWriteIsNeverTaken() throws IOException {
        byte[] before = written(new byte[0], "1:3:500", "4:1:40000");
        byte[] broken = written(before, "5:4:50000");
        for (int at = before.length + 20; at < broken.length - 1_000; at += 487) {
            for (String planted : new String[] { "5:1:300", "5:1:40000", "9:1:300", "6:0:20" }) {
                byte[] log = Arrays.copyOf(written(Arrays.copyOf(broken, at), planted), broken.length - 10);
                String when = at + ", " + planted;
                Mend.Reading is = first(log);
                assertEquals(when, before.length, is.until);
                assertTrue(when, is.back || planted.endsWith("40000") && at + 40_000 > broken.length - 100);
            }
        }
        // Without one it is a write that failed, and nothing is said.
        for (int at = before.length + 1; at < broken.length; at += 211) assertFalse(String.valueOf(at), first(Arrays.copyOf(broken, at)).back);
    }

    @Test
    public void aLogCutAnywhereEndsAfterItsLastWholeRecord() {
        List<Integer> ends = new ArrayList<>();
        byte[] log = logOf(ends, SIZES);
        assertEquals(log.length, first(log).until);
        for (int at = 0; at <= log.length; at += at % BLOCK < 60 || at % BLOCK > BLOCK - 60 ? 1 : 97) {
            int kept = first(Arrays.copyOf(log, at)).until;
            int before = 0;
            for (int end : ends) if (end <= at) before = end;
            // The zeros at a block's end may stay with it.
            assertTrue(at + ": " + kept + ", not " + before, kept == before || kept == at && at - before < 7);
        }
    }

    @Test
    public void zerosAtTheEndStayOnlyWhereTheyFillABlockUp() {
        int more = 7 + write(1, 1, 30_000).length - 30_000;
        // The last leaves three bytes of its block.
        for (int size : new int[] { 13, 700, BLOCK - more - 3 }) {
            byte[] log = write(1, 1, size);
            ByteArrayOutputStream all = new ByteArrayOutputStream();
            lay(all, log);
            int end = all.size();
            for (int zeros : new int[] { 1, 3, 6, 7, 100, BLOCK, 3 * BLOCK }) {
                Mend.Reading is = first(Arrays.copyOf(all.toByteArray(), end + zeros));
                boolean fills = BLOCK - end % BLOCK < 7 && zeros <= BLOCK - end % BLOCK;
                assertEquals(size + ", " + zeros, fills ? end + zeros : end, is.until);
                assertEquals(size + ", " + zeros, !fills, is.back);
            }
        }
    }

    @Test
    public void onlyWhatHasNoSuchCallMayFailToSyncAFolder() {
        for (String says : new String[] { "Invalid argument", "Operation not supported", "Operation not supported on transport endpoint", "Not supported" }) assertTrue(says, Mend.isUnknown(new IOException(says)));
        for (String says : new String[] { "Input/output error", "No space left on device", "Permission denied", "Force failed", null }) assertFalse(says, Mend.isUnknown(new IOException(says)));
    }

    @Test
    public void behindABitThatTurnedNothingIsTakenForSure() {
        List<Integer> ends = new ArrayList<>();
        byte[] log = logOf(ends, 3_000, 200, 20, 700);
        for (int bit = ends.get(0) * 8; bit < log.length * 8; bit++) {
            log[bit >> 3] ^= (byte) (1 << (bit & 7));
            assertTrue(String.valueOf(bit / 8), first(log).back);
            log[bit >> 3] ^= (byte) (1 << (bit & 7));
        }
    }

    @Test
    public void aHealthyProfileIsntWrittenTo() throws IOException {
        Path at = profile(logOf(new ArrayList<>(), SIZES));
        FileTime then = FileTime.fromMillis(1_000_000);
        for (File file : at.toFile().listFiles()) Files.setLastModifiedTime(file.toPath(), then);
        comes(0, null);
        for (File file : at.toFile().listFiles()) assertEquals(then, Files.getLastModifiedTime(file.toPath()));
        assertFalse(Files.exists(profile.resolve("Mending")));
        // Nor one where nothing is stored yet, or that isn't there.
        for (File file : at.toFile().listFiles()) if (!file.getName().equals("LOCK")) Files.delete(file.toPath());
        comes(0, null);
        assertFalse(Files.exists(profile.resolve("Mending")));
        profile = profile.resolve("nowhere");
        comes(0, null);
    }

    @Test
    public void aTableThatIsMissingOrDamagedIsntUnderstood() throws IOException {
        Object[][] damages = {
            { "000005.ldb", null }, { "000005.ldb", new byte[0] }, { "000005.ldb", Arrays.copyOfRange(TABLE, 1, TABLE.length) }, { "000005.ldb", new byte[TABLE.length] },
            { "000007.log", null }, { "MANIFEST-000001", null },
            // Something newer than is known here.
            { "MANIFEST-000001", made("writes 10:1:13") },
        };
        for (Object[] damage : damages) {
            String name = (String) damage[0];
            Path at = profile(logOf(new ArrayList<>(), SIZES));
            if (damage[1] == null) Files.delete(at.resolve(name));
            else Files.write(at.resolve(name), (byte[]) damage[1]);
            Mend.Came came = databases();
            assertTrue(name, came.error == null && !came.whole && came.mended == 0);
            for (File file : at.toFile().listFiles()) if (file.getName().endsWith(".log")) assertArrayEquals(name, logOf(new ArrayList<>(), SIZES), Files.readAllBytes(file.toPath()));
        }
        // By its old name it is as good.
        Path at = profile(logOf(new ArrayList<>(), SIZES));
        Files.move(at.resolve("000005.ldb"), at.resolve("000005.sst"));
        assertTrue(databases().whole);
    }

    @Test
    public void aLogThatGoesAsItIsReadIsNoDamageAndNoFaultOfTheDisk() throws IOException {
        Path at = profile(logOf(new ArrayList<>(), SIZES));
        Files.createSymbolicLink(at.resolve("000009.log"), Paths.get("gone"));
        comes(0, Mend.LATER);
        assertArrayEquals(logOf(new ArrayList<>(), SIZES), Files.readAllBytes(at.resolve("000007.log")));
    }

    @Test
    public void whatIsInTheWayForGoodIsOpenedAtThePersonsWord() throws IOException {
        byte[] torn = Arrays.copyOf(logOf(new ArrayList<>(), SIZES), 150_000);
        Path at = profile(torn);
        opened = new boolean[] { true };
        comes(0, Mend.LATER);
        Mend.Came came = databases(Set.of(NAME));
        assertNull(came.error);
        assertFalse(came.whole);
        assertArrayEquals(torn, Files.readAllBytes(at.resolve("000007.log")));
        // Free again, it is mended as ever.
        opened = new boolean[] { false };
        assertTrue(databases(Set.of(NAME)).whole);
    }

    @Test
    public void whatSomethingHasOpenIsLeft() throws IOException {
        byte[] torn = Arrays.copyOf(logOf(new ArrayList<>(), SIZES), 150_000);
        for (boolean[] open : new boolean[][] { { true }, { false, true } }) {
            Path at = profile(torn);
            opened = open;
            comes(0, Mend.LATER);
            assertArrayEquals(torn, Files.readAllBytes(at.resolve("000007.log")));
        }
        // It let go in time.
        profile(torn);
        opened = new boolean[] { true, true, false };
        comes(1, null);
    }

    private static Mend.Reading first(byte[] log) {
        return Mend.Reading.of(log);
    }

    /** A log with two starts behind a broken write, the last of them damaged; and what stays of it. */
    private static byte[][] several() {
        byte[] before = written(new byte[0], "1:3:500", "4:1:40000");
        byte[] torn = written(before, "5:4:20000");
        byte[] log = written(Arrays.copyOf(torn, torn.length - 9_000), "5:1:900", "6:1:50", "5:2:800", "7:1:9000", "8:1:700");
        int at = log.length - 700 - 7 - 5_000;
        Arrays.fill(log, at, at + 90, (byte) 0xa7);
        return new byte[][] { log, before };
    }

    private static void delete(Path at) throws IOException {
        if (Files.isDirectory(at)) for (File file : at.toFile().listFiles()) delete(file.toPath());
        Files.deleteIfExists(at);
    }

    @Test
    public void aBigDamagedLogIsReadInTheTimeItsSizeTakes() throws IOException {
        byte[] log = Arrays.copyOf(written(new byte[0], "1:3:500", "4:1:9000", "5:4:20000"), 25_000);
        String[] writes = new String[2_000];
        for (int n = 0; n < writes.length; n++) writes[n] = 5 + n + ":1:" + (1_900 + n % 200);
        byte[] real = written(log, writes);
        byte[] odd = Arrays.copyOf(log, 4_000_000);
        long x = 7;
        for (int at = log.length; at < odd.length; at++) odd[at] = (byte) ((x = x * 48_271 % 2_147_483_647) % 3);
        for (byte[] each : new byte[][] { real, odd }) {
            // From the disk, in pieces, as the app does.
            Path at = folder.newFile().toPath();
            Files.write(at, each);
            long from = System.nanoTime();
            try (Mend.Bytes bytes = new Mend.Bytes(at)) {
                assertEquals(first(each).until, Mend.Reading.of(bytes).until);
            }
            long took = (System.nanoTime() - from) / 1_000_000;
            assertTrue(took + " ms", took < 6_000);
        }
    }

    @Test
    public void aLogOfZerosAloneIsADamage() throws IOException {
        Path at = profile(new byte[9_000]);
        Mend.Came came = databases();
        assertTrue(came.mended == 1 && came.whole && mend().stateOf(NAME).back > 0);
        assertEquals(0, Files.size(at.resolve("000007.log")));
    }

    @Test
    public void aLogBehindADamageGoesWithItAndOneNotNeededSaysNothing() throws IOException {
        List<Integer> ends = new ArrayList<>();
        byte[] log = logOf(ends, SIZES);
        byte[] hit = log.clone();
        Arrays.fill(hit, ends.get(1) - 9_000, ends.get(1) - 4_000, (byte) 0xa7);
        Path at = profile(hit);
        byte[] old = log.clone();
        Arrays.fill(old, 0, 9_000, (byte) 0xa7);
        Files.write(at.resolve("000003.log"), old);
        byte[] later = written(new byte[0], "8:1:60", "9:1:80");
        Files.write(at.resolve("000009.log"), later);
        Mend.Came came = databases();
        assertTrue(came.mended == 2 && came.whole && mend().stateOf(NAME).back > 0);
        assertArrayEquals(old, Files.readAllBytes(at.resolve("000003.log")));
        assertEquals((long) ends.get(0), Files.size(at.resolve("000007.log")));
        assertEquals(0, Files.size(at.resolve("000009.log")));
    }

    /** The app ends here. */
    private static final class Ended extends Error {}

    /** Mends, and ends before step `steps`: each question whether the database is open, and each thing told of it, as one goes before each cut and one comes after it. Whether it came to its end. */
    private boolean mendedIn(int steps) {
        int[] at = { 0 };
        Runnable step = () -> {
            if (++at[0] == steps) throw new Ended();
        };
        try {
            Mend.Came came = new Mend(profile, text -> step.run(), new Mend.Phone() {
                @Override
                public boolean opened(Path folder) {
                    step.run();
                    return false;
                }
            }, 300).databases(Set.of(), null).get(NAME);
            assertNull(came.error);
            return true;
        } catch (Ended e) {
            return false;
        }
    }

    /** What is stored in `at`. */
    private static String stored(Path at) throws IOException {
        StringBuilder is = new StringBuilder();
        String[] names = at.toFile().list((folder, name) -> name.matches("MANIFEST-.*|.*\\.log"));
        Arrays.sort(names);
        for (String each : names) is.append(each).append(' ').append(Arrays.hashCode(Files.readAllBytes(at.resolve(each)))).append(' ');
        return is.toString();
    }

    @Test
    public void anEndBetweenTwoCutsLeavesNoMixtureThatReadsAsWhole() throws IOException {
        List<Integer> ends = new ArrayList<>();
        byte[] log = logOf(ends, SIZES);
        byte[] hit = log.clone();
        Arrays.fill(hit, ends.get(1) - 9_000, ends.get(1) - 4_000, (byte) 0xa7);
        byte[] torn = Arrays.copyOf(log, log.length - 90);
        byte[] second = written(new byte[0], "8:1:60", "9:1:80");
        byte[] third = written(new byte[0], "10:1:70", "11:1:90");
        byte[] list = listOf(60, 80);
        byte[][][] all = {
            { hit, second }, { hit, Arrays.copyOf(second, second.length - 9) }, { torn, Arrays.copyOf(second, second.length - 9) }, { torn, second },
            { hit, second, third }, { torn, second, Arrays.copyOf(third, third.length - 9) }, { hit, Arrays.copyOf(second, second.length - 9), third }, { torn, Arrays.copyOf(second, second.length - 9), Arrays.copyOf(third, third.length - 9) },
            { several()[0], second, third },
        };
        int stops = 0;
        for (int which = 0; which < all.length; which++) for (byte[] its : new byte[][] { list, Arrays.copyOf(list, list.length - 5) }) {
            String right = null;
            // Without an end first, then before each step.
            for (int steps = 0; ; steps++) {
                Path at = profile(all[which][0], its);
                for (int n = 1; n < all[which].length; n++) Files.write(at.resolve(n == 1 ? "000009.log" : "000011.log"), all[which][n]);
                boolean isDone = mendedIn(steps);
                String when = "logs " + which + ", ended before step " + steps;
                if (!isDone) {
                    stops++;
                    assertTrue(when, databases().whole);
                }
                boolean isLost = mend().stateOf(NAME).back > 0;
                String is = stored(at);
                if (right == null) right = is;
                assertEquals(when, right, is);
                assertTrue(when, isLost || which > 0 && which != 4);
                delete(profile);
                if (isDone && steps > 0) break;
            }
        }
        assertTrue(String.valueOf(stops), stops > 60);
    }

    @Test
    public void whatIsntUnderstoodIsOpenedAsItIs() throws IOException {
        byte[] log = logOf(new ArrayList<>(), SIZES);
        byte[] list = listOf(60, 80);
        list[60] ^= 4;
        Object[][] damages = { { "MANIFEST-000001", list }, { "CURRENT", text("something newer") } };
        for (Object[] damage : damages) {
            String name = (String) damage[0];
            // A log cut short beside it, which isn't touched either.
            byte[] torn = Arrays.copyOf(log, 150_000);
            Path at = profile(torn);
            Files.write(at.resolve(name), (byte[]) damage[1]);
            // Not while something has it open.
            opened = new boolean[] { true };
            comes(0, Mend.LATER);
            opened = new boolean[] { false };
            comes(0, null);
            assertFalse(name, databases().whole);
            assertArrayEquals(name, (byte[]) damage[1], Files.readAllBytes(at.resolve(name)));
            assertArrayEquals(name, torn, Files.readAllBytes(at.resolve("000007.log")));
        }
    }

    @Test
    public void theListOfTablesIsntCutWhereATableItThenNamesIsntThereInFull() throws IOException {
        byte[] list = listOf(60, 80);
        byte[] cut = Arrays.copyOf(list, list.length - 5);
        for (byte[] table : new byte[][] { TABLE, null, Arrays.copyOf(TABLE, TABLE.length - 1), joined(TABLE, new byte[1]), joined(new byte[1], Arrays.copyOf(TABLE, TABLE.length - 1)) }) {
            Path at = profile(logOf(new ArrayList<>(), SIZES), cut);
            if (table == null) Files.delete(at.resolve("000005.ldb"));
            else Files.write(at.resolve("000005.ldb"), table);
            Mend.Came came = databases();
            assertNull(came.error);
            assertEquals(table == TABLE, came.whole);
            assertEquals(table == TABLE ? 1 : 0, came.mended);
            assertEquals(table == TABLE, Files.size(at.resolve("MANIFEST-000001")) < cut.length);
        }
    }

    /** A file that is read as `reads` says, the n-th time from 0 on. */
    private interface Reads {
        Mend.Bytes read(Path file, int n) throws IOException;
    }

    @Test
    public void aReadThatFailsComesShortOrDiffersIsNoDamage() throws IOException {
        byte[] whole = logOf(new ArrayList<>(), SIZES);
        byte[] torn = Arrays.copyOf(whole, 150_000);
        byte[] other = torn.clone();
        other[120_000] ^= 1;
        Map<String, Reads> ways = new HashMap<>();
        for (int which = 0; which < 3; which++) {
            int bad = which;
            ways.put("fails at look " + which, (file, n) -> {
                if (n == bad) throw new IOException("Input/output error");
                return new Mend.Bytes(file);
            });
            ways.put("comes short at look " + which, (file, n) -> {
                Mend.Bytes bytes = new Mend.Bytes(file);
                if (n != bad) return bytes;
                byte[] all = Files.readAllBytes(file);
                Files.write(file, Arrays.copyOf(all, all.length / 4));
                try {
                    // As far as it goes, and then no more.
                    assertEquals(all[0], bytes.at(0));
                } catch (UncheckedIOException e) {
                    throw e.getCause();
                } finally {
                    Files.write(file, all);
                }
                return bytes;
            });
        }
        // Others than before: the same place to cut, or none.
        ways.put("differs", (file, n) -> n < 2 ? new Mend.Bytes(file) : new Mend.Bytes(other));
        ways.put("is longer", (file, n) -> n < 2 ? new Mend.Bytes(file) : new Mend.Bytes(whole));
        ways.put("is shorter", (file, n) -> n < 2 ? new Mend.Bytes(file) : new Mend.Bytes(Arrays.copyOf(torn, 149_000)));
        // Nor is what isn't understood opened for a list that was read wrong.
        byte[] wrong = listOf();
        wrong[10] ^= 1;
        ways.put("is damaged at look 1", (file, n) -> n == 1 ? new Mend.Bytes(file.endsWith("000007.log") ? other : wrong) : new Mend.Bytes(file));
        for (Map.Entry<String, Reads> way : ways.entrySet()) for (String name : new String[] { "000007.log", "MANIFEST-000001" }) {
            // Differing is only laid out for the log.
            if (name.startsWith("M") && !way.getKey().contains("look")) continue;
            Path at = profile(torn);
            int[] n = { 0 };
            Mend.Came came = mend(new Asked() {
                @Override
                public Mend.Bytes read(Path file) throws IOException {
                    return file.endsWith(name) ? way.getValue().read(file, n[0]++) : new Mend.Bytes(file);
                }
            }).databases(Set.of(), null).get(NAME);
            String when = name + " " + way.getKey();
            assertEquals(when, way.getKey().contains("look") && !way.getKey().contains("damaged") ? Mend.UNREAD : Mend.LATER, came.error);
            assertArrayEquals(when, torn, Files.readAllBytes(at.resolve("000007.log")));
            assertEquals(when, "", mend().stateOf(NAME).toString());
            comes(1, null);
        }
    }

    @Test
    public void aLogWrittenToJustBeforeTheCutIsLeft() throws IOException {
        byte[] log = logOf(new ArrayList<>(), SIZES);
        Path at = profile(several()[0]);
        Mend.Came came = mend(new Mend.Phone() {
            private int asked = 0;

            @Override
            public boolean opened(Path folder) throws IOException {
                if (++asked == 2) Files.write(at.resolve("000007.log"), log);
                return false;
            }
        }).databases(Set.of(), null).get(NAME);
        assertEquals(Mend.LATER, came.error);
        assertArrayEquals(log, Files.readAllBytes(at.resolve("000007.log")));
        assertEquals("", mend().stateOf(NAME).toString());
    }

    @Test
    public void aLogReadInTheMiddleOfAWriteIsWellOnceItIsReadAgain() throws IOException {
        byte[] log = logOf(new ArrayList<>(), SIZES);
        Path at = profile(Arrays.copyOf(log, 150_000));
        Mend.Came came = mend(folder -> {
            Files.write(at.resolve("000007.log"), log);
            return true;
        }).databases(Set.of(), null).get(NAME);
        assertTrue(came.error == null && came.whole && came.mended == 0);
    }

    @Test
    public void aCutThatFailsLeavesWhatTheNextStartMends() throws IOException {
        byte[] first = several()[0];
        byte[] second = written(new byte[0], "8:1:60", "9:1:80");
        for (int fails = 0; fails < 2; fails++) for (boolean isCut : new boolean[] { false, true }) for (String why : new String[] { "No space left on device", "Input/output error" }) {
            Path at = profile(first);
            Files.write(at.resolve("000009.log"), second);
            int[] cuts = { 0 };
            int bad = fails;
            Mend.Came came = mend(new Asked() {
                @Override
                public void cut(Path log, int until) throws IOException {
                    if (cuts[0]++ != bad) {
                        super.cut(log, until);
                        return;
                    }
                    // It may have come as far as the file and not to the disk.
                    if (isCut) super.cut(log, until);
                    throw new IOException(why);
                }
            }).databases(Set.of(), null).get(NAME);
            String when = fails + " " + isCut + " " + why;
            assertEquals(when, why.startsWith("No") ? Mend.FULL : Mend.UNREAD, came.error);
            // Said where something went, and only there.
            assertEquals(when, fails > 0 || isCut, mend().stateOf(NAME).back > 0);
            assertTrue(when, databases().whole);
            assertTrue(when, mend().stateOf(NAME).back > 0);
            assertArrayEquals(when, several()[1], Files.readAllBytes(at.resolve("000007.log")));
            assertEquals(when, 0, Files.size(at.resolve("000009.log")));
        }
    }

    @Test
    public void thatTheAccountLeftIsNotedOnAFullDiskTooOnceACacheMadeRoom() throws Exception {
        for (boolean isCached : new boolean[] { true, false }) for (String why : new String[] { "No space left on device", "Input/output error" }) {
            profile(logOf(new ArrayList<>(), SIZES));
            boolean[] isFull = { true };
            Mend mend = mend(new Asked() {
                @Override
                public void write(Path file, byte[] says) throws IOException {
                    if (isFull[0]) throw new IOException(why);
                    super.write(file, says);
                }

                @Override
                public boolean makesRoom() {
                    isFull[0] = !isCached;
                    return isCached;
                }
            });
            boolean is = isCached && why.startsWith("No");
            Mend.Answers answers = new Mend.Answers();
            assertEquals(is ? null : why.startsWith("No") ? Mend.FULL : Mend.UNREAD, asks(answers, mend, "mendGone a").error);
            assertEquals(is ? "a" : null, asks(answers, mend(), "mendStart").out);
        }
    }

    @Test
    public void thatTheAccountLeftIsNotedOnAFullDiskInTheRoomKeptForIt() throws Exception {
        profile(logOf(new ArrayList<>(), SIZES));
        Path spare = profile.resolve("Mending/room");
        // One of before was cut short by a full disk.
        Files.createDirectories(spare.getParent());
        Files.write(spare, new byte[0]);
        Mend.Answers answers = new Mend.Answers();
        answers.beforeStart(mend(), 10_000);
        assertNull(asks(answers, mend(), "mendLost").error);
        assertEquals(16_384, Files.size(spare));
        Mend full = mend(new Asked() {
            @Override
            public void write(Path file, byte[] says) throws IOException {
                // As a full disk does, the file is there and empty.
                Files.write(file, Files.exists(spare) ? new byte[0] : says);
                if (Files.exists(spare)) throw new IOException("No space left on device");
            }
        });
        assertNull(asks(answers, full, "mendLeaves a").error);
        assertFalse(Files.exists(spare));
        assertEquals("a", asks(answers, mend(), "mendStart").out);
        // Nor is one left that has no room.
        Mend none = mend(new Asked() {
            @Override
            public void write(Path file, byte[] says) throws IOException {
                Files.write(file, new byte[0]);
                throw new IOException("No space left on device");
            }
        });
        none.keepSpare();
        assertFalse(Files.exists(spare));
        assertFalse(Files.exists(spare.resolveSibling("room.new")));
    }

    @Test
    public void whatIsNotedAndCantBeReadIsSaidToBeUnclear() throws Exception {
        profile(logOf(new ArrayList<>(), SIZES));
        Path state = profile.resolve("Mending").resolve(NAME);
        Files.createDirectories(state.getParent());
        Files.write(state, new byte[20]);
        Mend.Answers answers = new Mend.Answers();
        assertEquals("", asks(answers, mend(), "mendStart").out);
        assertNull(asks(answers, mend(), "mendStays").error);
        assertNull(asks(answers, mend(), "mendStart").out);
    }

    @Test
    public void aCacheGoesWithItsFoldersKept() throws IOException {
        Path cache = folder.newFolder().toPath();
        assertFalse(Mend.deletes(cache.toFile()));
        assertFalse(Mend.deletes(cache.resolve("none").toFile()));
        Files.createDirectories(cache.resolve("Default/js"));
        Files.write(cache.resolve("Default/js/a_0"), new byte[100]);
        assertTrue(Mend.deletes(cache.toFile()));
        assertTrue(Files.isDirectory(cache.resolve("Default/js")));
        assertFalse(Files.exists(cache.resolve("Default/js/a_0")));
    }

    @Test
    public void whatIsToBeToldIsNotedBeforeTheCutAndStaysUntilItIsRead() throws IOException {
        Path at = profile(several()[0]);
        // Where it can't be noted, nothing is cut.
        Path states = profile.resolve("Mending");
        Files.write(states, text("in the way"));
        comes(0, Mend.UNREAD);
        assertArrayEquals(several()[0], Files.readAllBytes(at.resolve("000007.log")));
        Files.delete(states);
        // The app ends right after the cut.
        try {
            mend(new Asked() {
                @Override
                public void cut(Path log, int until) throws IOException {
                    super.cut(log, until);
                    throw new Ended();
                }
            }).databases(Set.of(), null);
            throw new AssertionError("it goes on");
        } catch (Ended e) {
            // As it should.
        }
        long back = mend().stateOf(NAME).back;
        assertTrue(back > 0);
        for (int start = 0; start < 3; start++) {
            comes(0, null);
            assertEquals(back, mend().stateOf(NAME).back);
        }
        // What was read of was another loss.
        mend().told(NAME, back - 1);
        assertEquals(back, mend().stateOf(NAME).back);
        mend().told(NAME, back);
        assertFalse(Files.exists(states.resolve(NAME)));
        comes(0, null);
        assertEquals(0, mend().stateOf(NAME).back);
        // Not as it is written here: it may have said that the account left, and
        // nothing is known of a loss.
        Files.write(states.resolve(NAME), text("back x\nputs"));
        assertEquals("", mend().stateOf(NAME).out);
        assertEquals(0, mend().stateOf(NAME).back);
    }

    @Test
    public void twoStartsAtOnceMendItOnce() throws Exception {
        for (int round = 0; round < 20; round++) {
            Path at = profile(several()[0]);
            CyclicBarrier both = new CyclicBarrier(2);
            int[] mended = new int[2];
            Thread[] starts = new Thread[2];
            for (int n = 0; n < 2; n++) {
                int which = n;
                starts[n] = new Thread(() -> {
                    try {
                        both.await();
                        Mend.Came came = databases();
                        mended[which] = came.error == null && came.whole ? came.mended : -9;
                    } catch (Exception e) {
                        mended[which] = -99;
                    }
                });
                starts[n].start();
            }
            for (Thread each : starts) each.join();
            assertEquals(1, mended[0] + mended[1]);
            assertTrue(mend().stateOf(NAME).back > 0);
            assertArrayEquals(several()[1], Files.readAllBytes(at.resolve("000007.log")));
        }
    }

    @Test
    public void whatIsNotedAndCantBeReadJustNowIsntTakenForNothing() throws Exception {
        byte[][] ways = several();
        Path log = profile(ways[0]).resolve("000007.log");
        // A folder in its place can't be read as a file, whoever asks.
        Path state = profile.resolve("Mending").resolve(NAME);
        Files.createDirectories(state);
        comes(0, Mend.UNREAD);
        assertArrayEquals(ways[0], Files.readAllBytes(log));
        Mend.Answers answers = new Mend.Answers();
        answers.beforeStart(mend(), 10_000);
        assertEquals(Mend.UNREAD, asks(answers, mend(), "mendStart").error);
        assertEquals(Mend.UNREAD, asks(answers, mend(), "mendGone a").error);
        // At the person's word it is opened all the same.
        assertNull(databases(Set.of(NAME)).error);
        assertNull(asks(answers, mend(), "mendAnyway").error);
        assertNull(asks(answers, mend(), "mendStart").error);
        Files.delete(state);
        comes(1, null);
        assertArrayEquals(ways[1], Files.readAllBytes(log));
        // Where it can't be told what is there, that holds for all.
        File all = profile.resolve("IndexedDB").toFile();
        assertTrue(all.setReadable(false));
        Map<String, Mend.Came> came = mend().databases(Set.of(), null);
        assertTrue(all.setReadable(true));
        assertEquals(Mend.UNREAD, came.get(Mend.ANY).error);
    }

    @Test
    public void eachServersDatabaseIsMendedByItself() throws IOException {
        byte[] torn = Arrays.copyOf(logOf(new ArrayList<>(), SIZES), 150_000);
        Path at = profile(torn);
        String other = Mend.nameOf("https://other.example:8443");
        Path there = at.resolveSibling(other);
        Files.createDirectories(there);
        for (File file : at.toFile().listFiles()) Files.copy(file.toPath(), there.resolve(file.getName()));
        Mend mend = mend(folder -> folder.equals(at));
        Map<String, Mend.Came> came = mend.databases(Set.of(), null);
        assertEquals(Mend.LATER, came.get(NAME).error);
        assertTrue(came.get(other).mended == 1 && came.get(other).whole);
        assertArrayEquals(torn, Files.readAllBytes(at.resolve("000007.log")));
        // The person's word is for the one they are on.
        assertEquals(Mend.LATER, mend.databases(Set.of(other), NAME).get(NAME).error);
        assertEquals(Set.of(other), mend.databases(Set.of(), other).keySet());
    }

    @Test
    public void whateverFailsInTheMendingNothingCountsAsWhole() throws Exception {
        byte[] torn = Arrays.copyOf(logOf(new ArrayList<>(), SIZES), 150_000);
        for (Throwable fault : new Throwable[] { new IllegalStateException("a mistake"), new OutOfMemoryError(), new StackOverflowError(), new AssertionError() }) {
            Path at = profile(torn);
            boolean[] fails = { true };
            Mend mend = mend(folder -> {
                if (!fails[0]) return false;
                if (fault instanceof Error) throw (Error) fault;
                throw (RuntimeException) fault;
            });
            Mend.Answers answers = new Mend.Answers();
            answers.beforeStart(mend, 10_000);
            assertEquals(fault.toString(), Mend.UNREAD, asks(answers, mend, "mendStart").error);
            assertEquals(fault.toString(), Mend.UNREAD, asks(answers, mend, "mendAgain").error);
            assertArrayEquals(torn, Files.readAllBytes(at.resolve("000007.log")));
            // Nor is anybody locked out by it.
            asks(answers, mend, "mendAnyway");
            Mend.Came came = asks(answers, mend, "mendStart");
            assertTrue(fault.toString(), came.error == null && !came.whole);
            fails[0] = false;
            came = asks(answers, mend, "mendAgain");
            assertTrue(fault.toString(), came.error == null && came.whole && came.mended == 1);
        }
    }

    @Test
    public void theStartWaitsNoLongerThanItSaysAndThePageGetsWhatCameOfIt() throws Exception {
        Path at = profile(several()[0]);
        CountDownLatch goes = new CountDownLatch(1);
        Mend mend = mend(folder -> {
            try {
                goes.await(30, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                throw new IOException(e);
            }
            return false;
        });
        Mend.Answers answers = new Mend.Answers();
        long from = System.nanoTime();
        answers.beforeStart(mend, 100);
        assertTrue(System.nanoTime() - from < 5_000_000_000L);
        // The activity is made anew: the first mending is still the one.
        answers.beforeStart(mend, 100);
        Future<Mend.Came> page = Mend.WORK.submit(() -> answers.asked(mend, "mendStart", ORIGIN));
        Thread.sleep(200);
        assertFalse(page.isDone());
        goes.countDown();
        Mend.Came came = page.get();
        assertTrue(came.error == null && came.whole && came.mended == 1 && came.back > 0 && came.out == null);
        assertArrayEquals(several()[1], Files.readAllBytes(at.resolve("000007.log")));
    }

    @Test
    public void aPageLoadedAnewGetsWhatIsThereThenAndOneTheAppNeverMendedNothing() throws Exception {
        Path at = profile(logOf(new ArrayList<>(), SIZES));
        Mend.Answers answers = new Mend.Answers();
        answers.beforeStart(mend(), 10_000);
        // One with nothing stored.
        assertTrue(Mend.WORK.submit(() -> answers.asked(mend(), "mendStart", "https://other.example")).get().whole);
        assertEquals(0, asks(answers, mend(), "mendStart").mended);
        // The disk filled up since.
        Files.write(at.resolve("000007.log"), several()[0]);
        Mend.Came came = asks(answers, mend(), "mendStart");
        assertTrue(came.whole && came.mended == 1 && came.back > 0);
        // Said until it is read, and once.
        came = asks(answers, mend(), "mendAgain");
        assertTrue(came.whole && came.mended == 0 && came.back > 0);
        long back = came.back;
        // The person reads of one while another comes.
        assertTrue(asks(answers, mend(), "mendTold " + (back - 1)).whole);
        assertEquals(back, asks(answers, mend(), "mendAgain").back);
        assertTrue(asks(answers, mend(), "mendTold " + back).whole);
        assertEquals(0, asks(answers, mend(), "mendAgain").back);
        // Signed out here: it goes also where a damage brings it back.
        asks(answers, mend(), "mendGone b");
        assertEquals("b", asks(answers, mend(), "mendStart").out);
        asks(answers, mend(), "mendNew");
        // Noted first, with which one it is, which stays known; and taken back.
        assertNull(asks(answers, mend(), "mendLeaves a-b_C9").error);
        assertEquals("a-b_C9", asks(answers, mend(), "mendStart").out);
        asks(answers, mend(), "mendGone a-b_C9");
        assertEquals("a-b_C9", asks(answers, mend(), "mendStart").out);
        asks(answers, mend(), "mendStays");
        assertNull(asks(answers, mend(), "mendStart").out);
        asks(answers, mend(), "mendNew");
        came = asks(answers, mend(), "mendStart");
        assertTrue(came.out == null && came.back == 0);
        // What is asked of a copy: there is none.
        for (String call : new String[] { "mendKept", "mendDrop", "mendOver", "mendLost", "mendTime 1800000000000" }) {
            came = asks(answers, mend(), call);
            assertTrue(call, came.error == null && came.whole && came.mended == 0);
        }
        // Without a start's mending the page has it done.
        Files.write(at.resolve("000007.log"), several()[0]);
        came = asks(new Mend.Answers(), mend(), "mendStart");
        assertTrue(came.whole && came.mended == 1);
    }

    @Test
    public void whatIsOpenedAtThePersonsWordIsAskedForAgainOnceItWasWhole() throws Exception {
        byte[] torn = Arrays.copyOf(logOf(new ArrayList<>(), SIZES), 150_000);
        Path at = profile(torn);
        Mend.Answers answers = new Mend.Answers();
        opened = new boolean[] { true };
        answers.beforeStart(mend(), 10_000);
        assertEquals(Mend.LATER, asks(answers, mend(), "mendStart").error);
        asks(answers, mend(), "mendAnyway");
        assertNull(asks(answers, mend(), "mendStart").error);
        assertArrayEquals(torn, Files.readAllBytes(at.resolve("000007.log")));
        opened = new boolean[] { false };
        assertTrue(asks(answers, mend(), "mendStart").whole);
        Files.write(at.resolve("000007.log"), torn);
        opened = new boolean[] { true };
        assertEquals(Mend.LATER, asks(answers, mend(), "mendStart").error);
    }

    @Test
    public void anOpenDatabaseShows() throws Exception {
        Path at = profile(logOf(new ArrayList<>(), SIZES));
        assertFalse(Mend.isOpen(at));
        // In this process, whether it is locked or not, and whatever name it was opened by.
        Path other = Files.createSymbolicLink(profile.resolve("other"), at);
        try (RandomAccessFile file = new RandomAccessFile(other.resolve("LOCK").toFile(), "rw")) {
            assertTrue(Mend.isOpen(at));
        }
        assertFalse(Mend.isOpen(at));
        Process holder = new ProcessBuilder(Paths.get(System.getProperty("java.home"), "bin", "java").toString(), "-cp", System.getProperty("java.class.path"), Holder.class.getName(), at.resolve("LOCK").toString()).redirectError(ProcessBuilder.Redirect.INHERIT).start();
        try {
            assertEquals('k', holder.getInputStream().read());
            assertTrue(Mend.isOpen(at));
        } finally {
            holder.destroyForcibly().waitFor();
        }
        assertFalse(Mend.isOpen(at));
        Files.delete(at.resolve("LOCK"));
        assertFalse(Mend.isOpen(at));
    }

    /** Another process that has it. */
    public static final class Holder {
        public static void main(String[] at) throws Exception {
            try (RandomAccessFile file = new RandomAccessFile(at[0], "rw")) {
                file.getChannel().lock();
                System.out.print("k");
                System.out.flush();
                Thread.sleep(60_000);
            }
        }
    }
}
