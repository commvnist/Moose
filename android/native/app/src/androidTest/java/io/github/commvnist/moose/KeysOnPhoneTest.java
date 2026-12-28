package io.github.commvnist.moose;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertThrows;
import static org.junit.Assume.assumeTrue;

import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.util.Log;
import android.webkit.WebView;
import androidx.test.core.app.ActivityScenario;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import androidx.webkit.WebViewFeature;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.KeyStore;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.TimeUnit;
import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.function.ThrowingRunnable;
import org.junit.runner.RunWith;

/**
 * The key store on a phone or an emulator: the real Android Keystore, and
 * the real WebView with the app's own pages, which need no network. Run it
 * twice (android/README.md): the second run opens what the first one sealed.
 */
@RunWith(AndroidJUnit4.class)
public class KeysOnPhoneTest {
    private static final String ORIGIN = "https://chat.example";
    private static final byte[] SECRET = new byte[32];
    /** Marks the test's calls: the page counts its own from 1. */
    private static final String ID = "900000001";

    static {
        for (int i = 0; i < SECRET.length; i++) SECRET[i] = (byte) (i * 7);
    }

    private final Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();

    @Test
    public void theKeystoreOpensWhatItSealedAlsoInALaterRun() throws Exception {
        SystemKey system = new SystemKey(new PhoneKeys(context), new PhoneKeys(context), KeyBridge.RUN);
        Path kept = context.getFilesDir().toPath().resolve("keys-test");
        if (Files.exists(kept)) {
            assertArrayEquals(SECRET, system.open(ORIGIN, Files.readAllBytes(kept)));
            Log.i("Moose", "keys-test: an earlier run's secret opened");
        } else {
            // Opening makes no key where there is none.
            KeyStore store = KeyStore.getInstance("AndroidKeyStore");
            store.load(null);
            store.deleteEntry("moose-device-key");
            refused("lost", () -> system.open(ORIGIN, new byte[60]));
            assertFalse(store.containsAlias("moose-device-key"));
        }
        byte[] blob = system.seal(ORIGIN, SECRET);
        assertArrayEquals(SECRET, system.open(ORIGIN, blob));
        refused("lost", () -> system.open("https://b.example", blob));
        Files.write(kept, blob);
    }

    private static void refused(String word, ThrowingRunnable run) {
        assertEquals(word, assertThrows(SystemKey.Refusal.class, run).getMessage());
    }

    @Test
    public void thePageReachesItOnEachServerAndAFrameDoesNot() throws Exception {
        assumeTrue(WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER));
        Intent link = new Intent(Intent.ACTION_VIEW, Uri.parse("moose://chat.example/invite#nothing"), context, MainActivity.class);
        try (ActivityScenario<MainActivity> app = ActivityScenario.launch(link)) {
            at(app, ORIGIN + "/invite");
            JSONObject first = call(app, "window", "keyStore");
            assertEquals("android", first.getString("kind"));
            String secret = java.util.Base64.getEncoder().encodeToString(SECRET);
            String blob = call(app, "window", "sealKey " + secret).getString("blob");
            assertEquals(secret, call(app, "window", "openKey " + blob).getString("secret"));

            // As much room as Android tells the app itself, give or take what is written meanwhile.
            long free = call(app, "window", "freeSpace").getLong("bytes");
            assertEquals(context.getDataDir().getUsableSpace() / 1e6, free / 1e6, 100);

            // A frame within the page is refused. Some WebViews give it the object, as it has the page's origin.
            run(app, "document.body.append(Object.assign(document.createElement('iframe'), { id: 'inner' }))");
            String frame = "document.getElementById('inner').contentWindow";
            String given = run(app, "typeof " + frame + ".mooseKeys");
            Log.i("Moose", "keys-test: a frame's mooseKeys: " + given);
            if (!given.equals("\"undefined\"")) {
                for (String asked : new String[] {"keyStore", "sealKey " + secret, "openKey " + blob, "freeSpace"}) {
                    assertEquals("{\"id\":\"" + ID + "\",\"error\":\"refused\"}", call(app, frame, asked).toString());
                }
            }

            // Another server's page, which the app hasn't shown before: a page of the app may go to its link.
            run(app, "location.assign('https://b.example/invite#nothing')");
            at(app, "https://b.example/invite");
            assertEquals(first.getString("run"), call(app, "window", "keyStore").getString("run"));
            assertEquals("lost", call(app, "window", "openKey " + blob).getString("error"));

            // The same run where Android makes the activity again.
            app.recreate();
            // It opens the invite it was at.
            at(app, "https://b.example/invite");
            run(app, "location.assign('" + ORIGIN + "/invite#nothing')");
            at(app, ORIGIN + "/invite");
            assertEquals(first.getString("run"), call(app, "window", "keyStore").getString("run"));
            assertEquals(secret, call(app, "window", "openKey " + blob).getString("secret"));
        }
    }

    @Test
    public void theSetupPageHasNoWayToIt() throws Exception {
        Intent servers = new Intent(MainActivity.ACTION_SERVERS, null, context, MainActivity.class);
        try (ActivityScenario<MainActivity> app = ActivityScenario.launch(servers)) {
            at(app, Routes.SETUP_ORIGIN + "/");
            assertEquals("\"undefined\"", run(app, "typeof mooseKeys"));
            // A server's link opened from there is new to the view.
            String host = "c" + System.nanoTime() + ".example";
            run(app, "location.assign('https://" + host + "/invite#nothing')");
            at(app, "https://" + host + "/invite");
            if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
                assertEquals("android", call(app, "window", "keyStore").getString("kind"));
            }
        }
    }

    /** On a server that is new to the view, and then on one it knows. */
    @Test
    public void aLinkWithADoorOpensAtThePagesOwnAddress() throws Exception {
        String door = "0123456789abcdef0123456789abcdef";
        Intent servers = new Intent(MainActivity.ACTION_SERVERS, null, context, MainActivity.class);
        try (ActivityScenario<MainActivity> app = ActivityScenario.launch(servers)) {
            at(app, Routes.SETUP_ORIGIN + "/");
            String origin = "https://d" + System.nanoTime() + ".example";
            run(app, "location.assign('" + origin + "/" + door + "/invite#nothing')");
            at(app, origin + "/invite");
            assertEquals("\"#nothing!" + door + "\"", run(app, "location.hash"));
            run(app, "location.assign('" + origin + "/" + door + "/claim#nothing')");
            at(app, origin + "/claim");
            assertEquals("\"#nothing!" + door + "\"", run(app, "location.hash"));
            app.onActivity(a -> assertFalse(new Servers(a).list().contains(origin)));
        }
    }

    /** What `script` gives in the page, as JSON. */
    private static String run(ActivityScenario<MainActivity> app, String script) throws InterruptedException {
        ArrayBlockingQueue<String> answer = new ArrayBlockingQueue<>(1);
        app.onActivity(a -> view(a).evaluateJavascript(script, answer::add));
        String given = answer.poll(20, TimeUnit.SECONDS);
        assertNotNull("no answer to " + script, given);
        return given;
    }

    private static WebView view(MainActivity activity) {
        return activity.getBridge().getWebView();
    }

    /** One call of the bridge through `window`'s object. The page asks for things of its own meanwhile, and takes `onmessage` for them. */
    private static JSONObject call(ActivityScenario<MainActivity> app, String window, String call) throws Exception {
        run(app, "window.said = null; " + window + ".mooseKeys.addEventListener('message', (e) => { if (JSON.parse(e.data).id === '" + ID + "') window.said = e.data; }); " + window + ".mooseKeys.postMessage('" + ID + " " + call + "')");
        for (int i = 0; i < 200; i++) {
            String said = run(app, "window.said");
            if (!said.equals("null")) return new JSONObject(new JSONArray("[" + said + "]").getString(0));
            Thread.sleep(100);
        }
        throw new AssertionError("no answer to " + call.split(" ")[0]);
    }

    /** Waits until the page at `address`, its fragment aside, has loaded. */
    private static void at(ActivityScenario<MainActivity> app, String address) throws InterruptedException {
        String now = null;
        for (int i = 0; i < 300; i++) {
            now = run(app, "document.readyState === 'complete' ? location.origin + location.pathname : ''");
            if (now.equals("\"" + address + "\"")) return;
            Thread.sleep(100);
        }
        throw new AssertionError("at " + now + ", not " + address);
    }
}
