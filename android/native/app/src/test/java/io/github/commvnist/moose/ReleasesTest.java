package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.MessageDigest;
import java.security.Signature;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import org.junit.Test;

/** Which release the app installs by itself, and when, and what it takes for one (desktop/tests/install.test.js has the same tables). */
public class ReleasesTest {
    private static final long HOUR = 3600_000L;
    private static final long DAY = 24 * HOUR;
    private static final long T = 1_800_000_000_000L;

    private record Look(long at, String offered) {}

    /**
     * Looks one after another, each with the versions offered then as
     * "version" or "version:other files" or "version!" (urgent), the newest
     * first; "?" is no answer. Gives what is due after each.
     */
    private static String looks(String failed, Look... looks) {
        List<Releases.Waiting> waiting = new ArrayList<>();
        List<String> found = new ArrayList<>();
        for (Look look : looks) {
            Map<String, String> its = new LinkedHashMap<>();
            for (String one : look.offered.split(" ")) its.put(one.replaceAll("[:!?].*", ""), one);
            waiting = Releases.look(waiting, look.at, "1.0.0", its.keySet().iterator().next(), version -> {
                String one = its.get(version);
                if (one == null) return Releases.Said.GONE;
                return one.endsWith("?") ? null : new Releases.Said(one.replace("!", ""), one.endsWith("!"), null, null);
            });
            Releases.Waiting due = Releases.due(waiting, failed);
            found.add(due == null ? "-" : due.version());
        }
        return String.join(" ", found);
    }

    private static Look at(long at, String offered) {
        return new Look(at, offered);
    }

    @Test
    public void aReleaseIsDueOnceItWasSeenUnchangedForThreeDays() {
        assertEquals("after three days", "- - - 1.1.0", looks(null, at(T, "1.1.0"), at(T + DAY, "1.1.0"), at(T + 2 * DAY, "1.1.0"), at(T + 3 * DAY, "1.1.0")));
        assertEquals("one each day doesn't start the wait anew", "- - - 1.1.0 1.2.0", looks(null, at(T, "1.1.0"), at(T + DAY, "1.2.0 1.1.0"), at(T + 2 * DAY, "1.3.0 1.2.0 1.1.0"), at(T + 3 * DAY, "1.4.0 1.3.0 1.2.0 1.1.0"), at(T + 4 * DAY, "1.4.0 1.3.0 1.2.0 1.1.0")));
        assertEquals("taken back", "- - - - -", looks(null, at(T, "1.1.0"), at(T + DAY, "1.1.0"), at(T + 2 * DAY, "1.0.0"), at(T + 3 * DAY, "1.1.0"), at(T + 4 * DAY, "1.1.0")));
        assertEquals("other files under the same version", "- - - - -", looks(null, at(T, "1.1.0"), at(T + DAY, "1.1.0"), at(T + 2 * DAY, "1.1.0:x"), at(T + 3 * DAY, "1.1.0:x"), at(T + 5 * DAY, "1.1.0:x")));
        assertEquals("marked urgent", "- 1.1.0", looks(null, at(T, "1.1.0!"), at(T + DAY, "1.1.0!")));
        assertEquals("no answer counts for nothing", "- - - - -", looks(null, at(T, "1.1.0"), at(T + DAY, "1.1.0?"), at(T + 2 * DAY, "1.1.0?"), at(T + 3 * DAY, "1.1.0?"), at(T + 4 * DAY, "1.1.0")));
        assertEquals("the clock put forward", "- - -", looks(null, at(T, "1.1.0"), at(T + 900 * DAY, "1.1.0"), at(T + 900 * DAY + HOUR, "1.1.0")));
        assertEquals("the clock put back", "- - - - 1.1.0", looks(null, at(T, "1.1.0"), at(T - 900 * DAY, "1.1.0"), at(T - 899 * DAY, "1.1.0"), at(T - 898 * DAY, "1.1.0"), at(T - 897 * DAY, "1.1.0")));
        assertEquals("first seen with the clock at 1970", "- - -", looks(null, at(0, "1.1.0"), at(T, "1.1.0"), at(T + HOUR, "1.1.0")));
        assertEquals("the same and older ones", "- - -", looks(null, at(T, "1.0.0 0.9.0"), at(T + 9 * DAY, "1.0.0 0.9.0"), at(T + 18 * DAY, "0.9.0")));
        assertEquals("two hours early on the last day", "- - - 1.1.0", looks(null, at(T, "1.1.0"), at(T + DAY, "1.1.0"), at(T + 2 * DAY, "1.1.0"), at(T + 3 * DAY - 2 * HOUR, "1.1.0")));
        assertEquals("nor the one that failed, nor one below it", "- - - -", looks("1.2.0", at(T, "1.2.0 1.1.0"), at(T + DAY, "1.2.0 1.1.0"), at(T + 2 * DAY, "1.2.0 1.1.0"), at(T + 3 * DAY, "1.2.0 1.1.0")));
    }

    private static byte[] bytes(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }

    private static byte[] strings(String start, byte[]... parts) throws Exception {
        ByteArrayOutputStream all = new ByteArrayOutputStream();
        DataOutputStream out = new DataOutputStream(all);
        out.write(bytes(start));
        for (byte[] part : parts) {
            out.writeInt(part.length);
            out.write(part);
        }
        return all.toByteArray();
    }

    private static byte[] key(KeyPair pair) throws Exception {
        byte[] whole = pair.getPublic().getEncoded();
        return strings("", bytes("ssh-ed25519"), Arrays.copyOfRange(whole, whole.length - 32, whole.length));
    }

    /** As `ssh-keygen -Y sign -n namespace` writes it. */
    private static byte[] sign(KeyPair pair, String namespace, byte[] what) throws Exception {
        byte[] none = {};
        Signature signer = Signature.getInstance("Ed25519");
        signer.initSign(pair.getPrivate());
        signer.update(strings("SSHSIG", bytes(namespace), none, bytes("sha512"), MessageDigest.getInstance("SHA-512").digest(what)));
        byte[] parts = strings("", key(pair), bytes(namespace), none, bytes("sha512"), strings("", bytes("ssh-ed25519"), signer.sign()));
        ByteArrayOutputStream blob = new ByteArrayOutputStream();
        blob.write(bytes("SSHSIG"));
        blob.write(new byte[] { 0, 0, 0, 1 });
        blob.write(parts);
        return bytes("-----BEGIN SSH SIGNATURE-----\n" + Base64.getMimeEncoder(70, bytes("\n")).encodeToString(blob.toByteArray()) + "\n-----END SSH SIGNATURE-----\n");
    }

    @Test
    public void nothingButWhatWasSignedForThatVersionIsARelease() throws Exception {
        KeyPair own = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
        KeyPair stranger = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
        String signers = "# A comment.\n# Needed: 1\nreleases@moose namespaces=\"git,moose-release\" ssh-ed25519 " + Base64.getEncoder().encodeToString(key(own)) + " Moose releases\n";
        byte[] about = bytes("Moose v1.1.0\ncommit a\nurgent yes\n");
        String apk = "0".repeat(64);
        byte[] sums = bytes(Releases.sha256(about) + "  RELEASE\n" + apk + "  moose-android.apk\n");
        byte[] signature = sign(own, "moose-release", sums);

        Releases.Said said = Releases.read("1.1.0", sums, List.of(signature), about, null, "moose-android.apk", signers);
        assertEquals(new Releases.Said(Releases.sha256(sums), true, apk, null), said);
        byte[] other = bytes(new String(sums, StandardCharsets.UTF_8).replace(apk, "1".repeat(64)));
        assertSame("another list", Releases.Said.GONE, Releases.read("1.1.0", other, List.of(signature), about, null, "moose-android.apk", signers));
        assertSame("another key", Releases.Said.GONE, Releases.read("1.1.0", sums, List.of(sign(stranger, "moose-release", sums)), about, null, "moose-android.apk", signers));
        assertSame("a tag's signature", Releases.Said.GONE, Releases.read("1.1.0", sums, List.of(sign(own, "git", sums)), about, null, "moose-android.apk", signers));
        assertSame("no signature", Releases.Said.GONE, Releases.read("1.1.0", sums, List.of(bytes("")), about, null, "moose-android.apk", signers));
        assertSame("another RELEASE", Releases.Said.GONE, Releases.read("1.1.0", sums, List.of(signature), bytes("Moose v1.1.0\n"), null, "moose-android.apk", signers));
        assertSame("an older one under a newer number", Releases.Said.GONE, Releases.read("1.2.0", sums, List.of(signature), about, null, "moose-android.apk", signers));
        for (int cut = 0; cut < signature.length; cut += 9) assertFalse(Releases.signed(signers, sums, List.of(Arrays.copyOf(signature, cut))));
    }

    @Test
    public void theKeysTheProjectSignsWithAreRead() throws Exception {
        assertTrue(BuildConfig.RELEASE_SIGNERS.contains("releases@moose namespaces=\"git,moose-release\" ssh-ed25519 "));
        assertFalse(Releases.signatureFiles(BuildConfig.RELEASE_SIGNERS).isEmpty());
        assertNull(Releases.listOf("nonsense"));
        assertNull("a file named twice", Releases.listOf("0".repeat(64) + "  a\n" + "1".repeat(64) + "  a\n"));
    }

    @Test
    public void onlyThisAppNewerAndOfTheReleaseSCertificateIsAnUpdate() {
        String own = "io.github.commvnist.moose";
        String certificate = BuildConfig.RELEASE_CERTIFICATE;
        assertTrue(AppUpdate.isUpdate(own, "1.1.0", 24, certificate, own, "1.1.0", 23));
        assertFalse(AppUpdate.isUpdate("org.example", "1.1.0", 24, certificate, own, "1.1.0", 23));
        assertFalse(AppUpdate.isUpdate(own, "1.0.9", 24, certificate, own, "1.1.0", 23));
        assertFalse(AppUpdate.isUpdate(own, "1.1.0", 23, certificate, own, "1.1.0", 23));
        assertFalse(AppUpdate.isUpdate(own, "1.1.0", 22, certificate, own, "1.1.0", 23));
        assertFalse(AppUpdate.isUpdate(own, "1.1.0", 24, certificate.replace('0', '1'), own, "1.1.0", 23));
    }

    @Test
    public void whatIsKnownIsKeptAndNonsenseLeftOut() throws Exception {
        File file = new File(Files.createTempDirectory("moose-notes").toFile(), "updates/notes");
        UpdateNotes notes = UpdateNotes.read(file);
        assertNull(notes.auto);
        String sums = "a".repeat(64);
        notes.auto = true;
        notes.looked = T;
        notes.waiting.add(new Releases.Waiting("1.2.0", sums, true, 5, T));
        notes.waiting.add(new Releases.Waiting("1.1.0", sums, false, 0, -1));
        notes.ready = "1.1.0";
        notes.readySums = sums;
        notes.failed = "1.0.5";
        notes.why = "FULL";
        notes.told = "1.2.0";
        notes.known = new ReleaseHistory.Known(7, List.of(sums, "b".repeat(64)));
        notes.hides = new UpdateNotes.Hides("1.3.0", new ReleaseHistory.Fork(7, sums, "c".repeat(64)), true);
        notes.ran = "1.0.0";
        notes.missing = new UpdateNotes.Missing(T, false);
        notes.write();
        UpdateNotes read = UpdateNotes.read(file);
        assertEquals(notes.waiting, read.waiting);
        assertEquals(List.of(true, T, "1.1.0", sums, "1.0.5", "FULL", "1.2.0"), List.of(read.auto, read.looked, read.ready, read.readySums, read.failed, read.why, read.told));
        assertEquals(List.of(notes.known, notes.hides, "1.0.0", notes.missing), List.of(read.known, read.hides, read.ran, read.missing));
        assertNull(read.ranSums);

        read.tidy("1.1.0");
        assertEquals(List.of("1.2.0"), read.waiting.stream().map(Releases.Waiting::version).toList());
        assertNull("what runs is no longer ready", read.ready);
        assertNull(read.failed);

        Files.writeString(file.toPath(), "waiting 1.1.0 x - 1 2\nwaiting 1.1.0 " + sums + " - many 2\nready ../x " + sums + "\nlooked soon\n\nauto\nknown 3\nknown 3 x\nknown x " + sums + "\nhides 1.1.0 1 x y -\nran x y\nmissing soon -\n");
        read = UpdateNotes.read(file);
        assertEquals(List.of(), read.waiting);
        assertNull(read.ready);
        assertNull(read.auto);
        assertNull(read.known);
        assertNull(read.hides);
        assertNull(read.ran);
        assertNull(read.missing);
    }
}
