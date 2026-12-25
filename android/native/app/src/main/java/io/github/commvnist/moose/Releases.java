package io.github.commvnist.moose;

import java.io.DataInputStream;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.KeyFactory;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.PublicKey;
import java.security.Signature;
import java.security.spec.X509EncodedKeySpec;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Which release the app installs by itself, and when: the Java twin of
 * desktop/src/install.js and of what it takes from webcheck.js
 * (docs/adr/0019-updates-that-install-themselves.md). Change them together.
 * A release counts once this phone has seen it on the project's page,
 * unchanged, for three days.
 */
final class Releases {
    static final long DAY_MS = 24 * 3600_000L;
    /** Taken off the wait, so that a look a little early on the last day doesn't cost another. */
    private static final long EARLY_MS = 2 * 3600_000L;
    /** More than come out in the time one waits. */
    private static final int KEPT = 20;

    private static final Pattern LISTED = Pattern.compile("([0-9a-f]{64}) {2}([A-Za-z0-9_][A-Za-z0-9._/-]*)");
    private static final Pattern VERSION = Pattern.compile("([0-9]{1,6})\\.([0-9]{1,6})\\.([0-9]{1,6})");
    private static final Pattern SIGNER = Pattern.compile("releases@moose namespaces=\"([^\"]*)\" ssh-ed25519 ([A-Za-z0-9+/=]+)(?: .*|\r?)");
    private static final Pattern ARMOUR = Pattern.compile("-----BEGIN SSH SIGNATURE-----\n([A-Za-z0-9+/=\n]+)\n-----END SSH SIGNATURE-----\n?");
    /** What comes before the 32 bytes of an Ed25519 key in the form Java reads (RFC 8410). */
    private static final byte[] ED25519 = { 0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00 };

    /** A release that waits: the SHA-256 of its list of files, and how long it was seen there, last at `at`. */
    record Waiting(String version, String sums, boolean urgent, long waited, long at) {}

    /** What the page says of one version: its list, and the hash the list has for this app's file (null: none). */
    record Said(String sums, boolean urgent, String hash) {
        /** It isn't there, or isn't signed as a release is. */
        static final Said GONE = new Said(null, false, null);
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

    /**
     * What the three files say of `version`. Where the phone can't check the
     * signature (before Android 13), the release's own certificate stands for
     * the file, and an urgent mark, which could be anybody's, isn't believed.
     */
    static Said read(String version, byte[] sums, byte[] signature, byte[] about, String name, String signers) {
        boolean checked;
        try {
            if (!signedBy(signers, sums, new String(signature, StandardCharsets.UTF_8))) return Said.GONE;
            checked = true;
        } catch (NoSuchAlgorithmException e) {
            checked = false;
        }
        Map<String, String> listed = listOf(new String(sums, StandardCharsets.UTF_8));
        if (listed == null || !sha256(about).equals(listed.get("RELEASE"))) return Said.GONE;
        List<String> lines = Arrays.asList(new String(about, StandardCharsets.UTF_8).split("\n"));
        if (!lines.get(0).equals("Moose v" + version)) return Said.GONE;
        return new Said(sha256(sums), checked && lines.contains("urgent yes"), listed.get(name));
    }

    /** The lines "&lt;sha256&gt;  &lt;name&gt;" of `list`, by name, or null where one isn't such a line. */
    static Map<String, String> listOf(String list) {
        Map<String, String> found = new HashMap<>();
        for (String line : list.replaceFirst("\n$", "").split("\n", -1)) {
            Matcher one = LISTED.matcher(line);
            if (!one.matches() || found.put(one.group(2), one.group(1)) != null) return null;
        }
        return found;
    }

    /**
     * Whether `armoured` is `ssh-keygen -Y sign`'s signature of `bytes` for a
     * release, by one of the keys in `signers` (allowed_signers; OpenSSH's
     * PROTOCOL.sshsig). Throws NoSuchAlgorithmException where the phone knows
     * no Ed25519.
     */
    static boolean signedBy(String signers, byte[] bytes, String armoured) throws NoSuchAlgorithmException {
        KeyFactory keys = KeyFactory.getInstance("Ed25519");
        Signature check = Signature.getInstance("Ed25519");
        Matcher body = ARMOUR.matcher(armoured.replace("\r\n", "\n"));
        if (!body.matches()) return false;
        try {
            byte[] blob = Base64.getMimeDecoder().decode(body.group(1));
            DataInputStream in = new DataInputStream(new ByteArrayInputStream(blob));
            byte[] magic = new byte[6];
            in.readFully(magic);
            if (!text(magic).equals("SSHSIG") || in.readInt() != 1) return false;
            byte[] key = string(in);
            byte[] namespace = string(in);
            byte[] reserved = string(in);
            byte[] algorithm = string(in);
            byte[] signature = string(in);
            String hash = text(algorithm).equals("sha512") ? "SHA-512" : text(algorithm).equals("sha256") ? "SHA-256" : null;
            if (in.available() > 0 || hash == null || !text(namespace).equals("moose-release") || !knows(signers, key)) return false;
            DataInputStream point = new DataInputStream(new ByteArrayInputStream(key));
            DataInputStream value = new DataInputStream(new ByteArrayInputStream(signature));
            if (!text(string(point)).equals("ssh-ed25519") || !text(string(value)).equals("ssh-ed25519")) return false;
            byte[] raw = string(point);
            byte[] signed = string(value);
            if (raw.length != 32 || point.available() > 0 || value.available() > 0) return false;

            ByteArrayOutputStream said = new ByteArrayOutputStream();
            DataOutputStream out = new DataOutputStream(said);
            out.write(magic);
            for (byte[] part : new byte[][] { namespace, reserved, algorithm, MessageDigest.getInstance(hash).digest(bytes) }) {
                out.writeInt(part.length);
                out.write(part);
            }
            byte[] whole = Arrays.copyOf(ED25519, ED25519.length + raw.length);
            System.arraycopy(raw, 0, whole, ED25519.length, raw.length);
            PublicKey signer = keys.generatePublic(new X509EncodedKeySpec(whole));
            check.initVerify(signer);
            check.update(said.toByteArray());
            return check.verify(signed);
        } catch (IOException | GeneralSecurityException | IllegalArgumentException e) {
            return false;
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
