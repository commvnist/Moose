package io.github.commvnist.moose;

import android.content.Context;
import android.util.Log;
import java.io.ByteArrayOutputStream;
import java.io.EOFException;
import java.io.File;
import java.io.IOException;
import java.io.UncheckedIOException;
import java.net.URI;
import java.nio.ByteBuffer;
import java.nio.channels.FileChannel;
import java.nio.channels.FileLock;
import java.nio.charset.StandardCharsets;
import java.nio.file.DirectoryIteratorException;
import java.nio.file.DirectoryStream;
import java.nio.file.Files;
import java.nio.file.NoSuchFileException;
import java.nio.file.NotDirectoryException;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.nio.file.StandardCopyOption;
import java.nio.file.StandardOpenOption;
import java.nio.file.attribute.BasicFileAttributes;
import java.nio.file.attribute.FileTime;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.function.Consumer;
import java.util.zip.CRC32;

/**
 * What a full disk leaves of the page's databases, mended before the WebView
 * opens them: the same as the desktop app does (desktop/src/mend.js, which
 * says why), and tested on the same cases (desktop/tests/mend-cases.txt and
 * mend-lives.txt).
 *
 * Two things differ here. The WebView has the databases open in the app's own
 * process, so that shows in the process's own files. And no copy is kept: on a
 * phone nobody could open one. So what is cut is gone, and nothing is cut but
 * what two looks at the files found alike.
 */
final class Mend {
    private static final int BLOCK = 32_768;
    private static final int HEAD = 7;
    /** Beside the databases: a file for each that something is still to be done or said of (`State`). */
    private static final String STATES = "Mending";
    /** In there too: only room, for a note on a full disk. */
    private static final String SPARE = "room";
    private static final int SPARE_BYTES = 16_384;
    /** In place of a database's name: all of those not named. */
    static final String ANY = "*";
    /** The most changes that failed writes may have counted behind the last whole one. */
    private static final long CHANGES = 1_000_000;
    /** What every table ends with. */
    private static final byte[] TABLE_ENDS = { 0x57, (byte) 0xfb, (byte) 0x80, (byte) 0x8b, 0x24, 0x75, 0x47, (byte) 0xdb };
    /** How long the WebView may take to let go of the databases. */
    private static final long LET_GO_MS = 5_000;
    /** How long the app's start waits, with nothing on the screen yet. The page then waits itself: nothing of it opens a database before `mendStart` is answered (web/src/shared/disk.ts, `mayOpen`). */
    private static final long START_MS = 700;

    static final String FULL = "full";
    /** Something has them open, or writes to them. */
    static final String LATER = "later";
    /** They, or what is noted beside them, couldn't be read or written: waiting doesn't help. */
    static final String UNREAD = "unread";

    /** One after the other, as each looks at the same files: somebody may sign in anew while they are still being mended. */
    static final ExecutorService WORK = Executors.newSingleThreadExecutor();
    private static final Answers ANSWERS = new Answers();

    /** What came of a mending: how many files were cut, and whether nothing damaged was left as it is; or why nothing may be opened. */
    static final class Came {
        final int mended;
        final boolean whole;
        final String error;
        /** When something went with more than an unfinished write, until the person has read of it; else 0. */
        long back = 0;
        /** The mark of the sign-in that was signed out or deleted here, and is to go where it is found all the same; empty where what is noted can't be read, null where nobody left. */
        String out = null;

        Came(int mended, boolean whole) {
            this.mended = mended;
            this.whole = whole;
            this.error = null;
        }

        Came(String error) {
            this.mended = 0;
            this.whole = false;
            this.error = error;
        }
    }

    /** What only the system does. */
    interface Phone {
        /** Whether anything has the database in `folder` open. */
        boolean opened(Path folder) throws IOException;

        default Bytes read(Path log) throws IOException {
            return new Bytes(log);
        }

        default void cut(Path log, int until) throws IOException {
            try (FileChannel file = FileChannel.open(log, StandardOpenOption.WRITE)) {
                file.truncate(until);
                file.force(true);
            }
        }

        default void write(Path file, byte[] says) throws IOException {
            Files.write(file, says);
        }

        /** Makes some room on a full disk with what is stored only to be faster; false where nothing went. */
        default boolean makesRoom() {
            return false;
        }
    }

    private final Path profile;
    private final Consumer<String> say;
    private final Phone phone;
    private final long wait;

    Mend(Path profile, Consumer<String> say, Phone phone, long wait) {
        this.profile = profile;
        this.say = say;
        this.phone = phone;
        this.wait = wait;
    }

    private static Mend of(Context context) {
        return new Mend(profile(context).toPath(), text -> Log.w("Moose", text), new Phone() {
            @Override
            public boolean opened(Path folder) throws IOException {
                return isOpen(folder);
            }

            // Android empties it too where room is short, also while the app runs.
            @Override
            public boolean makesRoom() {
                return deletes(new File(context.getCacheDir(), "WebView"));
            }
        }, LET_GO_MS);
    }

    /** Deletes the files in `at`, as many as it can; false where none went. */
    static boolean deletes(File at) {
        File[] inside = at.listFiles();
        if (inside == null) return at.delete();
        boolean some = false;
        for (File file : inside) some |= deletes(file);
        return some;
    }

    static File profile(Context context) {
        return new File(context.getDataDir(), "app_webview/Default");
    }

    /** Before the app's first WebView is made. */
    static void beforeStart(Context context) {
        ANSWERS.beforeStart(of(context), START_MS);
    }

    /** What the page asks, on WORK. */
    static Came asked(Context context, String when, String origin) {
        return ANSWERS.asked(of(context), when, origin);
    }

    /** What came of the mendings of one run of the app: for each server by the name of its database, and only touched on WORK. */
    static final class Answers {
        private Future<?> atStart;
        /** What came of it last. */
        private final Map<String, Came> came = new HashMap<>();
        /** Those whose page has had that from the start. One loaded anew may come after a disk that filled up since. */
        private final Set<String> told = new HashSet<>();
        /** Those the person has opened though they couldn't be mended, until they are whole again. */
        private final Set<String> anyway = new HashSet<>();

        /** Mends all, and waits for that so long. */
        void beforeStart(Mend mend, long most) {
            if (atStart != null) return;
            atStart = WORK.submit(() -> look(mend, null));
            WORK.submit(mend::keepSpare);
            try {
                atStart.get(most, TimeUnit.MILLISECONDS);
            } catch (TimeoutException | ExecutionException e) {
                mend.say.accept("the databases' mending isn't done: " + e);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }

        /**
         * "mendStart", "mendKeep": what came of it as the app started. "mendAgain":
         * after a full disk, with nothing open. "mendAnyway": the person's word that
         * they are to be opened all the same. "mendTold" with the `back` it was
         * told: the person has read what went then. "mendLeaves" with the mark of its
         * sign-in: the account is to go, noted before anything of it does; "mendStays": it
         * isn't, after all. "mendGone" with the same mark: the account is signed out, deleted
         * or shut out here, or was found again after that; noted beside the databases, as what is stored
         * in them may be damaged just then. "mendNew": what is there is nobody's: it
         * is deleted next, or a new account stored. All others are about a copy, and
         * there is none here.
         */
        Came asked(Mend mend, String when, String origin) {
            String name = nameOf(origin);
            try {
                if (when.startsWith("mendTold ")) {
                    mend.told(name, Long.parseLong(when.substring(9)));
                    return new Came(0, true);
                }
                if (when.startsWith("mendLeaves ")) {
                    mend.leaves(name, when.substring(11));
                    return new Came(0, true);
                }
                if (when.startsWith("mendGone ")) {
                    mend.tell(name, when.substring(9));
                    return new Came(0, true);
                }
                switch (when) {
                    case "mendAnyway":
                        anyway.add(name);
                        return new Came(0, false);
                    case "mendStays":
                        mend.leaves(name, null);
                        return new Came(0, true);
                    case "mendNew":
                        mend.tell(name, null);
                        return new Came(0, true);
                    case "mendStart":
                    case "mendKeep":
                    case "mendAgain":
                        break;
                    default:
                        return new Came(0, true);
                }
            } catch (IOException | RuntimeException e) {
                mend.say.accept("what became of the account couldn't be noted beside its databases: " + e);
                return new Came(why(e));
            }
            Came is = of(name);
            if (when.equals("mendAgain") || !told.add(name) || is.error != null) {
                look(mend, name);
                is = of(name);
            }
            if (is.error != null) return is;
            // With what is to be said since an earlier run.
            try {
                State state = mend.stateOf(name);
                Came all = new Came(is.mended, is.whole);
                all.back = state.back;
                all.out = state.out;
                return all;
            } catch (IOException e) {
                // What is noted of it can't be read just now, and nothing may be opened without.
                return anyway.contains(name) ? is : new Came(UNREAD);
            }
        }

        private Came of(String name) {
            Came its = came.get(name);
            if (its == null) its = came.get(ANY);
            return its == null ? new Came(UNREAD) : its;
        }

        /** Mends the database `only`, or all where that is null. */
        private void look(Mend mend, String only) {
            // Whatever ends this, nothing that wasn't looked at counts as whole.
            came.put(only == null ? ANY : only, only != null && anyway.contains(only) ? new Came(0, false) : new Came(UNREAD));
            Map<String, Came> now;
            try {
                now = mend.databases(anyway, only);
            } catch (Throwable e) {
                mend.say.accept("the databases couldn't be mended: " + e);
                return;
            }
            // Nothing is stored for the others.
            came.put(only == null ? ANY : only, new Came(0, true));
            came.putAll(now);
            now.forEach((name, its) -> {
                if (its.error == null && its.whole) anyway.remove(name);
            });
        }
    }

    /**
     * The bytes of a log, read in pieces: one may be larger than the memory an app
     * gets. A piece that can't be read, or isn't all there, ends the reading:
     * nothing is known then.
     */
    static final class Bytes implements AutoCloseable {
        private static final int PIECE = 1 << 16;
        final int length;
        private final FileChannel file;
        /** The last two, as a record may lie across an end. */
        private final byte[][] pieces = new byte[2][];
        private final int[] which = { -1, -1 };
        private int last = 0;

        Bytes(byte[] all) {
            file = null;
            length = all.length;
            pieces[0] = all;
        }

        Bytes(Path at) throws IOException {
            file = FileChannel.open(at, StandardOpenOption.READ);
            long size = file.size();
            if (size > Integer.MAX_VALUE - 2 * BLOCK) {
                file.close();
                throw new IOException(name(at) + " is too large to be read");
            }
            length = (int) size;
        }

        @Override
        public void close() throws IOException {
            if (file != null) file.close();
        }

        private byte[] piece(int n) {
            if (which[last] == n) return pieces[last];
            last ^= 1;
            if (which[last] == n) return pieces[last];
            which[last] = -1;
            long from = (long) n * PIECE;
            ByteBuffer into = ByteBuffer.wrap(new byte[(int) Math.min(PIECE, length - from)]);
            try {
                while (into.hasRemaining()) if (file.read(into, from + into.position()) < 0) throw new EOFException("a log is shorter than it was");
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
            which[last] = n;
            return pieces[last] = into.array();
        }

        byte at(int i) {
            return file == null ? pieces[0][i] : piece(i / PIECE)[i % PIECE];
        }

        byte[] part(int from, int to) {
            byte[] part = new byte[to - from];
            for (int i = from; i < to; ) {
                byte[] in = file == null ? pieces[0] : piece(i / PIECE);
                int at = file == null ? i : i % PIECE;
                int many = Math.min(to - i, in.length - at);
                System.arraycopy(in, at, part, i - from, many);
                i += many;
            }
            return part;
        }

        /** What tells it from other bytes. */
        long digest() {
            CRC32 sum = new CRC32();
            for (int i = 0; i < length; i += PIECE) sum.update(part(i, Math.min(length, i + PIECE)));
            return sum.getValue();
        }
    }

    private static final int[] CRC = new int[256];

    static {
        for (int n = 0; n < 256; n++) {
            int c = n;
            for (int i = 0; i < 8; i++) c = (c & 1) != 0 ? (c >>> 1) ^ 0x82f63b78 : c >>> 1;
            CRC[n] = c;
        }
    }

    /** The checksum LevelDB keeps of the bytes: a CRC-32C, turned and moved on. (Android has CRC32C from version 14 on.) */
    static int checksum(byte[] bytes, int from, int to) {
        int c = -1;
        for (int i = from; i < to; i++) c = CRC[(c ^ bytes[i]) & 255] ^ (c >>> 8);
        return Integer.rotateRight(~c, 15) + 0xa282ead8;
    }

    private static int lengthAt(Bytes log, int at) {
        return log.at(at + 4) & 255 | (log.at(at + 5) & 255) << 8;
    }

    /** The number in the four bytes at `at`, the lowest first. */
    private static long littleAt(Bytes bytes, int at) {
        return bytes.at(at) & 255L | (bytes.at(at + 1) & 255L) << 8 | (bytes.at(at + 2) & 255L) << 16 | (bytes.at(at + 3) & 255L) << 24;
    }

    private static boolean isRight(Bytes log, int at, int end) {
        return checksum(log.part(at + 6, end), 0, end - at - 6) == (int) littleAt(log, at);
    }

    /**
     * Where the record, or part of one, at `at` ends; -1 where none is whole
     * there. Its kind is the byte at `at` + 6. `anywhere`: also one that runs
     * past the end of its block, as LevelDB leaves none but behind a broken
     * write.
     */
    private static int recordAt(Bytes log, int at, boolean anywhere) {
        if (at + HEAD > log.length) return -1;
        int end = at + HEAD + lengthAt(log, at);
        // 1: a whole record; 2, 3 and 4: its first part, one between, its last.
        int kind = log.at(at + 6);
        if (kind < 1 || kind > 4 || !anywhere && end > at + BLOCK - at % BLOCK || end > log.length) return -1;
        return isRight(log, at, end) ? end : -1;
    }

    /** Whether the record at `at` is a whole one but for a bit of what it says of its length or its kind. */
    private static boolean turned(Bytes log, int at) {
        int length = lengthAt(log, at);
        for (int bit = 0; bit < 16; bit++) {
            int end = at + HEAD + (length ^ 1 << bit);
            if (end <= log.length && isRight(log, at, end)) return true;
        }
        if (at + HEAD + length > log.length) return false;
        byte[] as = log.part(at, at + HEAD + length);
        for (int bit = 0; bit < 8; bit++) {
            as[6] ^= (byte) (1 << bit);
            if (checksum(as, 6, as.length) == (int) littleAt(log, at)) return true;
            as[6] ^= (byte) (1 << bit);
        }
        return false;
    }

    /** A whole write: where it ends, its number, and that of the one after it. */
    private static final class Write {
        final int end;
        final long number;
        final long next;

        private Write(int end, long number, long next) {
            this.end = end;
            this.number = number;
            this.next = next;
        }
    }

    /** No number: LevelDB's have 56 bits. */
    private static final long NONE = -1;

    private static int kindAt(Bytes log, int at) {
        return at + HEAD <= log.length ? log.at(at + 6) : 0;
    }

    private static long numberAt(Bytes bytes, int at) {
        return littleAt(bytes, at + 4) << 32 | littleAt(bytes, at);
    }

    /** The whole write that begins at `at`; null where none does. `anywhere`: as for `recordAt`. */
    private static Write writeAt(Bytes log, int at, boolean anywhere) {
        int kind = kindAt(log, at);
        if (kind != 1 && kind != 2) return null;
        // A checksum takes long, and most often these are other bytes.
        if (lengthAt(log, at) >= 8 && at + HEAD + 8 <= log.length && log.at(at + HEAD + 7) != 0) return null;
        // The first bytes of it: its number, and the count of its changes.
        ByteArrayOutputStream start = new ByteArrayOutputStream();
        for (int from = at; ; ) {
            int end = recordAt(log, from, anywhere);
            if (end < 0 || log.at(from + 6) > 2 != from > at) return null;
            byte[] some = log.part(from + HEAD, Math.min(end, from + HEAD + 12));
            start.write(some, 0, some.length);
            kind = log.at(from + 6);
            from = end;
            if (kind == 2 || kind == 3) continue;
            Bytes says = new Bytes(start.toByteArray());
            if (says.length < 12 || says.at(7) != 0) return null;
            return new Write(from, numberAt(says, 0), numberAt(says, 0) + littleAt(says, 8));
        }
    }

    /** Whether what begins at `at` says that it is a write that may come `next`, which is `NONE` where it isn't known. */
    private static boolean follows(Bytes log, int at, long next) {
        if (at + HEAD + 8 > log.length || log.at(at + 6) != 1 && log.at(at + 6) != 2) return false;
        long number = numberAt(log, at + HEAD);
        return next == NONE ? number >>> 56 == 0 : number >= next && number <= next + CHANGES;
    }

    /** Where the write that failed at `at` was to end, by the last head of it that is there; one more where another was to follow. */
    private static int wasToEnd(Bytes log, int at) {
        int from = at;
        for (int end = recordAt(log, from, true); end >= 0 && (log.at(from + 6) == 2 || log.at(from + 6) == 3); end = recordAt(log, from, true)) {
            from = end;
            if (from + HEAD > log.length) return from + HEAD;
            if (log.at(from + 6) != 3 && log.at(from + 6) != 4) return from;
        }
        return from + HEAD + lengthAt(log, from) + (log.at(from + 6) == 2 || log.at(from + 6) == 3 ? 1 : 0);
    }

    /** Where from `first` on the beginning of a write that failed says its number (`follows`), or the log ends within that; -1 where none does. Of those before it no more may be there than their heads, each right behind the other. */
    private static int failedAt(Bytes log, int first, long next) {
        for (int at = first, to = first; at <= to; at++) {
            if (at + HEAD + 8 > log.length || follows(log, at, next)) return at;
            if (log.at(at + 6) == 1 || log.at(at + 6) == 2) to = at + HEAD + 7;
        }
        return -1;
    }

    /**
     * Whether nothing stands in `log` from `from` on but a write that failed, and
     * the beginnings of others within what that was to take. Else something that
     * was stored may be damaged there, or stand whole behind a broken one.
     */
    private static boolean isFailed(Bytes log, int from, long next) {
        // The end of a block is filled up, where no head has room.
        int left = BLOCK - from % BLOCK;
        int first = left < HEAD ? from + left : from;
        // Too little to say what it was to be, and for any whole one.
        if (log.length - first < HEAD + 12) return true;
        // All of one that is there was stored, whatever it looks like now.
        if (wasToEnd(log, first) <= log.length || turned(log, first)) return false;
        // The first part of one may have been too short for its number.
        boolean isShort = lengthAt(log, first) < 8 && log.at(first + 6) == 2 && recordAt(log, first, false) >= 0;
        if (!isShort && failedAt(log, first, next) < 0) return false;
        for (int at = first; at < log.length; at++) if ((follows(log, at, next) || lengthAt(log, Math.min(at, log.length - 6)) < 8) && writeAt(log, at, true) != null) return false;
        return true;
    }

    /**
     * How much of a log is right: up to the last whole write that LevelDB reads,
     * all of it where nothing is wrong. What may stand whole behind a broken one is
     * never taken: others choose some of the bytes there.
     */
    static final class Reading {
        final int until;
        /** Whether something stored went behind that, or may have. */
        final boolean back;
        /** The number of its first write; `NONE` where it has none. */
        final long first;
        /** Where only zeros follow the last write: the number of the one after it. Else `NONE`. */
        final long next;

        private Reading(int until, boolean back, long first, long next) {
            this.until = until;
            this.back = back;
            this.first = first;
            this.next = next;
        }

        static Reading of(byte[] log) {
            return of(new Bytes(log));
        }

        static Reading of(Bytes log) {
            int until = 0;
            long first = NONE;
            long next = NONE;
            boolean zeros = false;
            for (int at = 0; at < log.length; ) {
                // LevelDB reads on over zeros up to a block's end, as the power leaves
                // them, and says nothing where they took the place of what was stored.
                int left = BLOCK - at % BLOCK;
                if (left < HEAD || isZeros(log, at, Math.min(at + left, log.length))) {
                    zeros |= left >= HEAD;
                    at += left;
                    continue;
                }
                Write write = writeAt(log, at, false);
                if (write == null || zeros && write.number != next) return new Reading(until, zeros || !isFailed(log, until, next), first, NONE);
                at = until = write.end;
                if (first == NONE) first = write.number;
                next = write.next;
                zeros = false;
            }
            // LevelDB would write on behind zeros at the end, and find none of that at the next start. Only those that fill a block up may stay.
            return zeros ? new Reading(until, true, first, next) : new Reading(log.length, false, first, NONE);
        }
    }

    /** How much of the list of tables is right; -1 where it is damaged but for an end that was cut off or is zeros, or nothing is left of it. Its records have no numbers. */
    static int rightOf(byte[] list) {
        return rightOf(new Bytes(list));
    }

    private static int rightOf(Bytes list) {
        int good = 0;
        // Within a record of more than one part.
        boolean inside = false;
        for (int at = 0; at < list.length; ) {
            int left = BLOCK - at % BLOCK;
            if (left < HEAD || !inside && isZeros(list, at, Math.min(at + left, list.length))) {
                at += left;
                // Not behind zeros at the end: LevelDB would write on there.
                if (!inside && left < HEAD) good = Math.min(at, list.length);
                continue;
            }
            int end = recordAt(list, at, false);
            if (end < 0 || list.at(at + 6) > 2 != inside) return isCutShort(list, at, inside) && good > 0 ? good : -1;
            inside = list.at(at + 6) == 2 || list.at(at + 6) == 3;
            at = end;
            if (!inside) good = at;
        }
        return good > 0 ? good : -1;
    }

    /** Whether the log simply ends within the record at `at`. */
    private static boolean isCutShort(Bytes log, int at, boolean inside) {
        if (log.length - at < HEAD || isZeros(log, at, log.length)) return true;
        int kind = log.at(at + 6);
        int end = at + HEAD + lengthAt(log, at);
        int block = at + BLOCK - at % BLOCK;
        if (kind < 1 || kind > 4 || kind > 2 != inside || end <= log.length || turned(log, at)) return false;
        return kind == 2 || kind == 3 ? end == block : end <= block;
    }

    /** What a record holds, its parts one behind the other. */
    private static final class Payload {
        final byte[] bytes;
        final int end;

        private Payload(byte[] bytes, int end) {
            this.bytes = bytes;
            this.end = end;
        }
    }

    /** The record that begins at `at`; null where it isn't whole. */
    private static Payload payloadAt(Bytes log, int at) {
        ByteArrayOutputStream parts = new ByteArrayOutputStream();
        for (boolean first = true; ; first = false) {
            int left = BLOCK - at % BLOCK;
            if (left < HEAD) at += left;
            int end = recordAt(log, at, false);
            if (end < 0) return null;
            int kind = log.at(at + 6);
            if (kind > 2 == first) return null;
            byte[] part = log.part(at + HEAD, end);
            parts.write(part, 0, part.length);
            at = end;
            if (kind == 1 || kind == 4) return new Payload(parts.toByteArray(), at);
        }
    }

    private static boolean isZeros(Bytes log, int from, int to) {
        for (; from < to; from++) if (log.at(from) != 0) return false;
        return true;
    }

    /**
     * Whether this process or another has the database in `folder` open:
     * LevelDB holds a lock on its file LOCK as long as it does. Its own locks
     * no process is told of, and closing the file here would let go of the
     * WebView's: so its open files are looked at first.
     */
    static boolean isOpen(Path folder) throws IOException {
        Path lock = folder.resolve("LOCK");
        if (holds(lock)) return true;
        try (FileChannel file = FileChannel.open(lock, StandardOpenOption.WRITE)) {
            FileLock got = file.tryLock();
            if (got == null) return true;
            got.release();
            return false;
        } catch (NoSuchFileException e) {
            return false;
        }
    }

    /** Whether this process has `file` open, by whatever name. */
    private static boolean holds(Path file) throws IOException {
        Object key;
        try {
            key = Files.readAttributes(file, BasicFileAttributes.class).fileKey();
        } catch (NoSuchFileException e) {
            return false;
        }
        try (DirectoryStream<Path> open = Files.newDirectoryStream(Paths.get("/proc/self/fd"))) {
            for (Path each : open) {
                try {
                    if (key.equals(Files.readAttributes(each, BasicFileAttributes.class).fileKey())) return true;
                } catch (IOException e) {
                    // Closed meanwhile, or no file.
                }
            }
        }
        return false;
    }

    /** Written through to the disk. */
    private static void sync(Path at) throws IOException {
        boolean isFolder = Files.isDirectory(at);
        try (FileChannel file = FileChannel.open(at, isFolder ? StandardOpenOption.READ : StandardOpenOption.WRITE)) {
            try {
                file.force(true);
            } catch (IOException e) {
                if (!isFolder || !isUnknown(e)) throw e;
            }
        }
    }

    /** Whether the file system says that it has no such call (EINVAL, ENOTSUP): only the system's words say so here. */
    static boolean isUnknown(IOException e) {
        String says = String.valueOf(e.getMessage());
        return says.contains("Invalid argument") || says.toLowerCase(Locale.ROOT).contains("not supported");
    }

    private static List<Path> in(Path folder) throws IOException {
        List<Path> all = new ArrayList<>();
        try (DirectoryStream<Path> each = Files.newDirectoryStream(folder)) {
            each.forEach(all::add);
        } catch (DirectoryIteratorException e) {
            throw e.getCause();
        }
        return all;
    }

    /** As `in`; nothing where that folder isn't there. */
    private static List<Path> inAny(Path folder) throws IOException {
        try {
            return in(folder);
        } catch (IOException e) {
            if (isNone(e)) return new ArrayList<>();
            throw e;
        }
    }

    /** Whether `e` says that a file isn't there. Any other error says nothing of that: the disk may not answer. */
    static boolean isNone(IOException e) {
        return e instanceof NoSuchFileException || e instanceof NotDirectoryException || String.valueOf(e.getMessage()).contains("Not a directory");
    }

    private static boolean isThere(Path at) throws IOException {
        try {
            Files.readAttributes(at, BasicFileAttributes.class);
            return true;
        } catch (IOException e) {
            if (isNone(e)) return false;
            throw e;
        }
    }

    /** What the file at `at` says; "" where there is none. */
    private static String text(Path at) throws IOException {
        try {
            return new String(Files.readAllBytes(at), StandardCharsets.UTF_8);
        } catch (IOException e) {
            if (isNone(e)) return "";
            throw e;
        }
    }

    private static String name(Path at) {
        return at.getFileName().toString();
    }

    /** Written to the disk before anything else goes on: what was there or `says`, whatever ends the app. */
    private void noteWhole(Path file, String says) throws IOException {
        noteWhole(file, says.getBytes(StandardCharsets.UTF_8));
    }

    private void noteWhole(Path file, byte[] says) throws IOException {
        Files.createDirectories(file.getParent());
        Path anew = file.resolveSibling(name(file) + ".new");
        phone.write(anew, says);
        sync(anew);
        Files.move(anew, file, StandardCopyOption.ATOMIC_MOVE);
        sync(file.getParent());
    }

    /**
     * What is to be done or said yet of a database here, in one small file:
     * written whole or not at all; none says nothing. The same as the desktop
     * app's (`State` in desktop/src/mend.js), a line for each.
     */
    static final class State {
        /** Its account was signed out or deleted here, or shut out from elsewhere, noted before anything of it goes: the mark of its sign-in. The page deletes one that is found with it all the same. Empty where what is noted can't be read: then the page asks the person. */
        String out = null;
        /** When something went, and the person hasn't read of it yet; else 0. */
        long back = 0;

        private static State read(String says) {
            State state = new State();
            for (String line : says.split("\n")) {
                String[] of = line.split(" ", 2);
                if (of[0].equals("out")) state.out = of.length == 2 && of[1].matches("[A-Za-z0-9_-]{1,64}") ? of[1] : "";
                else if (of.length == 2 && of[0].equals("back") && of[1].matches("\\d{1,18}")) state.back = Long.parseLong(of[1]);
                // Not as it is written here: it may have said that the account left.
                else if (!line.isEmpty() && state.out == null) state.out = "";
            }
            return state;
        }

        @Override
        public String toString() {
            return (out == null ? "" : out.isEmpty() ? "out\n" : "out " + out + "\n") + (back > 0 ? "back " + back + "\n" : "");
        }
    }

    State stateOf(String name) throws IOException {
        return State.read(text(profile.resolve(STATES).resolve(name)));
    }

    /** Has `state` be all that is known of the database `name`. The one from before or this, whatever ends the app; that nothing is needs no room. */
    private void setState(String name, State state) throws IOException {
        Path file = profile.resolve(STATES).resolve(name);
        String says = state.toString();
        if (says.isEmpty()) {
            if (!Files.deleteIfExists(file)) return;
        } else {
            try {
                noteWhole(file, says);
            } catch (IOException e) {
                // An account that left would be opened again.
                if (!isFull(e)) throw e;
                boolean some = Files.deleteIfExists(profile.resolve(STATES).resolve(SPARE));
                if (!(phone.makesRoom() || some)) throw e;
                noteWhole(file, says);
            }
            return;
        }
        sync(file.getParent());
    }

    /** Keeps a little room for such a note, for when the disk is full. */
    void keepSpare() {
        Path file = profile.resolve(STATES).resolve(SPARE);
        try {
            // One that a full disk cut short gives none.
            if (Files.exists(file) && Files.size(file) == SPARE_BYTES) return;
            byte[] room = new byte[SPARE_BYTES];
            Arrays.fill(room, (byte) 1);
            noteWhole(file, room);
        } catch (IOException | RuntimeException e) {
            say.accept("no room is kept for a note: " + e);
            try {
                Files.deleteIfExists(file.resolveSibling(SPARE + ".new"));
            } catch (IOException again) {
                // It is written over the next time.
            }
        }
    }

    /** Reads what LevelDB or Chromium wrote: numbers, and bytes with their length before them. */
    private static final class Reader {
        private final byte[] bytes;
        private double at;

        Reader(byte[] bytes, int at) {
            this.bytes = bytes;
            this.at = at;
        }

        boolean isMore() {
            return at < bytes.length;
        }

        /** The next number; none (NaN) where the bytes end within it. */
        double number() {
            double is = 0;
            for (double times = 1; isMore(); times *= 128) {
                byte part = bytes[(int) at++];
                is += (part & 127) * times;
                if (part >= 0) return is;
            }
            return Double.NaN;
        }

        void skip() {
            double size = number();
            at += size;
        }
    }

    /** What the list of tables says is stored. */
    private static final class Listed {
        /** Each table's size, by its level and number. */
        final Map<String, Double> tables = new LinkedHashMap<>();
        /** The numbers of the oldest log still needed, and of one before it that is, too. */
        double log = 0;
        double before = 0;
    }

    /** Null where it says something not known here. */
    private static Listed listed(Bytes list) {
        Listed is = new Listed();
        for (int at = 0; at < list.length; ) {
            Payload record = payloadAt(list, at);
            if (record == null) {
                at += BLOCK - at % BLOCK;
                continue;
            }
            at = record.end;
            Reader edit = new Reader(record.bytes, 0);
            while (edit.isMore()) {
                double what = edit.number();
                if (what == 1) edit.skip();
                else if (what == 2) is.log = edit.number();
                else if (what == 9) is.before = edit.number();
                else if (what == 3 || what == 4) edit.number();
                else if (what == 5) {
                    edit.number();
                    edit.skip();
                } else if (what == 6) is.tables.remove(edit.number() + "/" + edit.number());
                else if (what == 7) {
                    is.tables.put(edit.number() + "/" + edit.number(), edit.number());
                    edit.skip();
                    edit.skip();
                } else return null;
            }
            if (edit.at != record.bytes.length) return null;
        }
        return is;
    }

    /**
     * The first file that is listed and `folder` hasn't as it was written: only
     * its size and its end are looked at, as reading all would take too long at
     * each start. Null where all are there.
     */
    private static String missing(Path folder, Listed says) throws IOException {
        if (says == null) return "what the list of tables names";
        if (says.log > 0 && !isThere(folder.resolve(file(says.log) + ".log"))) return file(says.log) + ".log";
        for (Map.Entry<String, Double> each : says.tables.entrySet()) {
            String name = file(Double.parseDouble(each.getKey().split("/")[1]));
            Path table = folder.resolve(name + ".ldb");
            if (!isThere(table)) table = folder.resolve(name + ".sst");
            if (!Files.isRegularFile(table)) return name + ".ldb";
            try (FileChannel file = FileChannel.open(table, StandardOpenOption.READ)) {
                ByteBuffer end = ByteBuffer.allocate(TABLE_ENDS.length);
                if (file.size() != each.getValue() || file.size() < end.capacity()) return name + ".ldb";
                file.position(file.size() - end.capacity());
                while (end.hasRemaining() && file.read(end) >= 0) {
                    // Goes on.
                }
                if (!Arrays.equals(end.array(), TABLE_ENDS)) return name + ".ldb";
            }
        }
        return null;
    }

    /** How LevelDB names the file with `number`. */
    private static String file(double number) {
        return String.format(Locale.ROOT, "%06d", (long) number);
    }

    /** A file whose end is to go. */
    private static final class Cut {
        final Path file;
        final int until;

        Cut(Path file, int until) {
            this.file = file;
            this.until = until;
        }
    }

    /** What mends a database: the list of tables first, then the logs, the oldest first. */
    private static final class Damage {
        final List<Cut> cuts = new ArrayList<>();
        /** Whether more goes than what a write that failed left. */
        boolean back = false;
        /** What isn't understood of it, so that nothing is cut; else null. */
        String why = null;
        /** What was looked at, in words: the same only where every byte was, and what comes of it. */
        String seen = "";

        private Damage leave(StringBuilder seen, String why) {
            this.why = why;
            this.seen = seen.append(why).toString();
            cuts.clear();
            return this;
        }
    }

    /** How `file` is: another where somebody wrote to it. */
    private static String stamp(Path file) throws IOException {
        return name(file) + " " + Files.size(file) + " " + Files.getLastModifiedTime(file);
    }

    /**
     * What is damaged in the database in `folder`; without cuts where nothing is.
     * The list of its tables is such a log too. With `why` where something is
     * damaged otherwise, or missing. `sums`: also says of every byte what it was.
     */
    private Damage damaged(Path folder, boolean sums) throws IOException {
        List<String> names = new ArrayList<>();
        for (Path file : in(folder)) names.add(name(file));
        names.sort(null);
        String current = "";
        if (names.contains("CURRENT")) current = new String(Files.readAllBytes(folder.resolve("CURRENT")), StandardCharsets.ISO_8859_1).trim();
        Damage damage = new Damage();
        StringBuilder seen = new StringBuilder(names + " " + current + "\n");
        if (!current.matches("MANIFEST-\\d+") || !names.contains(current)) {
            boolean begun = true;
            for (String name : names) begun &= name.startsWith("LO");
            // Nothing stored yet.
            if (begun) return damage;
            return damage.leave(seen, "what " + name(folder) + " is made of isn't as it should be: left as it is");
        }
        Path manifest = folder.resolve(current);
        Listed says;
        seen.append(stamp(manifest));
        try (Bytes list = phone.read(manifest)) {
            if (sums) seen.append(' ').append(list.digest());
            int right = rightOf(list);
            // Where the list goes back, all that the shorter one names has to be there.
            says = right < 0 ? null : listed(new Bytes(list.part(0, right)));
            String lacks = right < 0 ? current : missing(folder, says);
            if (lacks != null) return damage.leave(seen, lacks + " in " + name(folder) + " is missing or damaged: left as it is");
            if (right < list.length) damage.cuts.add(new Cut(manifest, right));
        }
        // LevelDB deletes the others without a look.
        names.removeIf(name -> !name.matches("\\d{1,18}\\.log") || logOf(name) < says.log && logOf(name) != says.before);
        names.sort((a, b) -> Long.compare(logOf(a), logOf(b)));
        // The number the next log has to begin with, for nothing to be missing between it and the one before.
        long due = NONE;
        for (String name : names) {
            Path file = folder.resolve(name);
            seen.append('\n').append(stamp(file));
            try (Bytes log = phone.read(file)) {
                if (sums) seen.append(' ').append(log.digest());
                if (log.length == 0 && due == NONE) continue;
                // What is later than what went would stand on nothing.
                Reading its = damage.back ? null : Reading.of(log);
                if (its != null && due != NONE && its.first != due) {
                    damage.back = true;
                    its = null;
                }
                int until = its == null ? 0 : its.until;
                if (until < log.length) damage.cuts.add(new Cut(file, until));
                if (its == null) continue;
                due = its.next;
                damage.back = its.back && due == NONE;
            }
        }
        damage.back |= due != NONE;
        for (Cut each : damage.cuts) seen.append('\n').append(name(each.file)).append(" until ").append(each.until);
        damage.seen = seen.append(damage.back).toString();
        return damage;
    }

    private static long logOf(String name) {
        return Long.parseLong(name.substring(0, name.length() - 4));
    }

    /** Whether nothing has the database in `folder` open, or lets go of it in time. */
    private boolean rests(Path folder) throws IOException, InterruptedException {
        boolean open = phone.opened(folder);
        for (long waited = 0; open && waited < wait; waited += 100) {
            Thread.sleep(100);
            open = phone.opened(folder);
        }
        return !open;
    }

    /**
     * Mends the databases of the profile, where they need it and nothing has
     * them open. Answers for each server by the name of its database, as one that
     * can't be mended is nothing to the others; where it can't be told what is
     * there, `ANY` has the answer for all. `LATER`: something has it open or
     * writes to it; `UNREAD`: it couldn't be read, noted or cut; `FULL`: no room
     * even to note what goes. It may not be opened then, unless the person wants it all the same
     * (`anyway` has its name). What isn't understood is opened as it is.
     * `only`: the name of the one to look at, or null for all.
     */
    Map<String, Came> databases(Set<String> anyway, String only) {
        Map<String, Came> came = new HashMap<>();
        Path all = profile.resolve("IndexedDB");
        Set<String> names = new LinkedHashSet<>();
        boolean isKnown = true;
        try {
            for (Path folder : inAny(all)) names.add(name(folder));
        } catch (IOException | RuntimeException e) {
            say.accept("the databases couldn't be looked at: " + e);
            isKnown = false;
            came.put(ANY, new Came(UNREAD));
            if (only != null) names.add(only);
        }
        for (String name : names) {
            if (!name.endsWith(".indexeddb.leveldb") || only != null && !only.equals(name)) continue;
            Came is = new Came(UNREAD);
            // One at a time: each undoes what it noted where it cut nothing.
            synchronized (Mend.class) {
                if (isKnown) is = database(all.resolve(name), name);
            }
            came.put(name, is.error != null && anyway.contains(name) ? new Came(is.mended, false) : is);
        }
        return came;
    }

    private Came database(Path folder, String name) {
        int mended = 0;
        // What was noted before a cut that isn't made yet.
        State before = null;
        try {
            Damage damage = damaged(folder, false);
            if (damage.why == null && damage.cuts.isEmpty()) return new Came(0, true);
            boolean rests = rests(folder);
            // Looked at anew: who had it open may have been in the middle of a write.
            damage = damaged(folder, true);
            if (damage.why == null && damage.cuts.isEmpty()) return new Came(0, true);
            if (!rests) {
                say.accept(name + " is damaged, and something has it open: left as it is");
                return new Came(LATER);
            }
            // This finds what somebody writes meanwhile. What the disk gave wrong once it wouldn't: the system keeps what it read.
            if (!damaged(folder, true).seen.equals(damage.seen)) {
                say.accept(name + " wasn't the same twice: left as it is");
                return new Came(LATER);
            }
            if (damage.why != null) {
                say.accept(damage.why);
                return new Came(0, false);
            }
            if (damage.back) {
                // Before the cut: the page is told of it at whichever start is the next.
                State state = stateOf(name);
                before = stateOf(name);
                state.back = System.currentTimeMillis();
                setState(name, state);
            }
            // The newest log first and the list last: whatever ends the app in between,
            // what began the damage is still there for the next start to see. Without
            // that, a log which was to go with it would count as whole.
            for (int n = damage.cuts.size() - 1; n >= 0; n--) {
                Cut each = damage.cuts.get(n);
                if (phone.opened(folder) || !damage.seen.contains(stamp(each.file) + " ")) {
                    say.accept(name + " is written to: left as it is");
                    undo(name, before);
                    return new Came(LATER);
                }
                long size = Files.size(each.file);
                // From here on some of it may be gone, whatever comes of it.
                State noted = before;
                before = null;
                try {
                    phone.cut(each.file, each.until);
                } catch (IOException e) {
                    // Nothing went yet, and nothing is to be said.
                    if (mended == 0 && Files.size(each.file) == size) before = noted;
                    throw e;
                }
                mended++;
                say.accept("the end of " + name(each.file) + " of " + name + " was cut off: " + (size - each.until) + " of its " + size + " bytes go");
            }
            return new Came(mended, true);
        } catch (IOException | RuntimeException | OutOfMemoryError e) {
            // Nothing is known then, and it isn't damaged for that.
            undo(name, before);
            say.accept(name + " couldn't be mended: " + e);
            return new Came(why(e));
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return new Came(LATER);
        }
    }

    /** Notes `before` again, where no cut was made after all; null where nothing was noted, or one was. */
    private void undo(String name, State before) {
        if (before == null) return;
        try {
            setState(name, before);
        } catch (IOException e) {
            say.accept("what was noted of " + name + " couldn't be taken back: " + e);
        }
    }

    /** The name Chromium gives the database of the pages at `origin`. */
    static String nameOf(String origin) {
        URI at = URI.create(origin);
        return at.getScheme() + "_" + at.getHost().replace(':', '_') + "_" + Math.max(at.getPort(), 0) + ".indexeddb.leveldb";
    }

    /** A file that went as it was read is the work of whoever has them open. */
    private static String why(Throwable e) {
        return isFull(e) ? FULL : e instanceof NoSuchFileException ? LATER : UNREAD;
    }

    private static boolean isFull(Throwable e) {
        String text = String.valueOf(e.getMessage());
        return text.contains("No space left") || text.contains("ENOSPC") || text.contains("EDQUOT") || text.contains("uota exceeded");
    }

    /** Notes that nobody waits for the account in the database `name` any more; one whose sign-in has the mark `out` goes where it is found all the same. */
    void tell(String name, String out) throws IOException {
        State state = new State();
        state.out = out;
        setState(name, state);
    }

    /** Notes that the account whose sign-in has the mark `sign` is to go, or where that is null that it isn't after all. */
    void leaves(String name, String sign) throws IOException {
        State state = sign == null ? stateOf(name) : noted(name);
        if (sign == null && state.out == null) return;
        state.out = sign;
        setState(name, state);
    }

    /** What is noted, or nothing where that can't be read: what is noted now counts. */
    private State noted(String name) {
        try {
            return stateOf(name);
        } catch (IOException e) {
            return new State();
        }
    }

    /** The person has read what went at `back`. What went since is still to be said. */
    void told(String name, long back) throws IOException {
        State state = stateOf(name);
        if (state.back == 0 || state.back != back) return;
        state.back = 0;
        setState(name, state);
    }
}
