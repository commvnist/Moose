package io.github.commvnist.moose;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * A release and all before it, from the list that each of them brings as
 * RELEASES, its own line the last; and what this phone remembers of them. So
 * a release made for one victim alone shows: either the next one doesn't go
 * on from it, or nobody else has it. The format is told in docs/releases.md.
 * The Java twin of desktop/src/releaseHistory.js and of moose-host's
 * crates/host/src/release/history.rs: change all three. They are tested with
 * one file, crates/host/src/release/kept/reader-cases.tsv.
 */
final class ReleaseHistory {
    static final String LIST = "RELEASES";
    private static final String BEGIN = "Moose releases, oldest first: number, version, date, SHA-256 of its SHA256SUMS, SHA-256 of the line before";
    /** So many of the newest lines are remembered. A release that was taken back leaves one before it as the newest, and that one is no stranger. */
    private static final int REMEMBERED = 20;
    private static final int LONGEST = 1_000_000;
    private static final String PART = "(?:0|[1-9][0-9]{0,5})";
    private static final String VERSION = PART + "\\." + PART + "\\." + PART;
    private static final String DAY = "[0-9]{4}-[0-9]{2}-[0-9]{2}";
    private static final Pattern LINE = Pattern.compile("([1-9][0-9]*) (" + VERSION + ") " + DAY + " ([0-9a-f]{64}) ([0-9a-f]{64})");
    private static final Pattern SAYS = Pattern.compile("Moose v(" + VERSION + ")");
    private static final Pattern DATE = Pattern.compile("date (" + DAY + ")");

    /** The number of the newest line that was seen, and the sums of some before it, the newest last. */
    record Known(int number, List<String> hashes) {}

    /** The number of the line from which a release's list and what is known part, and the sums of both. */
    record Fork(int number, String here, String there) {}

    private record Line(String version, String sums) {}

    private final List<Line> lines = new ArrayList<>();
    /** Of each line, and of the one they begin with. */
    private final List<String> hashes = new ArrayList<>();

    private ReleaseHistory() {}

    /**
     * What a release brings: its RELEASE, the list beside it, and the SHA-256
     * of its SHA256SUMS. Null where one of them isn't as it should be.
     */
    static ReleaseHistory read(String about, String list, String sums) {
        if (list.length() > LONGEST) return null;
        String[] said = about.split("\n", -1);
        Matcher version = SAYS.matcher(said[0]);
        String date = only(said, "date ");
        Matcher day = DATE.matcher(date == null ? "" : date);
        String[] all = list.split("\n", -1);
        // After the last line's end there is nothing.
        int end = all.length - 1;
        if (!version.matches() || !day.matches() || end < 1 || !all[0].equals(BEGIN) || !all[end].isEmpty()) return null;
        ReleaseHistory history = new ReleaseHistory();
        history.hashes.add(hashOf(BEGIN));
        for (int i = 1; i < end; i++) {
            Matcher line = LINE.matcher(all[i]);
            if (!line.matches() || !line.group(1).equals(String.valueOf(i)) || !line.group(4).equals(history.last())) return null;
            history.add(all[i], line.group(2), line.group(3));
        }
        if (!("log " + history.number() + " " + history.last()).equals(only(said, "log "))) return null;
        history.add((history.number() + 1) + " " + version.group(1) + " " + day.group(1) + " " + sums + " " + history.last(), version.group(1), sums);
        return history;
    }

    /** The line that begins with `word`, or null where not exactly one does. */
    private static String only(String[] said, String word) {
        String found = null;
        for (int i = 1; i < said.length; i++) {
            if (!said[i].startsWith(word)) continue;
            if (found != null) return null;
            found = said[i];
        }
        return found;
    }

    /** Of a line with its end. */
    private static String hashOf(String line) {
        return Releases.sha256((line + "\n").getBytes(StandardCharsets.UTF_8));
    }

    private void add(String line, String version, String sums) {
        lines.add(new Line(version, sums));
        hashes.add(hashOf(line));
    }

    private int number() {
        return hashes.size() - 1;
    }

    private String last() {
        return hashes.get(number());
    }

    /** Where it hides what is known: null if all of that is in its list, or it is itself among what is known. */
    Fork hides(Known known) {
        if (known == null) return null;
        int number = Math.min(number(), known.number);
        int at = known.hashes.size() - 1 - (known.number - number);
        // From before all that is remembered.
        if (at < 0) return new Fork(known.number, known.hashes.isEmpty() ? "" : known.hashes.get(known.hashes.size() - 1), last());
        return known.hashes.get(at).equals(hashes.get(number)) ? null : new Fork(number, known.hashes.get(at), hashes.get(number));
    }

    /** What is known once this was seen, which goes on from what was. */
    Known after(Known known) {
        if (known != null && known.number >= number()) return known;
        return new Known(number(), List.copyOf(hashes.subList(Math.max(hashes.size() - REMEMBERED, 0), hashes.size())));
    }

    /**
     * Whether a release is this one or one before it; without its `sums`, by
     * its version alone. One older than the list itself can't be told, and
     * counts as one.
     */
    boolean has(String version, String sums) {
        if (Releases.newer(lines.get(0).version, version)) return true;
        for (Line one : lines) if (one.version.equals(version) && (sums == null || one.sums.equals(sums))) return true;
        return false;
    }
}
