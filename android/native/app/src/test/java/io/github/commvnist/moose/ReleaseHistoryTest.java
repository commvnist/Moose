package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import org.junit.Test;

/**
 * What is taken and refused of a release, by the file that moose-host and the
 * desktop app are tested with too (scripts/reader-cases.mjs writes it and says
 * what is in it), and what the app makes of it.
 */
public class ReleaseHistoryTest {
    private static final long DAY = Releases.DAY_MS;
    private static final long T = 1_800_000_000_000L;
    private static final String BEGIN = "Moose releases, oldest first: number, version, date, SHA-256 of its SHA256SUMS, SHA-256 of the line before\n";

    private interface Case {
        String said(String[] words);
    }

    /** The words of a case are its kind, its name, what it is of, and last what is expected. */
    private static void cases(String kind, Case of) throws IOException {
        Path root = Path.of("").toAbsolutePath();
        while (!Files.exists(root.resolve("crates/host"))) root = root.getParent();
        int found = 0;
        for (String line : Files.readAllLines(root.resolve("crates/host/src/release/kept/reader-cases.tsv"), StandardCharsets.UTF_8)) {
            String[] words = line.split("\t", -1);
            if (!words[0].equals(kind)) continue;
            for (int i = 0; i < words.length; i++) words[i] = words[i].replace("\\n", "\n").replace("\\r", "\r").replace("\\t", "\t");
            assertEquals(words[1], words[words.length - 1], of.said(words));
            found++;
        }
        assertTrue(found > 0);
    }

    private static byte[] bytes(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }

    @Test
    public void readerCasesSigned() throws IOException {
        cases("signed", words -> {
            List<byte[]> files = new ArrayList<>();
            for (String file : List.of(words[4], words[5])) if (!file.equals("-")) files.add(bytes(file));
            return Releases.signed(words[2], bytes(words[3]), files) ? "yes" : "no";
        });
    }

    @Test
    public void readerCasesSums() throws IOException {
        cases("sums", words -> Releases.sumsOf(words[2]) != null ? "yes" : "no");
    }

    @Test
    public void readerCasesLog() throws IOException {
        cases("log", words -> {
            String[] before = words[5].split(" ");
            ReleaseHistory.Known known = before.length < 2 ? null : new ReleaseHistory.Known(Integer.parseInt(before[0]), Arrays.asList(before).subList(1, before.length));
            ReleaseHistory history = ReleaseHistory.read(words[2], words[3], words[4]);
            if (history == null) return "refused";
            ReleaseHistory.Fork fork = history.hides(known);
            if (fork != null) return "hides " + fork.number() + " " + fork.here() + " " + fork.there();
            ReleaseHistory.Known after = history.after(known);
            return "taken " + after.number() + " " + String.join(" ", after.hashes());
        });
    }

    @Test
    public void readerCasesHas() throws IOException {
        cases("has", words -> ReleaseHistory.read(words[2], words[3], words[4]).has(words[5], words[6].equals("-") ? null : words[6]) ? "yes" : "no");
    }

    /** A release as the page says of it; `list` are the lines before its own. */
    private record Made(String version, String sums, String list) {
        static Made first(String version, String sums) {
            return new Made(version, sums.repeat(64), BEGIN);
        }

        private String end() {
            String[] lines = list.split("\n");
            return (lines.length - 1) + " " + Releases.sha256(bytes(lines[lines.length - 1] + "\n"));
        }

        Made then(String version, String sums) {
            String[] end = end().split(" ");
            return new Made(version, sums.repeat(64), list + (Integer.parseInt(end[0]) + 1) + " " + this.version + " 2027-01-20 " + this.sums + " " + end[1] + "\n");
        }

        Releases.Said said() {
            ReleaseHistory history = ReleaseHistory.read("Moose v" + version + "\ndate 2027-01-20\nlog " + end() + "\n", list, sums);
            assertNotNull(history);
            return new Releases.Said(sums, false, null, history);
        }
    }

    private static UpdateNotes notes() throws IOException {
        return UpdateNotes.read(new File(Files.createTempDirectory("moose-notes").toFile(), "notes"));
    }

    /** A look at a page that has these, the newest first. */
    private static void look(UpdateNotes notes, long now, String current, Made... page) {
        Map<String, Releases.Said> all = new HashMap<>();
        for (Made one : page) all.put(one.version, one.said());
        notes.look(now, current, page[0].version, version -> all.getOrDefault(version, Releases.Said.GONE));
    }

    private static final Made FIRST = Made.first("1.1.0", "a");
    private static final Made OTHER = Made.first("1.1.0", "f");

    @Test
    public void logThatForksIsRefused() throws IOException {
        UpdateNotes notes = notes();
        look(notes, T, "1.0.0", FIRST);
        assertEquals(1, notes.waiting.size());
        ReleaseHistory.Known known = notes.known;
        // Other files under the same version, one that goes on from those, and one that leaves it out.
        for (Made made : List.of(OTHER, OTHER.then("1.2.0", "b"), Made.first("1.3.0", "c"))) {
            look(notes, T, "1.0.0", made);
            assertEquals(made.version, List.of(), notes.waiting);
            assertEquals(made.version, notes.hides.version());
            assertEquals(known, notes.known);
        }
        notes.hides = new UpdateNotes.Hides(notes.hides.version(), notes.hides.fork(), true);
        look(notes, T, "1.0.0", Made.first("1.3.0", "c"));
        assertTrue("it is told once", notes.hides.told());
        notes.look(T, "1.0.0", "1.3.0", version -> null);
        assertNotNull("without an answer it is still so", notes.hides);
        look(notes, T, "1.0.0", FIRST.then("1.2.0", "b"));
        assertNull(notes.hides);
        assertEquals("1.2.0", notes.waiting.get(0).version());
        // One without the list is none.
        notes.look(T, "1.0.0", "1.4.0", version -> new Releases.Said("d".repeat(64), false, null, null));
        assertEquals(List.of(), notes.waiting);
    }

    @Test
    public void releaseMissingFromThePublicLogWarns() throws IOException {
        for (boolean alone : new boolean[] { false, true }) {
            UpdateNotes notes = notes();
            Made runs = alone ? OTHER : FIRST;
            look(notes, T, "1.0.0", runs);
            notes.ready = runs.version;
            notes.readySums = runs.sums;
            for (int day = 0; day < 10; day++) {
                look(notes, T + day * DAY, "1.1.0", FIRST.then("1.2.0", "b"));
                assertEquals("day " + day, alone && day >= 7, notes.isMissing(T + day * DAY));
            }
        }
    }

    @Test
    public void aVersionGoesOnWaitingThoughManyCameSince() throws IOException {
        UpdateNotes notes = notes();
        look(notes, T, "1.0.0", FIRST);
        Made last = FIRST;
        for (int n = 2; n <= 40; n++) last = last.then("1." + n + ".0", "b");
        for (int day = 1; day < 4; day++) {
            look(notes, T + day * DAY, "1.0.0", last, FIRST);
            assertNull(notes.hides);
            assertEquals(List.of("1.40.0", "1.1.0"), notes.waiting.stream().map(Releases.Waiting::version).toList());
        }
    }

    @Test
    public void installedByHandItBeginsAnew() throws IOException {
        UpdateNotes notes = notes();
        look(notes, T, "1.0.0", OTHER);
        Made next = FIRST.then("1.2.0", "b");
        look(notes, T, "1.0.0", next);
        assertNotNull(notes.hides);
        look(notes, T, "1.2.0", next.then("1.3.0", "c"));
        assertNull(notes.hides);
        assertEquals("1.3.0", notes.waiting.get(0).version());
        assertFalse(notes.isMissing(T + 30 * DAY));
    }
}
