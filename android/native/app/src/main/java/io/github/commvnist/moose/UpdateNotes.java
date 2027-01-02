package io.github.commvnist.moose;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.regex.Pattern;

/**
 * What is known of updates from one look to the next, one thing a line in a
 * file, as both of the app's processes read it. Written only in the process
 * without a WebView (AppUpdate, under its lock).
 */
final class UpdateNotes {
    private static final Pattern HASH = Pattern.compile("[0-9a-f]{64}");
    private static final Pattern COUNT = Pattern.compile("-?[0-9]{1,18}");
    private static final Pattern NUMBER = Pattern.compile("[0-9]{1,9}");
    /** So long the version that runs may be missing among those the page shows: one that was taken back is missing there until the next one is out. */
    private static final long MISSING_MS = 7 * Releases.DAY_MS;

    /** A version on the page that hides another, and whether the person was told. */
    record Hides(String version, ReleaseHistory.Fork fork, boolean told) {}

    /** The version that runs isn't among the releases the page shows, since when, and whether the person was told. */
    record Missing(long since, boolean told) {}

    /** Whether updates install themselves; null until the person has chosen. */
    Boolean auto;
    List<Releases.Waiting> waiting = new ArrayList<>();
    /** The version whose file is here and checked, and its list's hash. */
    String ready;
    String readySums;
    /** The last version that couldn't be installed, and why (UpdateFailure). */
    String failed;
    String why;
    /** The version the person was last told of. */
    String told;
    /** When the page was last asked with an answer. */
    long looked;
    /** What was seen of the list of all releases. */
    ReleaseHistory.Known known;
    Hides hides;
    /** The version that runs, and its list's hash if it installed itself. */
    String ran;
    String ranSums;
    Missing missing;

    private final File file;

    private UpdateNotes(File file) {
        this.file = file;
    }

    /** What `file` has; anything in it that can't be read is left out. */
    static UpdateNotes read(File file) {
        UpdateNotes notes = new UpdateNotes(file);
        List<String> lines;
        try {
            lines = Files.readAllLines(file.toPath(), StandardCharsets.UTF_8);
        } catch (IOException e) {
            return notes;
        }
        for (String line : lines) {
            String[] parts = line.split(" ");
            if (parts[0].equals("known") && parts.length > 2 && NUMBER.matcher(parts[1]).matches()) {
                List<String> hashes = List.of(Arrays.copyOfRange(parts, 2, parts.length));
                if (hashes.stream().allMatch(one -> HASH.matcher(one).matches())) notes.known = new ReleaseHistory.Known(Integer.parseInt(parts[1]), hashes);
                continue;
            }
            switch (parts[0] + parts.length) {
                case "auto2" -> notes.auto = parts[1].equals("yes");
                case "looked2" -> notes.looked = COUNT.matcher(parts[1]).matches() ? Long.parseLong(parts[1]) : 0;
                case "told2" -> notes.told = version(parts[1]);
                case "failed3" -> {
                    notes.failed = version(parts[1]);
                    notes.why = parts[2];
                }
                case "ready3" -> {
                    if (version(parts[1]) == null || !HASH.matcher(parts[2]).matches()) continue;
                    notes.ready = parts[1];
                    notes.readySums = parts[2];
                }
                case "hides6" -> {
                    if (version(parts[1]) == null || !NUMBER.matcher(parts[2]).matches() || !HASH.matcher(parts[3]).matches() || !HASH.matcher(parts[4]).matches()) continue;
                    notes.hides = new Hides(parts[1], new ReleaseHistory.Fork(Integer.parseInt(parts[2]), parts[3], parts[4]), parts[5].equals("told"));
                }
                case "ran3" -> {
                    notes.ran = version(parts[1]);
                    notes.ranSums = notes.ran != null && HASH.matcher(parts[2]).matches() ? parts[2] : null;
                }
                case "missing3" -> {
                    if (COUNT.matcher(parts[1]).matches()) notes.missing = new Missing(Long.parseLong(parts[1]), parts[2].equals("told"));
                }
                case "waiting6" -> {
                    if (version(parts[1]) == null || !HASH.matcher(parts[2]).matches() || !COUNT.matcher(parts[4]).matches() || !COUNT.matcher(parts[5]).matches()) continue;
                    notes.waiting.add(new Releases.Waiting(parts[1], parts[2], parts[3].equals("urgent"), Math.max(Long.parseLong(parts[4]), 0), Long.parseLong(parts[5])));
                }
                default -> { }
            }
        }
        return notes;
    }

    private static String version(String word) {
        return Releases.newer(word, "0.0.0") ? word : null;
    }

    /** Written whole, or not at all. */
    void write() throws IOException {
        StringBuilder text = new StringBuilder();
        if (auto != null) text.append("auto ").append(auto ? "yes" : "no").append('\n');
        text.append("looked ").append(looked).append('\n');
        if (told != null) text.append("told ").append(told).append('\n');
        if (failed != null) text.append("failed ").append(failed).append(' ').append(why).append('\n');
        if (ready != null) text.append("ready ").append(ready).append(' ').append(readySums).append('\n');
        if (known != null) text.append("known ").append(known.number()).append(' ').append(String.join(" ", known.hashes())).append('\n');
        if (hides != null) {
            text.append("hides ").append(hides.version()).append(' ').append(hides.fork().number()).append(' ').append(hides.fork().here()).append(' ').append(hides.fork().there()).append(hides.told() ? " told" : " -").append('\n');
        }
        if (ran != null) text.append("ran ").append(ran).append(' ').append(ranSums == null ? "-" : ranSums).append('\n');
        if (missing != null) text.append("missing ").append(missing.since()).append(missing.told() ? " told" : " -").append('\n');
        for (Releases.Waiting one : waiting) {
            text.append("waiting ").append(one.version()).append(' ').append(one.sums()).append(one.urgent() ? " urgent " : " - ").append(one.waited()).append(' ').append(one.at()).append('\n');
        }
        File folder = file.getParentFile();
        if (!folder.isDirectory() && !folder.mkdirs() && !folder.isDirectory()) throw new IOException("no folder for it");
        File beside = new File(folder, file.getName() + ".tmp");
        try (FileOutputStream out = new FileOutputStream(beside)) {
            out.write(text.toString().getBytes(StandardCharsets.UTF_8));
            out.getFD().sync();
        }
        Files.move(beside.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
    }

    /**
     * A look at `now`, each version asked for once. None that hides another
     * is taken, and the newest shows whether the one that runs is among those
     * that everybody gets.
     */
    void look(long now, String current, String newest, Releases.Ask ask) {
        if (!current.equals(ran)) {
            boolean itself = current.equals(ready);
            // The person who installs one by hand begins anew: so no false one that was seen first shuts out the true ones for good.
            if (!itself && ran != null) {
                known = null;
                hides = null;
            }
            ran = current;
            ranSums = itself ? readySums : null;
            missing = null;
        }
        Map<String, Releases.Said> asked = new HashMap<>();
        Hides[] found = { null };
        Releases.Ask each = version -> {
            if (!asked.containsKey(version)) asked.put(version, ask.about(version));
            Releases.Said said = asked.get(version);
            if (said == null || said == Releases.Said.GONE) return said;
            // Every newer one has the list by now.
            if (said.history() == null) return Releases.Said.GONE;
            // One that waits hid none as it began to, and may by now be from before all that is remembered.
            boolean waits = waiting.stream().anyMatch(one -> one.version().equals(version) && one.sums().equals(said.sums()));
            ReleaseHistory.Fork fork = waits ? null : said.history().hides(known);
            if (fork == null) known = said.history().after(known);
            else found[0] = new Hides(version, fork, hides != null && hides.version().equals(version) && hides.fork().there().equals(fork.there()) && hides.told());
            return fork == null ? said : Releases.Said.GONE;
        };
        waiting = Releases.look(waiting, now, current, newest, each);
        each.about(newest);
        Releases.Said said = asked.get(newest);
        boolean shown = said != null && said != Releases.Said.GONE;
        // Without an answer for the newest nothing else is known than before.
        if (found[0] != null || shown) hides = found[0];
        if (!shown || said.history() == null) return;
        // A time to come is of a clock that was wrong.
        long since = missing != null && missing.since() <= now ? missing.since() : now;
        missing = said.history().has(ran, ranSums) ? null : new Missing(since, missing != null && missing.told());
    }

    /** Whether the version that runs has been missing for too long. */
    boolean isMissing(long now) {
        return missing != null && now - missing.since() >= MISSING_MS;
    }

    /** After an update, or a look: forgets what `current` made old. */
    void tidy(String current) {
        waiting.removeIf(one -> !Releases.newer(one.version(), current));
        if (ready != null && waiting.stream().noneMatch(one -> one.version().equals(ready) && one.sums().equals(readySums))) {
            ready = null;
            readySums = null;
        }
        if (failed != null && !Releases.newer(failed, current)) {
            failed = null;
            why = null;
        }
    }
}
