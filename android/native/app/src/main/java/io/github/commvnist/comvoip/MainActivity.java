package io.github.commvnist.comvoip;

import android.app.AlertDialog;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.webkit.WebSettings;
import androidx.activity.EdgeToEdge;
import com.getcapacitor.BridgeActivity;
import java.util.List;

public class MainActivity extends BridgeActivity {
    /** The launcher shortcut that shows the setup page and the saved servers. */
    static final String ACTION_SERVERS = "io.github.commvnist.comvoip.SERVERS";

    private Servers servers;
    private AppWebViewClient client;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        EdgeToEdge.enable(this);
        servers = new Servers(this);
        client = new AppWebViewClient(bridge, this, servers);
        bridge.setWebViewClient(client);
        bridge.getWebView().setWebChromeClient(new AppChromeClient(bridge, client));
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
        client.onPageStart(saves::abortAll);
        bridge.getWebView().addJavascriptInterface(new FilesBridge(saves), "comvoipFiles");
        // Capacitor loads the bare setup page whenever the activity is made,
        // also when Android recreates it; a restored activity reopens the
        // latest server rather than replaying the intent's shared link.
        open(savedInstanceState == null ? getIntent() : new Intent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        // Over a page of the app (a call, say), a link opens only once the
        // person agrees, as in the desktop app.
        String link = linkIn(intent);
        if (link != null && Routes.isAppPage(bridge.getWebView().getUrl())) {
            new AlertDialog.Builder(this)
                    .setTitle("Open the link to " + Uri.parse(link).getHost() + "?")
                    .setMessage("This leaves the page you're on, and ends a call you're in.")
                    .setPositiveButton("Open", (dialog, which) -> open(intent))
                    .setNegativeButton("Cancel", null)
                    .show();
            return;
        }
        open(intent);
    }

    /**
     * Shows what `intent` asks for: a shared invite link, a hemstow:// link,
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
        client.allow(url);
        bridge.getWebView().loadUrl(url);
    }

    /** The invite or setup link `intent` carries (shared text, a hemstow:// link), or null. */
    private static String linkIn(Intent intent) {
        if (Intent.ACTION_SEND.equals(intent.getAction())) return sharedLink(intent.getStringExtra(Intent.EXTRA_TEXT));
        if (Intent.ACTION_VIEW.equals(intent.getAction())) return Routes.linkFromAppLink(intent.getDataString());
        return null;
    }

    /** The first invite or setup link in shared text, or null. */
    private static String sharedLink(String text) {
        if (text == null) return null;
        for (String word : text.split("\\s+")) {
            String link = Routes.linkToOpen(word);
            if (link != null) return link;
        }
        return null;
    }
}
