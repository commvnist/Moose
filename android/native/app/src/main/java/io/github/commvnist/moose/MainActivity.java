package io.github.commvnist.moose;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.res.Configuration;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.webkit.WebSettings;
import android.webkit.WebView;
import androidx.activity.EdgeToEdge;
import androidx.core.content.ContextCompat;
import com.getcapacitor.BridgeActivity;
import java.util.List;
import org.json.JSONObject;

public class MainActivity extends BridgeActivity {
    /** The launcher shortcut that shows the setup page and the saved servers. */
    static final String ACTION_SERVERS = "io.github.commvnist.moose.SERVERS";

    /** In the saved state: the link of a page that has not done its job yet (an invite, say). */
    private static final String UNFINISHED = "unfinished";

    /**
     * In the saved state: the front page of a server nobody signed in to yet,
     * as someone who fetches their password from another app comes back to it.
     * Kept apart from links: another app can hand over a link, and not this.
     */
    private static final String SIGNING_IN = "signing-in";

    private Servers servers;
    private AppWebViewClient client;
    private Updates updates;
    private RoomWatch room;
    private InCall call;
    private HomeNetwork home;
    private MoveWindow move;
    private ServersBridge others;
    private Runnable closeHung = () -> {};

    private final BroadcastReceiver pushNews = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            WebView view = bridge.getWebView();
            if (Routes.isAppPage(view.getUrl())) view.evaluateJavascript("dispatchEvent(new Event('moosepush'))", null);
        }
    };

    private final BroadcastReceiver arrivals = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            others.tell();
        }
    };

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // A restored activity doesn't open its old link again, only one it
        // wasn't done with.
        Intent asked = savedInstanceState == null ? getIntent() : unfinished(savedInstanceState.getString(UNFINISHED));
        WebViewActivity.beforeStart(this, asked);
        RoomWatch.beforeStart(this, asked);
        Mend.beforeStart(this);
        RoomWatch.endWithoutRoom(this, asked);
        Themes.beforeStart(this);
        super.onCreate(savedInstanceState);
        Themes.afterWebView(this);
        dress();
        bridge.getWebView().dispatchConfigurationChanged(getResources().getConfiguration());
        Themes.buttons(getWindow());
        servers = new Servers(this);
        updates = new Updates(this);
        Questions questions = new Questions(this);
        client = new AppWebViewClient(bridge, this, servers, new PushPhone(this, questions), new FingerPhone(this));
        bridge.setWebViewClient(client);
        call = new InCall(this, bridge.getWebView(), questions, () -> room.left(), () -> room.restart());
        getOnBackPressedDispatcher().addCallback(this, client.back());
        home = new HomeNetwork(this, bridge.getWebView(), questions);
        move = new MoveWindow(this, bridge.getWebView(), client, servers, home);
        client.setMove(move);
        AppChromeClient chrome = new AppChromeClient(bridge, this, servers, questions, call::allowed, move);
        bridge.getWebView().setWebChromeClient(chrome);
        room = new RoomWatch(this, bridge.getWebView(), () -> chrome.choosing() || move.open(), () -> !servers.hold());
        client.onPageEnd(room::pageEnded);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            Hung hung = new Hung(this, room::restart);
            bridge.getWebView().setWebViewRenderProcessClient(hung);
            closeHung = hung::close;
        }
        // The page needs none of these: no files, no content providers, no
        // location, no windows opened by script but the one MoveWindow lets it.
        WebSettings settings = bridge.getWebView().getSettings();
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setGeolocationEnabled(false);
        settings.setJavaScriptCanOpenWindowsAutomatically(false);
        // Saving a message's file, which the WebView's download links can't.
        // A save the page left unfinished (it reloaded, say) is given up.
        Saves saves = new Saves(new DownloadsStore(this));
        client.onPageStart(() -> {
            saves.abortAll();
            chrome.pageStarted();
            call.end();
            move.pageStarted();
            home.opened(bridge.getWebView().getUrl());
        });
        bridge.getWebView().addJavascriptInterface(new FilesBridge(saves), "mooseFiles");
        bridge.getWebView().addJavascriptInterface(call, "mooseCall");
        WebView view = bridge.getWebView();
        if (Updates.isRelease(this)) view.addJavascriptInterface(new UpdatesBridge(() -> view.post(() -> {
            if (Routes.isAppPage(view.getUrl())) Updates.open(this);
        })), "mooseUpdates");
        view.addJavascriptInterface(new Themes(theme -> view.post(() -> {
            // The page learns from its view what the phone's own is, once it goes by that again.
            if (Routes.isAppPage(view.getUrl()) && Themes.take(this, theme)) view.post(() -> getWindow().getDecorView().dispatchConfigurationChanged(getResources().getConfiguration()));
        })), "mooseTheme");
        others = new ServersBridge(new ServersBridge.View() {
            @Override
            public String shown() {
                return view.getUrl();
            }

            @Override
            public boolean opened(String origin) {
                return client.opened(origin);
            }

            @Override
            public void open(String url) {
                client.open(view, url);
            }

            @Override
            public void setup(String text) {
                client.open(view, setupPage(text));
            }

            @Override
            public void run(String script) {
                view.evaluateJavascript(script, null);
            }

            @Override
            public void post(Runnable work) {
                view.post(work);
            }
        }, servers, client::news, client::seen);
        view.addJavascriptInterface(others, "mooseServers");
        // Capacitor loads the bare setup page whenever the activity is made,
        // also when Android recreates it.
        String signingIn = savedInstanceState == null ? null : savedInstanceState.getString(SIGNING_IN);
        if (Routes.isAppRoot(signingIn)) client.open(view, signingIn);
        else open(asked);
    }

    /** What to open after the app ended: the link the person was at, or the latest server. */
    static Intent unfinished(String link) {
        return link == null ? new Intent() : new Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_TEXT, link);
    }

    @Override
    public void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        String url = bridge.getWebView().getUrl();
        out.putString(UNFINISHED, Routes.linkToOpen(url));
        if (Routes.isAppRoot(url) && !servers.list().contains(Routes.appOrigin(url))) out.putString(SIGNING_IN, Routes.appOrigin(url) + "/");
    }

    @Override
    public void onStart() {
        super.onStart();
        LineService.start(this);
        updates.check();
        move.started();
        room.started();
        String shown = Routes.appOrigin(bridge.getWebView().getUrl());
        if (shown != null) {
            new Notices(this).opened(shown);
            client.seen(shown);
        }
        // What came while the app was out of sight.
        others.tell();
        ContextCompat.registerReceiver(this, pushNews, new IntentFilter(PushReceiver.NEWS), ContextCompat.RECEIVER_NOT_EXPORTED);
        ContextCompat.registerReceiver(this, arrivals, new IntentFilter(PushReceiver.ARRIVED), ContextCompat.RECEIVER_NOT_EXPORTED);
        // The microphone may have been allowed in the settings meanwhile.
        call.allowed();
        // It may load the page anew, which would end a move.
        if (!move.open()) home.opened(bridge.getWebView().getUrl());
    }

    @Override
    public void onStop() {
        super.onStop();
        // Out of sight it isn't needed: the page looks again when it is back.
        unregisterReceiver(pushNews);
        unregisterReceiver(arrivals);
        String shown = Routes.appOrigin(bridge.getWebView().getUrl());
        if (shown != null) client.left(shown);
        room.stopped();
    }

    /** What Android draws of this window, in the theme as it is now. */
    private void dress() {
        getWindow().setBackgroundDrawableResource(R.color.room_canvas);
        EdgeToEdge.enable(this);
    }

    /** Another size of text, say: made anew for it, the activity would end a call. */
    @Override
    public void onConfigurationChanged(Configuration now) {
        super.onConfigurationChanged(now);
        dress();
        // A WebView looks at the phone's size of text only as it is made.
        int percent = Math.round(now.fontScale * 100);
        WebSettings settings = bridge.getWebView().getSettings();
        if (settings.getTextZoom() != percent) settings.setTextZoom(percent);
        move.textSized(percent);
    }

    @Override
    public void onDestroy() {
        call.end();
        closeHung.run();
        move.destroyed();
        home.destroyed();
        super.onDestroy();
        room.destroyed();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        // Capacitor also calls this while it makes the activity, before the
        // rest of onCreate, which opens the intent itself.
        if (client == null) return;
        take(intent, false);
    }

    /** `agreed`: the person just agreed to leave the page for it. */
    private void take(Intent intent, boolean agreed) {
        // The app's icon leads back to an account that is being moved. All else ends that, once the person agrees.
        if (move.open()) {
            String to = place(intent) != null ? place(intent) : linkIn(intent);
            if (to != null || ACTION_SERVERS.equals(intent.getAction())) move.leave(to, yes -> take(intent, yes));
            return;
        }
        if (place(intent) != null) {
            openPlace(intent, place(intent), agreed);
            return;
        }
        // Over a page of the app (a call, say), a link opens only once the
        // person agrees, as in the desktop app.
        String link = linkIn(intent);
        // Asked for nothing (the app's icon, the notification of a call): the
        // page stays, and a call in it.
        if (link == null && !ACTION_SERVERS.equals(intent.getAction()) && Routes.isAppPage(bridge.getWebView().getUrl())) return;
        // The page already shown, as after it was opened again.
        if (link != null && link.equals(bridge.getWebView().getUrl())) return;
        if (link != null && !agreed && Routes.isAppPage(bridge.getWebView().getUrl())) {
            AppWebViewClient.askToLeave(this, link, () -> open(intent));
            return;
        }
        open(intent);
    }

    /**
     * Shows what `intent` asks for: a shared invite link, a moose:// link,
     * the servers, else the latest server.
     */
    private void open(Intent intent) {
        String link = linkIn(intent);
        List<String> saved = servers.list();
        String url;
        if (link != null) {
            url = link;
        } else if (place(intent) != null) {
            url = place(intent);
        } else if (!ACTION_SERVERS.equals(intent.getAction()) && !saved.isEmpty()) {
            url = saved.get(0) + "/";
        } else {
            url = setupPage("");
        }
        client.open(bridge.getWebView(), url);
    }

    /** The setup page with the servers listed, and `to` filled in. */
    private String setupPage(String to) {
        Uri.Builder page = Uri.parse(Routes.SETUP_ORIGIN + "/").buildUpon();
        List<String> saved = servers.list();
        if (!saved.isEmpty()) page.appendQueryParameter("servers", String.join(",", saved));
        if (!to.isEmpty()) page.appendQueryParameter("to", to);
        return page.toString();
    }

    /**
     * The page a notification opens (Notices), or null. Any app can ask for
     * one, so only on a server the person has here, whose page opens only
     * what is this account's own (web/src/notify.tsx, useOpenedFor).
     */
    private String place(Intent intent) {
        String url = intent.getDataString();
        return Notices.ACTION_PLACE.equals(intent.getAction()) && Routes.isAppRoot(url) && servers.knows(Routes.appOrigin(url)) ? url : null;
    }

    /** Has the page that is open go there, so a call in it goes on; another server's page is asked about first. */
    private void openPlace(Intent intent, String url, boolean agreed) {
        WebView view = bridge.getWebView();
        if (Routes.isAppPage(view.getUrl()) && !Routes.appOrigin(url).equals(Routes.appOrigin(view.getUrl()))) {
            if (agreed) open(intent);
            else AppWebViewClient.askToLeave(this, url, () -> open(intent));
        } else if (!Routes.isAppPage(view.getUrl()) || view.getProgress() < 100) {
            open(intent);
        } else {
            String query = Uri.parse(url).getEncodedQuery();
            if (query != null) view.evaluateJavascript("dispatchEvent(new CustomEvent('mooseopen',{detail:" + JSONObject.quote(query) + "}))", null);
        }
    }

    /** The link `intent` carries (shared text, a moose:// link), or null. */
    private static String linkIn(Intent intent) {
        if (Intent.ACTION_SEND.equals(intent.getAction())) return sharedLink(intent.getStringExtra(Intent.EXTRA_TEXT));
        if (Intent.ACTION_VIEW.equals(intent.getAction())) return Routes.linkFromAppLink(intent.getDataString());
        return null;
    }

    /** The first link of a server in shared text, or null. */
    private static String sharedLink(String text) {
        if (text == null) return null;
        for (String word : text.split("\\s+")) {
            String link = Routes.linkToOpen(word);
            if (link != null) return link;
        }
        return null;
    }
}
