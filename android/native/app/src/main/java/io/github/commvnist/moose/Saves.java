package io.github.commvnist.moose;

import java.io.IOException;
import java.io.OutputStream;
import java.util.Base64;
import java.util.HashMap;
import java.util.Map;
import java.util.UUID;
import java.util.regex.Pattern;

/**
 * Files the page saves, written a piece at a time so a large file never
 * crosses the page's bridge whole: a save is opened by name and type, gets
 * pieces of at most {@link #PIECE} bytes (base64, as the bridge carries
 * strings), and is then finished, which says where it went, or aborted,
 * which leaves nothing. Where the bytes go is the {@link Store}'s.
 */
final class Saves {
    /** The most bytes one write carries. */
    static final int PIECE = 1_000_000;
    /** Saves open at once; a page that opens more without finishing is refused. */
    static final int OPEN_AT_ONCE = 4;
    /** The longest file name kept, in characters. */
    static final int NAME_MAX = 120;

    /** Makes the place a save's bytes go. */
    interface Store {
        Target create(String name, String type) throws IOException;
    }

    /** One save's place: written, then finished (answering where it is, for the person) or aborted. */
    interface Target {
        OutputStream stream() throws IOException;

        String finish() throws IOException;

        void abort();
    }

    private static final Pattern TYPE = Pattern.compile("[a-z0-9]+/[a-z0-9.+-]+");

    private final Store store;
    private final Map<String, Target> open = new HashMap<>();

    Saves(Store store) {
        this.store = store;
    }

    /** Opens a save of `name` (made safe to use as a file name) and `type`; answers its handle. */
    synchronized String open(String name, String type) throws IOException {
        if (open.size() >= OPEN_AT_ONCE) throw new IOException("Too many files are being saved at once.");
        Target target = create(safeName(name), safeType(type));
        String handle = UUID.randomUUID().toString();
        open.put(handle, target);
        return handle;
    }

    /**
     * Android numbers files of one name, and at the 32nd it fails instead: that
     * one gets the time in its name. It tells such things, and what else ails
     * its Downloads, by exceptions of any kind.
     */
    private Target create(String name, String type) throws IOException {
        try {
            return store.create(name, type);
        } catch (RuntimeException e) {
            try {
                return store.create(timed(name), type);
            } catch (RuntimeException again) {
                throw new IOException("Downloads aren't available.", again);
            }
        }
    }

    /** `name` with the time in it, which no other file has. */
    static String timed(String name) {
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name, extension = dot > 0 ? name.substring(dot) : "";
        return stem + " " + System.currentTimeMillis() + extension;
    }

    /** Appends a piece; a piece too long, not base64, or failing to write aborts the save. */
    synchronized void write(String handle, String base64) throws IOException {
        Target target = target(handle);
        try {
            if (base64 == null || base64.length() > (PIECE + 2) / 3 * 4) throw new IOException("A piece is too long.");
            byte[] bytes;
            try {
                bytes = Base64.getDecoder().decode(base64);
            } catch (IllegalArgumentException e) {
                throw new IOException("A piece isn't base64.");
            }
            if (bytes.length > PIECE) throw new IOException("A piece is too long.");
            target.stream().write(bytes);
        } catch (IOException | RuntimeException e) {
            open.remove(handle);
            throw ended(target, e);
        }
    }

    /** Finishes a save; answers where it went. */
    synchronized String finish(String handle) throws IOException {
        Target target = target(handle);
        open.remove(handle);
        try {
            return target.finish();
        } catch (IOException | RuntimeException e) {
            throw ended(target, e);
        }
    }

    /** Leaves nothing of a save that failed; answers why, as the page can be told. */
    private static IOException ended(Target target, Exception why) {
        try {
            target.abort();
        } catch (RuntimeException e) {
            why.addSuppressed(e);
        }
        return why instanceof IOException known ? known : new IOException("The file couldn't be saved.", why);
    }

    /** Gives a save up, leaving nothing of it. */
    synchronized void abort(String handle) {
        Target target = open.remove(handle);
        if (target != null) target.abort();
    }

    /** Gives up every open save: the page that opened them is gone. */
    synchronized void abortAll() {
        for (Target target : open.values()) target.abort();
        open.clear();
    }

    private Target target(String handle) throws IOException {
        Target target = open.get(handle);
        if (target == null) throw new IOException("No such save.");
        return target;
    }

    /**
     * `name` as a file name: no folders, control characters or characters
     * file systems refuse, no leading dot (a hidden file) and at most
     * {@link #NAME_MAX} characters, keeping a short extension.
     */
    static String safeName(String name) {
        if (name == null) return "file";
        StringBuilder out = new StringBuilder();
        name.codePoints().forEach(c -> {
            boolean refused = c < 0x20 || c == 0x7f || "/\\:*?\"<>|".indexOf(c) >= 0;
            out.appendCodePoint(refused ? '_' : c);
        });
        String safe = out.toString().strip();
        while (safe.startsWith(".")) safe = safe.substring(1);
        while (safe.endsWith(".")) safe = safe.substring(0, safe.length() - 1);
        safe = safe.strip();
        if (safe.codePointCount(0, safe.length()) > NAME_MAX) {
            int dot = safe.lastIndexOf('.');
            String extension = dot > 0 && safe.length() - dot <= 16 ? safe.substring(dot) : "";
            String stem = extension.isEmpty() ? safe : safe.substring(0, dot);
            int keep = NAME_MAX - extension.length();
            safe = stem.substring(0, stem.offsetByCodePoints(0, Math.min(keep, stem.codePointCount(0, stem.length())))) + extension;
        }
        return safe.isEmpty() ? "file" : safe;
    }

    /** `type` when it is a plain media type, else untyped bytes. */
    static String safeType(String type) {
        return type != null && TYPE.matcher(type).matches() ? type : "application/octet-stream";
    }
}
