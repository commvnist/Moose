package io.github.commvnist.moose;

import android.app.AlertDialog;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.res.AssetManager;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.StatFs;
import android.util.Log;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebView;
import com.getcapacitor.Bridge;
import com.getcapacitor.BridgeWebViewClient;
import java.io.IOException;
import java.io.InputStream;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Shows the web app from the app's own files under the address of the server
 * it talks to, as the desktop app does (desktop/README.md): the page works as
 * on the website while its code comes from this package, never from a server.
 * Everything else goes to the network unchanged.
 */
final class AppWebViewClient extends BridgeWebViewClient {
    /** The web app's build, under the assets Capacitor copies from www/. */
    private static final String APP_ASSETS = "public/app/";

    /**
     * The server's own headers for the app (crates/server/src/web.rs
     * `security_headers`, also sent by desktop/src/main.js `appHeaders`).
     */
    private static final Map<String, String> HEADERS = Map.of(
        "Content-Security-Policy",
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; "
            + "connect-src 'self' wss: https:; img-src 'self' data: blob:; media-src blob:; style-src 'self'; "
            + "font-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        "X-Content-Type-Options", "nosniff",
        "Referrer-Policy", "no-referrer",
        "Permissions-Policy",
        "publickey-credentials-create=(self), publickey-credentials-get=(self), microphone=(self), camera=(self), geolocation=()",
        "Cache-Control", "no-cache"
    );

    private static final Map<String, String> TYPES = Map.of(
        "html", "text/html",
        "js", "text/javascript",
        "css", "text/css",
        "wasm", "application/wasm",
        "svg", "image/svg+xml",
        "json", "application/json",
        "png", "image/png",
        "woff2", "font/woff2"
    );

    private final Context context;
    private final AssetManager assets;
    private final Servers servers;
    /** The origins the view opened app pages on; only these get the app's files. */
    private final Set<String> appOrigins = ConcurrentHashMap.newKeySet();
    private final KeyBridge keys;
    private final PushBridge pushes;

    AppWebViewClient(Bridge bridge, Context context, Servers servers, PushBridge.Phone notices) {
        super(bridge);
        this.context = context;
        this.assets = context.getAssets();
        this.servers = servers;
        appOrigins.addAll(servers.list());
        PhoneKeys phone = new PhoneKeys(context);
        keys = new KeyBridge(new SystemKey(phone, phone, KeyBridge.RUN), () -> new StatFs(context.getDataDir().getPath()).getAvailableBytes(), appOrigins);
        keys.listen(bridge.getWebView());
        pushes = new PushBridge(PushReceiver.book(context), notices, appOrigins);
        pushes.listen(bridge.getWebView());
    }

    /** Runs whenever a page starts loading: the page before it is gone. */
    private Runnable pageStarted = () -> {};

    void onPageStart(Runnable run) {
        pageStarted = run;
    }

    @Override
    public void onPageStarted(WebView view, String url, Bitmap favicon) {
        super.onPageStarted(view, url, favicon);
        pageStarted.run();
    }

    /**
     * Opens `url`, a page the app itself opens, and lets the view show app
     * pages on its server. A server that is new gets its way to the key store
     * and to notifications first, which only a page loaded after that has.
     */
    void open(WebView view, String url) {
        String origin = Routes.appOrigin(url);
        if (origin != null && appOrigins.add(origin)) {
            keys.listen(view);
            pushes.listen(view);
        }
        view.loadUrl(url);
    }

    @Override
    public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
        String url = request.getUrl().toString();
        String origin = Routes.appOrigin(url);
        if ("GET".equals(request.getMethod()) && origin != null && appOrigins.contains(origin)) {
            String path = request.getUrl().getPath();
            String asset = Routes.isAppPage(url) ? "index.html" : path != null && !path.contains("..") ? path.substring(1) : null;
            WebResourceResponse found = asset == null || asset.isEmpty() ? null : open(asset);
            if (found != null) return found;
        }
        return super.shouldInterceptRequest(view, request);
    }

    /** The app's file `asset`, or null when the build has no such file. */
    private WebResourceResponse open(String asset) {
        InputStream stream;
        try {
            stream = assets.open(APP_ASSETS + asset);
        } catch (IOException e) {
            return null;
        }
        String extension = asset.substring(asset.lastIndexOf('.') + 1);
        String type = TYPES.getOrDefault(extension, "application/octet-stream");
        String encoding = type.startsWith("text/") || type.equals("application/json") ? "utf-8" : null;
        return new WebResourceResponse(type, encoding, 200, "OK", HEADERS, stream);
    }

    @Override
    public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
        String asked = request.getUrl().toString();
        // Behind a door: opened at the page's own address, never asked of the server.
        String to = Routes.pageOf(asked);
        if (request.isForMainFrame() && Routes.mayNavigate(view.getUrl(), to, servers.list())) {
            if (Routes.asksFirst(view.getUrl(), to)) {
                askToLeave(context, to, () -> open(view, to));
                return true;
            }
            if (to.equals(asked) && appOrigins.contains(Routes.appOrigin(to))) return false;
            // Not left to the view, which is already on its way there.
            view.post(() -> open(view, to));
            return true;
        }
        if (request.isForMainFrame()) openOutside(context, request.getUrl());
        return true;
    }

    /** Asks before `link` replaces the page the person is on, then runs `open`. */
    static void askToLeave(Context context, String link, Runnable open) {
        new AlertDialog.Builder(context)
                .setTitle("Open the link to " + Uri.parse(link).getHost() + "?")
                .setMessage("This leaves the page you're on, and ends a call you're in.")
                .setPositiveButton("Open", (dialog, which) -> open.run())
                .setNegativeButton("Cancel", null)
                .show();
    }

    /** Remembers a server once a link has done its job there (the app moves to "/"). */
    @Override
    public void doUpdateVisitedHistory(WebView view, String url, boolean isReload) {
        super.doUpdateVisitedHistory(view, url, isReload);
        if (!Routes.isAppRoot(url)) return;
        servers.remember(Routes.appOrigin(url));
        pushes.front(Routes.appOrigin(url));
    }

    /** Opens a web link in the person's browser instead. */
    static void openOutside(Context context, Uri url) {
        String scheme = url.getScheme();
        if (!"https".equals(scheme) && !"http".equals(scheme) && !"mailto".equals(scheme)) return;
        try {
            context.startActivity(new Intent(Intent.ACTION_VIEW, url).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } catch (ActivityNotFoundException e) {
            Log.w("Moose", "no app opens " + scheme + " links", e);
        }
    }
}
