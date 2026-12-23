package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;
import static org.junit.Assume.assumeTrue;

import android.content.Context;
import android.os.ParcelFileDescriptor;
import android.system.Os;
import android.webkit.WebView;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import java.io.File;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.TimeUnit;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;

/**
 * Whether this phone's WebView still deletes stored data by the rule that
 * Room.java has, and not before. Only for an emulator, as it fills the disk
 * and ends with the app's data deleted, and only when asked for. Each step is
 * a run of its own, as up to version 131 a WebView looks at the room only when
 * a process first uses the storage, and then after half an hour:
 *
 *   for step in fill above half under; do
 *     adb shell am instrument -w -e class io.github.commvnist.moose.RoomOnPhoneTest \
 *       -e room $step io.github.commvnist.moose.test/androidx.test.runner.AndroidJUnitRunner
 *   done
 *
 * A step takes 6 minutes, or 40 seconds with `-e seconds 40`, enough up to
 * WebView 131. "above" and "half" fail if a WebView deletes earlier than
 * Room.java says: then its numbers have to change. "under" fails if it doesn't
 * delete where Room.java says so; then the two before it show nothing.
 */
@RunWith(AndroidJUnit4.class)
public class RoomOnPhoneTest {
    private static final long MB = Room.MB;
    private final Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();
    private final File filler = new File(context.getDataDir(), "filler");
    private WebView view;

    private final String step = InstrumentationRegistry.getArguments().getString("room");

    @Before
    public void asked() {
        assumeTrue("fills the disk: only with -e room", step != null);
        assertTrue(!filler.exists() || filler.delete());
    }

    @After
    public void tidy() {
        filler.delete();
        if (view != null) InstrumentationRegistry.getInstrumentation().runOnMainSync(view::destroy);
    }

    @Test
    public void theWebViewDeletesAsTheRuleSays() throws Exception {
        // From WebView 132 on the first look is 5 minutes after the start.
        long seconds = Long.parseLong(InstrumentationRegistry.getArguments().getString("seconds", "340"));
        // Before anything of the WebView runs.
        Room room = Room.now(context);
        // Room itself counts what is stored only where there is little room.
        long half = room.limit() - Room.LEAST_PART * Room.size(new File(context.getDataDir(), "app_webview"));
        switch (step) {
            case "fill" -> {
                assertTrue("room for the test: " + room.free, room.free > room.limit() + 500 * MB);
                open("https://room.example/");
                assertEquals("\"100\"", ask("fill()"));
            }
            case "above" -> assertEquals("above the limit", "\"100\"", left(room.limit() + 20 * MB, false, seconds));
            case "half" -> assertEquals("less stored than half of what is missing", "\"100\"", left(half - 40 * MB, false, seconds));
            case "under" -> assertEquals("where all should go", "\"0\"", left(half + 40 * MB, true, seconds));
            default -> throw new IllegalArgumentException(step);
        }
    }

    /** What is left of the 100 with `free` bytes free, once the WebView had `seconds` for its look. */
    private String left(long free, boolean deletes, long seconds) throws Exception {
        leave(free);
        Room room = Room.now(context);
        assertTrue("nothing stored: the step before failed", room.used > 90 * MB);
        assertEquals(deletes, room.deletes());
        // Another site has the WebView look, as it passes over what is in use just then.
        open("https://other.example/");
        String first = ask("count()");
        // A look that deletes may break off this first use of the storage.
        if (!deletes) assertEquals("\"0\"", first);
        Thread.sleep(seconds * 1000);
        page("https://room.example/");
        return ask("count()");
    }

    private void open(String site) throws Exception {
        InstrumentationRegistry.getInstrumentation().runOnMainSync(() -> {
            view = new WebView(context);
            view.getSettings().setJavaScriptEnabled(true);
        });
        page(site);
    }

    private void leave(long bytes) throws Exception {
        filler.delete();
        long fill = Room.now(context).free - bytes;
        try (ParcelFileDescriptor file = ParcelFileDescriptor.open(filler, ParcelFileDescriptor.MODE_CREATE | ParcelFileDescriptor.MODE_READ_WRITE)) {
            Os.posix_fallocate(file.getFileDescriptor(), 0, fill);
        }
        assertEquals(bytes, Room.now(context).free, 5 * MB);
    }

    private void page(String site) throws Exception {
        String script = "const done = (r) => new Promise((ok, no) => { r.onsuccess = () => ok(r.result); r.onerror = () => no(r.error); });"
                + "const open = () => { const r = indexedDB.open('room', 1); r.onupgradeneeded = () => r.result.createObjectStore('s'); return done(r); };"
                + "async function count() { const db = await open(); try { return await done(db.transaction('s').objectStore('s').count()); } finally { db.close(); } }"
                + "async function fill() { const db = await open(); for (let i = 0; i < 100; i++) { const v = new Uint8Array(1e6);"
                + " for (let j = 0; j < v.length; j += 5e4) crypto.getRandomValues(v.subarray(j, j + 5e4));"
                + " await done(db.transaction('s', 'readwrite').objectStore('s').put(v, i)); } db.close(); return count(); }"
                + "function ask(what) { window.said = ''; what().then((v) => { window.said = String(v); }, (e) => { window.said = String(e); }); }";
        InstrumentationRegistry.getInstrumentation().runOnMainSync(() ->
                view.loadDataWithBaseURL(site, "<!doctype html><script>" + script + "</script>", "text/html", "utf-8", null));
        String there = "document.baseURI == '" + site + "' && typeof ask";
        for (int i = 0; i < 300 && !run(there).equals("\"function\""); i++) Thread.sleep(100);
        assertEquals("\"function\"", run(there));
    }

    private String ask(String call) throws Exception {
        run("ask(() => " + call + ")");
        String said = "\"\"";
        for (int i = 0; i < 1200 && said.equals("\"\""); i++) {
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
