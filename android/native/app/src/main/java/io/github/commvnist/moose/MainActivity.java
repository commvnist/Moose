package io.github.commvnist.moose;

import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.webkit.WebSettings;
import androidx.activity.EdgeToEdge;
import com.getcapacitor.BridgeActivity;
import java.util.List;

public class MainActivity extends BridgeActivity {
    /** The launcher shortcut that shows the setup page and the saved servers. */
    static final String ACTION_SERVERS = "io.github.commvnist.moose.SERVERS";

    private Servers servers;
    private AppWebViewClient client;
    private Updates updates;
    private RoomWatch room;
    private HomeNetwork home;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // A restored activity doesn't open its old link again (below).
        RoomWatch.beforeStart(this, savedInstanceState == null ? getIntent() : null);
        super.onCreate(savedInstanceState);
        EdgeToEdge.enable(this);
        servers = new Servers(this);
        updates = new Updates(this);
        client = new AppWebViewClient(bridge, this, servers);
        bridge.setWebViewClient(client);
        Questions questions = new Questions(this);
        home = new HomeNetwork(this, bridge.getWebView(), questions);
        AppChromeClient chrome = new AppChromeClient(bridge, this, servers, questions);
        bridge.getWebView().setWebChromeClient(chrome);
        room = new RoomWatch(this, bridge.getWebView(), chrome::choosing);
        // The page needs none of these: no files, no content providers, no
        // location, no windows opened by script.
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
            home.opened(bridge.getWebView().getUrl());
        });
        bridge.getWebView().addJavascriptInterface(new FilesBridge(saves), "mooseFiles");
        // Capacitor loads the bare setup page whenever the activity is made,
        // also when Android recreates it; a restored activity reopens the
        // latest server rather than replaying the intent's shared link.
        open(savedInstanceState == null ? getIntent() : new Intent());
    }

    @Override
    public void onStart() {
        super.onStart();
        updates.check();
        room.started();
        home.opened(bridge.getWebView().getUrl());
    }

    @Override
    public void onStop() {
        super.onStop();
        room.stopped();
    }

    @Override
    public void onDestroy() {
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
        // Over a page of the app (a call, say), a link opens only once the
        // person agrees, as in the desktop app.
        String link = linkIn(intent);
        if (link != null && Routes.isAppPage(bridge.getWebView().getUrl())) {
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
        } else if (!ACTION_SERVERS.equals(intent.getAction()) && !saved.isEmpty()) {
            url = saved.get(0) + "/";
        } else {
            url = Routes.SETUP_ORIGIN + "/" + (saved.isEmpty() ? "" : "?servers=" + Uri.encode(String.join(",", saved)));
        }
        client.open(bridge.getWebView(), url);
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
