package io.github.commvnist.moose;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertThrows;
import static org.junit.Assert.assertTrue;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.List;
import org.junit.Test;

/** Saving a message's file on Android: its name, and its bytes written in pieces. */
public class SavesTest {
    /** A store in memory, keeping what each save got and how it ended. */
    static final class Memory implements Saves.Store {
        final List<Kept> kept = new ArrayList<>();

        @Override
        public Saves.Target create(String name, String type) {
            Kept k = new Kept(name, type);
            kept.add(k);
            return k;
        }
    }

    static class Kept implements Saves.Target {
        final String name;
        final String type;
        final ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        String state = "open";

        Kept(String name, String type) {
            this.name = name;
            this.type = type;
        }

        @Override
        public OutputStream stream() {
            return bytes;
        }

        @Override
        public String finish() {
            state = "finished";
            return "Downloads/" + name;
        }

        @Override
        public void abort() {
            state = "aborted";
        }
    }

    private static String b64(byte[] bytes, int from, int to) {
        return Base64.getEncoder().encodeToString(Arrays.copyOfRange(bytes, from, to));
    }

    @Test
    public void aFileWrittenInPiecesArrivesWholeAndSaysWhereItWent() throws IOException {
        byte[] file = new byte[2_500_001];
        for (int i = 0; i < file.length; i++) file[i] = (byte) (i * 7 + (i >> 11));
        Memory store = new Memory();
        Saves saves = new Saves(store);
        String handle = saves.open("report.pdf", "application/pdf");
        for (int at = 0; at < file.length; at += Saves.PIECE) {
            saves.write(handle, b64(file, at, Math.min(file.length, at + Saves.PIECE)));
        }
        assertEquals("Downloads/report.pdf", saves.finish(handle));
        Kept kept = store.kept.get(0);
        assertEquals("finished", kept.state);
        assertEquals("application/pdf", kept.type);
        assertEquals(file.length, kept.bytes.size());
        assertArrayEquals(file, kept.bytes.toByteArray());
        // Finished: the handle is spent.
        assertThrows(IOException.class, () -> saves.write(handle, b64(file, 0, 1)));
    }

    @Test
    public void anEmptyFileIsSavedEmpty() throws IOException {
        Memory store = new Memory();
        Saves saves = new Saves(store);
        String handle = saves.open("empty.txt", "text/plain");
        saves.finish(handle);
        assertEquals(0, store.kept.get(0).bytes.size());
    }

    @Test
    public void aPieceOverAMegabyteIsRefusedAndTheSaveLeavesNothing() throws IOException {
        Memory store = new Memory();
        Saves saves = new Saves(store);
        String handle = saves.open("big.bin", "application/octet-stream");
        byte[] exactly = new byte[Saves.PIECE];
        saves.write(handle, b64(exactly, 0, exactly.length));
        byte[] over = new byte[Saves.PIECE + 1];
        assertThrows(IOException.class, () -> saves.write(handle, b64(over, 0, over.length)));
        assertEquals("aborted", store.kept.get(0).state);
        assertThrows(IOException.class, () -> saves.finish(handle));
    }

    @Test
    public void aPieceThatIsntBase64AbortsTheSave() throws IOException {
        Memory store = new Memory();
        Saves saves = new Saves(store);
        String handle = saves.open("a.bin", "application/octet-stream");
        assertThrows(IOException.class, () -> saves.write(handle, "not base64!"));
        assertEquals("aborted", store.kept.get(0).state);
    }

    @Test
    public void anAbortedSaveLeavesNothingAndAnUnknownHandleIsRefused() throws IOException {
        Memory store = new Memory();
        Saves saves = new Saves(store);
        String handle = saves.open("a.bin", "application/octet-stream");
        saves.abort(handle);
        assertEquals("aborted", store.kept.get(0).state);
        assertThrows(IOException.class, () -> saves.write(handle, ""));
        assertThrows(IOException.class, () -> saves.write("made-up", ""));
        saves.abort("made-up");
    }

    @Test
    public void savesLeftOpenByAPageThatWentAwayAreGivenUp() throws IOException {
        Memory store = new Memory();
        Saves saves = new Saves(store);
        for (int i = 0; i < Saves.OPEN_AT_ONCE; i++) saves.open(String.valueOf(i), "text/plain");
        saves.abortAll();
        for (Kept kept : store.kept) assertEquals("aborted", kept.state);
        // Room again for the next page's saves.
        saves.open("next", "text/plain");
    }

    @Test
    public void atMostFourSavesAreOpenAtOnce() throws IOException {
        Saves saves = new Saves(new Memory());
        String first = saves.open("1", "text/plain");
        for (int i = 2; i <= Saves.OPEN_AT_ONCE; i++) saves.open(String.valueOf(i), "text/plain");
        assertThrows(IOException.class, () -> saves.open("5", "text/plain"));
        saves.finish(first);
        saves.open("5", "text/plain");
    }

    @Test
    public void namesKeepToOneFileInDownloads() {
        assertEquals("notes.txt", Saves.safeName("notes.txt"));
        assertEquals("Ünïcødé 名前.png", Saves.safeName("Ünïcødé 名前.png"));
        for (String name : new String[] {"../../etc/passwd", "..\\..\\boot.ini", "a/b", "C:\\x"}) {
            String safe = Saves.safeName(name);
            assertFalse(safe, safe.contains("/") || safe.contains("\\") || safe.contains(":"));
            assertFalse(safe, safe.startsWith("."));
        }
        assertEquals("bashrc", Saves.safeName(".bashrc"));
        assertEquals("a_b", Saves.safeName("a\nb"));
        assertEquals("a_b", Saves.safeName("a\u0000b"));
        assertEquals("file", Saves.safeName(""));
        assertEquals("file", Saves.safeName("..."));
        assertEquals("file", Saves.safeName(null));
        assertEquals("ends", Saves.safeName("ends. "));
    }

    @Test
    public void aLongNameIsCutKeepingItsExtension() {
        String stem = "x".repeat(300);
        String safe = Saves.safeName(stem + ".tar.gz");
        assertEquals(Saves.NAME_MAX, safe.length());
        assertTrue(safe, safe.endsWith(".gz"));
        assertEquals(Saves.NAME_MAX, Saves.safeName("y".repeat(Saves.NAME_MAX)).length());
        assertEquals(Saves.NAME_MAX, Saves.safeName("y".repeat(Saves.NAME_MAX + 1)).length());
        // Characters, not UTF-16 units: no surrogate pair is cut in two.
        String emoji = Saves.safeName("😀".repeat(200));
        assertEquals(Saves.NAME_MAX, emoji.codePointCount(0, emoji.length()));
    }

    @Test
    public void onlyAPlainMediaTypeIsKept() {
        assertEquals("image/png", Saves.safeType("image/png"));
        assertEquals("application/vnd.oasis.opendocument.text", Saves.safeType("application/vnd.oasis.opendocument.text"));
        for (String type : new String[] {null, "", "png", "image/png; charset=x", "../x", "IMAGE/PNG"}) {
            assertEquals(String.valueOf(type), "application/octet-stream", Saves.safeType(type));
        }
    }

    @Test
    public void aNameAndroidHasNoNumberLeftForGetsTheTime() throws IOException {
        List<String> names = new ArrayList<>();
        Saves saves = new Saves((name, type) -> {
            names.add(name);
            // As MediaStore does at the 32nd file of a name.
            if (name.equals("image.png")) throw new IllegalStateException("Failed to build unique file: image.png");
            return new Kept(name, type);
        });
        String handle = saves.open("image.png", "image/png");
        assertTrue(names.toString(), names.get(1).matches("image \\d{13}\\.png"));
        assertEquals("Downloads/" + names.get(1), saves.finish(handle));
    }

    @Test
    public void whatAndroidThrowsIsToldAndEndsTheSave() throws IOException {
        Saves none = new Saves((name, type) -> {
            throw new IllegalArgumentException("Volume external_primary not found");
        });
        assertEquals("Downloads aren't available.", assertThrows(IOException.class, () -> none.open("a", "b/c")).getMessage());

        List<Kept> kept = new ArrayList<>();
        Saves saves = new Saves((name, type) -> {
            Kept one = new Kept(name, type) {
                @Override
                public String finish() {
                    throw new IllegalStateException("gone");
                }
            };
            kept.add(one);
            return one;
        });
        for (int i = 0; i <= Saves.OPEN_AT_ONCE; i++) {
            String handle = saves.open("a", "b/c");
            assertEquals("The file couldn't be saved.", assertThrows(IOException.class, () -> saves.finish(handle)).getMessage());
            assertEquals("aborted", kept.get(i).state);
        }
    }
}
