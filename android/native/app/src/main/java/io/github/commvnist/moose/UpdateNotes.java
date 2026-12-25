package io.github.commvnist.moose;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.ArrayList;
import java.util.List;
import java.util.regex.Pattern;

/**
 * What is known of updates from one look to the next, one thing a line in a
 * file, as both of the app's processes read it. Written only in the process
 * without a WebView (AppUpdate, under its lock).
 */
final class UpdateNotes {
    private static final Pattern HASH = Pattern.compile("[0-9a-f]{64}");
    private static final Pattern COUNT = Pattern.compile("-?[0-9]{1,18}");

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
