package io.github.commvnist.moose;

import java.io.DataInputStream;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Which release the app installs by itself, and when: the Java twin of
 * desktop/src/install.js and of what it takes from webcheck.js
 * (docs/adr/0019-updates-that-install-themselves.md). Change them together.
 * A release counts once this phone has seen it on the project's page,
 * unchanged, for three days. One that hides another never does (UpdateNotes).
 */
final class Releases {
    static final long DAY_MS = 24 * 3600_000L;
    /** Taken off the wait, so that a look a little early on the last day doesn't cost another. */
    private static final long EARLY_MS = 2 * 3600_000L;
    /** More than come out in the time one waits. */
    private static final int KEPT = 20;

    private static final Pattern LISTED = Pattern.compile("([0-9a-f]{64}) {2}([A-Za-z0-9_][A-Za-z0-9._/-]*)");
    private static final Pattern FILE = Pattern.compile("[A-Za-z0-9][A-Za-z0-9._-]{0,99}");
    private static final Pattern NEEDED = Pattern.compile("# Needed: (.*?)\r?");
    private static final int LONGEST_SIGNATURE = 2000;
    private static final Pattern VERSION = Pattern.compile("([0-9]{1,6})\\.([0-9]{1,6})\\.([0-9]{1,6})");
    private static final Pattern SIGNER = Pattern.compile("releases@moose namespaces=\"([^\"]*)\" ssh-ed25519 ([A-Za-z0-9+/=]+)(?: .*|\r?)");
    private static final Pattern ARMOUR = Pattern.compile("-----BEGIN SSH SIGNATURE-----\n([A-Za-z0-9+/=\n]+)\n-----END SSH SIGNATURE-----\n?");

    /** A release that waits: the SHA-256 of its list of files, and how long it was seen there, last at `at`. */
    record Waiting(String version, String sums, boolean urgent, long waited, long at) {}

    /**
     * What the page says of one version: its list of files, the hash that has
     * for this app's file (null: none), and all releases before it (null: it
     * is from before there was a list of them).
     */
    record Said(String sums, boolean urgent, String hash, ReleaseHistory history) {
        /** It isn't there, or isn't signed as a release is. */
        static final Said GONE = new Said(null, false, null, null);
    }

    interface Ask {
        /** Null for no answer that counts. */
        Said about(String version);
    }

    private Releases() {}

    /** Whether both are versions, and `version` the newer. */
    static boolean newer(String version, String than) {
        if (version == null || than == null) return false;
        Matcher its = VERSION.matcher(version);
        Matcher own = VERSION.matcher(than);
        if (!its.matches() || !own.matches()) return false;
        for (int i = 1; i <= 3; i++) {
            int difference = Integer.parseInt(its.group(i)) - Integer.parseInt(own.group(i));
            if (difference != 0) return difference > 0;
        }
        return false;
    }

    /**
     * The versions that wait after a look at `now`, the newest first. Every
     * one is asked for: one taken back goes, one whose files changed waits
     * from the start, and one without an answer gets no time for it. Between
     * two looks at most a day counts, so no clock set forward makes a release
     * due at once.
     */
    static List<Waiting> look(List<Waiting> waiting, long now, String current, String newest, Ask ask) {
        List<Waiting> kept = new ArrayList<>();
        boolean known = false;
        for (Waiting one : waiting) {
            if (!newer(one.version, current)) continue;
            Said said = ask.about(one.version);
            if (said == Said.GONE) continue;
            known |= one.version.equals(newest);
            if (said == null) kept.add(one);
            else if (!said.sums.equals(one.sums)) kept.add(new Waiting(one.version, said.sums, said.urgent, 0, now));
            else kept.add(new Waiting(one.version, one.sums, one.urgent, one.waited + Math.min(Math.max(now - one.at, 0), DAY_MS), now));
        }
        if (!known && newer(newest, current)) {
            Said said = ask.about(newest);
            if (said != null && said != Said.GONE) kept.add(new Waiting(newest, said.sums, said.urgent, 0, now));
        }
        kept.sort((a, b) -> newer(a.version, b.version) ? -1 : newer(b.version, a.version) ? 1 : 0);
        return kept.subList(0, Math.min(kept.size(), KEPT));
    }

    /** The newest version that has waited long enough and is newer than the last that failed, or null. */
    static Waiting due(List<Waiting> waiting, String failed) {
        for (Waiting one : waiting) {
            if (one.waited >= (one.urgent ? 1 : 3) * DAY_MS - EARLY_MS && (failed == null || newer(one.version, failed))) return one;
        }
        return null;
    }

    /** What a release's files say of `version`. `list`: its RELEASES, or null where it has none. */
    static Said read(String version, byte[] sums, List<byte[]> signatures, byte[] about, byte[] list, String name, String signers) {
        if (!signed(signers, sums, signatures)) return Said.GONE;
        Map<String, String> listed = sumsOf(new String(sums, StandardCharsets.UTF_8));
        if (listed == null || !sha256(about).equals(listed.get("RELEASE"))) return Said.GONE;
        String said = new String(about, StandardCharsets.UTF_8);
        List<String> lines = Arrays.asList(said.split("\n", -1));
        if (!lines.get(0).equals("Moose v" + version)) return Said.GONE;
        ReleaseHistory history = null;
        if (listed.containsKey(ReleaseHistory.LIST)) {
            if (list == null || !sha256(list).equals(listed.get(ReleaseHistory.LIST))) return Said.GONE;
            history = ReleaseHistory.read(said, new String(list, StandardCharsets.UTF_8), sha256(sums));
            if (history == null) return Said.GONE;
        }
        return new Said(sha256(sums), lines.contains("urgent yes"), listed.get(name), history);
    }

    /** The lines of a release's SHA256SUMS, by the file's name, or null where one isn't such a line. They are plain names, and the last line is whole. */
    static Map<String, String> sumsOf(String sums) {
        Map<String, String> listed = sums.endsWith("\n") ? listOf(sums) : null;
        if (listed == null) return null;
        for (String name : listed.keySet()) if (!FILE.matcher(name).matches()) return null;
        return listed;
    }

    /** The lines "&lt;sha256&gt;  &lt;name&gt;" of `list`, by name, or null where one isn't such a line. */
    static Map<String, String> listOf(String list) {
        Map<String, String> found = new HashMap<>();
        String lines = list.endsWith("\n") ? list.substring(0, list.length() - 1) : list;
        for (String line : lines.split("\n", -1)) {
            Matcher one = LISTED.matcher(line);
            if (!one.matches() || found.put(one.group(2), one.group(1)) != null) return null;
        }
        return found;
    }

    /**
     * The files that hold a release's signatures, one for each key that has
     * to sign it: `signers` (deploy/release-signers) says how many that is.
     * None where it doesn't, and then no release is taken.
     */
    static List<String> signatureFiles(String signers) {
        List<String> said = new ArrayList<>();
        for (String line : signers.split("\n")) {
            Matcher one = NEEDED.matcher(line);
            if (one.matches()) said.add(one.group(1));
        }
        if (said.equals(List.of("1"))) return List.of("SHA256SUMS.sig");
        return said.equals(List.of("2")) ? List.of("SHA256SUMS.sig", "SHA256SUMS.sig2") : List.of();
    }

    /** Whether each of `signatures` is one of `bytes`, by as many of the keys in `signers` as are needed, each counted once. */
    static boolean signed(String signers, byte[] bytes, List<byte[]> signatures) {
        int needed = signatureFiles(signers).size();
        Set<String> by = new HashSet<>();
        for (byte[] file : signatures) {
            String key = signer(signers, bytes, file);
            if (key == null) return false;
            by.add(key);
        }
        return needed > 0 && by.size() >= needed;
    }

    /**
     * Whose `file` is as `ssh-keygen -Y sign`'s signature of `bytes` for a
     * release: one of the keys in `signers` (allowed_signers; OpenSSH's
     * PROTOCOL.sshsig), or null.
     */
    private static String signer(String signers, byte[] bytes, byte[] file) {
        if (file.length > LONGEST_SIGNATURE) return null;
        Matcher armour = ARMOUR.matcher(new String(file, StandardCharsets.UTF_8));
        if (!armour.matches()) return null;
        try {
            String body = armour.group(1).replace("\n", "");
            byte[] blob = Base64.getDecoder().decode(body);
            // Java passes over what the last letter has too much.
            if (!Base64.getEncoder().encodeToString(blob).equals(body)) return null;
            DataInputStream in = new DataInputStream(new ByteArrayInputStream(blob));
            byte[] magic = new byte[6];
            in.readFully(magic);
            if (!text(magic).equals("SSHSIG") || in.readInt() != 1) return null;
            byte[] key = string(in);
            byte[] namespace = string(in);
            byte[] reserved = string(in);
            byte[] algorithm = string(in);
            byte[] signature = string(in);
            if (in.available() > 0 || reserved.length > 0 || !text(algorithm).equals("sha512") || !text(namespace).equals("moose-release") || !knows(signers, key)) return null;
            DataInputStream point = new DataInputStream(new ByteArrayInputStream(key));
            DataInputStream value = new DataInputStream(new ByteArrayInputStream(signature));
            if (!text(string(point)).equals("ssh-ed25519") || !text(string(value)).equals("ssh-ed25519")) return null;
            byte[] raw = string(point);
            byte[] signed = string(value);
            if (raw.length != 32 || point.available() > 0 || value.available() > 0) return null;

            ByteArrayOutputStream said = new ByteArrayOutputStream();
            DataOutputStream out = new DataOutputStream(said);
            out.write(magic);
            for (byte[] part : new byte[][] { namespace, reserved, algorithm, MessageDigest.getInstance("SHA-512").digest(bytes) }) {
                out.writeInt(part.length);
                out.write(part);
            }
            return Ed25519.signed(raw, said.toByteArray(), signed) ? hex(raw) : null;
        } catch (IOException | NoSuchAlgorithmException | IllegalArgumentException e) {
            return null;
        }
    }

    private static boolean knows(String signers, byte[] key) {
        for (String line : signers.split("\n")) {
            Matcher one = SIGNER.matcher(line);
            if (one.matches() && Arrays.asList(one.group(1).split(",")).contains("moose-release") && Arrays.equals(Base64.getDecoder().decode(one.group(2)), key)) return true;
        }
        return false;
    }

    /** An SSH string: its bytes after their length. */
    private static byte[] string(DataInputStream in) throws IOException {
        int length = in.readInt();
        if (length < 0 || length > in.available()) throw new IOException("cut off");
        byte[] bytes = new byte[length];
        in.readFully(bytes);
        return bytes;
    }

    private static String text(byte[] bytes) {
        return new String(bytes, StandardCharsets.ISO_8859_1);
    }

    static String sha256(byte[] bytes) {
        try {
            return hex(MessageDigest.getInstance("SHA-256").digest(bytes));
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException(e);
        }
    }

    static String hex(byte[] bytes) {
        StringBuilder hex = new StringBuilder();
        for (byte b : bytes) hex.append(String.format("%02x", b));
        return hex.toString();
    }
}
