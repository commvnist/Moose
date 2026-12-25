package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assume.assumeTrue;

import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.webkit.WebView;
import androidx.test.core.app.ActivityScenario;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import androidx.webkit.WebViewFeature;
import java.lang.reflect.Field;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.TimeUnit;
import org.junit.Test;
import org.junit.runner.RunWith;

/**
 * The window an account moves in (MoveWindow), on the real WebView: that two
 * servers' pages in two views can message each other, both ways, is what a move
 * rests on. The app's own pages need no network for it, and no account moves.
 */
@RunWith(AndroidJUnit4.class)
public class MoveOnPhoneTest {
    private static final String OLD = "https://chat.example";
    private static final String NEW = "https://b.example";

    private final Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();

    @Test
    public void theTwoPagesMessageEachOtherAndTheWindowEndsOnce() throws Exception {
        assumeTrue(WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER));
        Intent link = new Intent(Intent.ACTION_VIEW, Uri.parse("moose://chat.example/invite#nothing"), context, MainActivity.class);
        try (ActivityScenario<MainActivity> app = ActivityScenario.launch(link)) {
            until(app, false, "location.origin + location.pathname", OLD + "/invite");
            run(app, false, "location.assign('/')");
            until(app, false, "document.readyState === 'complete' ? location.origin + location.pathname : ''", OLD + "/");
            run(app, false, "window.heard = []; window.addEventListener('message', (e) => {"
                    + " if (e.source !== window.its) return;"
                    + " heard.push(e.origin + ' ' + e.data.type);"
                    + " const both = new MessageChannel(); window.kept = both.port1;"
                    + " its.postMessage({ type: 'moose-move' }, e.origin, [both.port2]); });"
                    + "mooseMove.onmessage = (e) => { heard.push(e.data); if (e.data === 'ready') window.its = window.open('" + NEW + "/move', 'move:1'); };"
                    + "document.body.replaceChildren(Object.assign(document.createElement('button'), {"
                    + " style: 'position:fixed;inset:0;width:100%;height:100%', onclick: () => mooseMove.postMessage('open " + NEW + "/move') }))");
            tap(app);
            until(app, false, "heard.join()", "ready," + NEW + " moose-move-ready");
            assertEquals("\"" + NEW + "/move\"", run(app, true, "location.origin + location.pathname"));
            assertEquals("\"object object\"", run(app, true, "typeof mooseKeys + ' ' + typeof mooseMoving"));
            assertEquals("\"undefined undefined\"", run(app, true, "typeof mooseMove + ' ' + typeof moosePush"));
            // The answer came back over the window's own `opener`: the page asks about that server.
            until(app, true, "document.body.innerText.includes('chat.example') ? 'asks' : ''", "asks");

            // A second window is refused while there is one.
            run(app, false, "mooseMove.postMessage('open https://c.example/move')");
            until(app, false, "heard.at(-1)", "refused");

            run(app, false, "its.close()");
            until(app, false, "heard.at(-1)", "ended");
            app.onActivity(a -> assertNull(window(a)));
            // The page that asked is as it was.
            assertEquals("\"" + OLD + "/\"", run(app, false, "location.href"));
        }
    }

    /** A finger on the middle of the app's page: only that opens a window. */
    private static void tap(ActivityScenario<MainActivity> app) throws InterruptedException {
        // Laid out and drawn first.
        Thread.sleep(1000);
        app.onActivity(a -> {
            WebView view = a.getBridge().getWebView();
            long now = SystemClock.uptimeMillis();
            for (int action : new int[] { MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP }) {
                MotionEvent finger = MotionEvent.obtain(now, now + (action == MotionEvent.ACTION_UP ? 50 : 0), action, view.getWidth() / 2f, view.getHeight() / 2f, 0);
                assertTrue(view.dispatchTouchEvent(finger));
                finger.recycle();
            }
        });
    }

    /** The view in the window for the move, or null while there is none. */
    private static WebView window(MainActivity activity) {
        try {
            Field move = MainActivity.class.getDeclaredField("move");
            move.setAccessible(true);
            Field page = MoveWindow.class.getDeclaredField("page");
            page.setAccessible(true);
            return (WebView) page.get(move.get(activity));
        } catch (ReflectiveOperationException e) {
            throw new AssertionError(e);
        }
    }

    /** What `script` gives, as JSON, in the app's own page or in the window's. */
    private static String run(ActivityScenario<MainActivity> app, boolean inWindow, String script) throws InterruptedException {
        ArrayBlockingQueue<String> answer = new ArrayBlockingQueue<>(1);
        app.onActivity(a -> {
            WebView view = inWindow ? window(a) : a.getBridge().getWebView();
            assertNotNull("no window", view);
            view.evaluateJavascript(script, answer::add);
        });
        String given = answer.poll(20, TimeUnit.SECONDS);
        assertNotNull("no answer to " + script, given);
        return given;
    }

    private static void until(ActivityScenario<MainActivity> app, boolean inWindow, String script, String gives) throws InterruptedException {
        String now = null;
        for (int i = 0; i < 300; i++) {
            now = run(app, inWindow, script);
            if (now.equals("\"" + gives + "\"")) return;
            Thread.sleep(100);
        }
        throw new AssertionError(script + " gives " + now + ", not " + gives);
    }
}
