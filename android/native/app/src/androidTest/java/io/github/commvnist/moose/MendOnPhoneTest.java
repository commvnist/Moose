package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertThrows;
import static org.junit.Assert.assertTrue;
import static org.junit.Assume.assumeTrue;

import android.content.Context;
import android.webkit.WebView;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.TimeUnit;
import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;

/**
 * Whether this phone's WebView opens what Mend.java mended, and keeps it: a log
 * that a full disk cut off, a start, and one more, as only the second opening
 * deletes what the first wrote behind a broken write. Each step is a run of its
 * own, as in one process the WebView never lets go of a database for certain:
 *
 *   for step in write start again; do
 *     adb shell am instrument -w -e class io.github.commvnist.moose.MendOnPhoneTest \
 *       -e mend $step io.github.commvnist.moose.test/androidx.test.runner.AndroidJUnitRunner
 *   done
 *
 * With the steps `write unmended opened` nothing is mended; then `opened` has
 * to fail, as WebView 124 does, which deletes it all. WebView 145 opened it, so
 * there the first way shows only that what was mended opens and stays.
 */
@RunWith(AndroidJUnit4.class)
public class MendOnPhoneTest {
    private static final String ORIGIN = "https://mend.example";
    private static final int STORED = 20;
    private final String step = InstrumentationRegistry.getArguments().getString("mend");
    private final Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
    private final Path folder = Mend.profile(context).toPath().resolve("IndexedDB").resolve(Mend.nameOf(ORIGIN));
    /** How many were stored at the end of the step before. */
    private final Path before = context.getFilesDir().toPath().resolve("mend-test");
    private WebView view;

    @After
    public void tidy() {
        if (view != null) InstrumentationRegistry.getInstrumentation().runOnMainSync(view::destroy);
    }

    @Test
    public void whatIsMendedOpensAndStays() throws Exception {
        assumeTrue("a step of its own: only with -e mend", step != null);
        switch (step) {
            case "write" -> {
                open();
                assertEquals("\"" + STORED + "\"", ask("fill(0, " + STORED + ")"));
                note(STORED);
            }
            case "start", "unmended" -> {
                Path log = newest();
                long size = Files.size(log);
                assertTrue("something in " + log, size > 100);
                assertFalse("nothing has it open", Mend.isOpen(folder));
                // As the disk was full 5 bytes before the end of the last write.
                Files.write(log, java.util.Arrays.copyOf(Files.readAllBytes(log), (int) size - 5));
                if (step.equals("start")) {
                    assertCame(1);
                    assertTrue("cut", Files.size(log) < size - 5);
                }
                open();
                int stored = number(ask("count()"));
                // Only the write that was cut off may be gone.
                assertTrue(stored + " are there", stored >= STORED - 1);
                assertTrue("the WebView has it open, and that shows", Mend.isOpen(folder));
                assertEquals("\"" + (stored + 5) + "\"", ask("fill(100, 105)"));
                note(stored + 5);
            }
            case "again", "opened" -> {
                if (step.equals("again")) assertCame(0);
                open();
                assertEquals(new String(Files.readAllBytes(before), StandardCharsets.UTF_8), String.valueOf(number(ask("count()"))));
            }
            default -> throw new IllegalArgumentException(step);
        }
    }

    /** What the disk's own calls say here: on the JVM they are another system's. */
    @Test
    public void whatIsNotedReachesTheDiskAndTheSystemsWordsAreKnown() throws Exception {
        Mend.Answers answers = new Mend.Answers();
        Mend mend = new Mend(Files.createTempDirectory(context.getCacheDir().toPath(), "mend"), text -> {}, Mend::isOpen, 100);
        // Written with its folder synced.
        assertNull(Mend.WORK.submit(() -> answers.asked(mend, "mendGone a", ORIGIN)).get().error);
        assertEquals("a", mend.stateOf(Mend.nameOf(ORIGIN)).out);
        assertNull(Mend.WORK.submit(() -> answers.asked(mend, "mendNew", ORIGIN)).get().error);
        assertNull(mend.stateOf(Mend.nameOf(ORIGIN)).out);
        Path file = Files.createTempFile(context.getCacheDir().toPath(), "mend", "");
        assertTrue(Mend.isNone(assertThrows(IOException.class, () -> Files.readAllBytes(file.resolve("within")))));
        assertTrue(Mend.isNone(assertThrows(IOException.class, () -> Files.readAllBytes(file.resolveSibling("nowhere")))));
        assertFalse(Mend.isNone(assertThrows(IOException.class, () -> Files.readAllBytes(context.getCacheDir().toPath()))));
        // A file system that has no such call says it in the system's words, as this file of the system's.
        IOException says = assertThrows(IOException.class, () -> {
            try (java.nio.channels.FileChannel maps = java.nio.channels.FileChannel.open(Paths.get("/proc/self/maps"))) {
                maps.force(true);
            }
        });
        assertTrue(String.valueOf(says.getMessage()), Mend.isUnknown(says));
        Files.delete(file);
    }

    private void assertCame(int mended) throws Exception {
        Mend.beforeStart(context);
        Mend.Came came = Mend.WORK.submit(() -> Mend.asked(context, "mendStart", ORIGIN)).get();
        assertNull(came.error);
        assertTrue(came.whole);
        assertEquals(mended, came.mended);
    }

    private void note(int stored) throws IOException {
        Files.write(before, String.valueOf(stored).getBytes(StandardCharsets.UTF_8));
    }

    private Path newest() {
        String[] logs = folder.toFile().list((at, name) -> name.endsWith(".log"));
        assertTrue("a log in " + folder, logs != null && logs.length > 0);
        java.util.Arrays.sort(logs);
        return folder.resolve(logs[logs.length - 1]);
    }

    private void open() throws Exception {
        String script = "const done = (r) => new Promise((ok, no) => { r.onsuccess = () => ok(r.result); r.onerror = () => no(r.error); });"
                + "let db; const open = async () => { if (db) return db; const r = indexedDB.open('mend', 1); r.onupgradeneeded = () => r.result.createObjectStore('s'); return db = await done(r); };"
                + "const count = async () => done((await open()).transaction('s').objectStore('s').count());"
                + "async function fill(from, to) { for (let i = from; i < to; i++) { const t = (await open()).transaction('s', 'readwrite', { durability: 'strict' }); t.objectStore('s').put('x'.repeat(3000), i);"
                + " await new Promise((ok, no) => { t.oncomplete = ok; t.onabort = () => no(t.error); }); } return count(); }"
                + "function ask(what) { window.said = ''; what().then((v) => { window.said = String(v); }, (e) => { window.said = String(e); }); }";
        InstrumentationRegistry.getInstrumentation().runOnMainSync(() -> {
            view = new WebView(context);
            view.getSettings().setJavaScriptEnabled(true);
            view.loadDataWithBaseURL(ORIGIN + "/", "<!doctype html><script>" + script + "</script>", "text/html", "utf-8", null);
        });
        for (int i = 0; i < 300 && !run("typeof ask").equals("\"function\""); i++) Thread.sleep(100);
        assertEquals("\"function\"", run("typeof ask"));
    }

    private static int number(String said) {
        assertTrue(said, said.matches("\"\\d+\""));
        return Integer.parseInt(said.substring(1, said.length() - 1));
    }

    private String ask(String call) throws Exception {
        run("ask(() => " + call + ")");
        String said = "\"\"";
        for (int i = 0; i < 600 && said.equals("\"\""); i++) {
            Thread.sleep(100);
            said = run("window.said");
        }
        return said;
    }

    private String run(String script) throws Exception {
        ArrayBlockingQueue<String> answer = new ArrayBlockingQueue<>(1);
        InstrumentationRegistry.getInstrumentation().runOnMainSync(() -> view.evaluateJavascript(script, answer::add));
        String given = answer.poll(60, TimeUnit.SECONDS);
        return given == null ? "no answer" : given;
    }
}
