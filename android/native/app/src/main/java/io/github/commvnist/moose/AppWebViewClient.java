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
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebView;
import androidx.activity.OnBackPressedCallback;
import com.getcapacitor.Bridge;
import com.getcapacitor.BridgeWebViewClient;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.BooleanSupplier;

/**
 * Shows the web app from the app's own files under the address of the server
 * it talks to, as the desktop app does (desktop/README.md): the page works as
 * on the website while its code comes from this package, never from a server.
 * What pages load besides goes to the network unchanged, but no page does
 * (`Routes.refused`).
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
    private final WebView view;
    private final AssetManager assets;
    private final Servers servers;
    /** The origins the view opened app pages on; only these get the app's files. */
    private final Set<String> appOrigins = ConcurrentHashMap.newKeySet();
    /** Those whose pages the app's own view may open: they have their ways to the app there. */
    private final Set<String> opened = new HashSet<>();
    private final KeyBridge keys;
    private final PushBridge pushes;
    private final FingerBridge finger;
    private final PasskeyBridge passkeys;

    AppWebViewClient(Bridge bridge, Context context, Servers servers, PushBridge.Phone notices, FingerBridge.Phone fingers) {
        super(bridge);
        this.context = context;
        view = bridge.getWebView();
        this.assets = context.getAssets();
        this.servers = servers;
        appOrigins.addAll(servers.list());
        opened.addAll(appOrigins);
        PhoneKeys phone = new PhoneKeys(context);
        keys = new KeyBridge(new SystemKey(phone, phone, KeyBridge.RUN), new KeyBridge.Disk() {
            @Override
            public long free() {
                return new StatFs(context.getDataDir().getPath()).getAvailableBytes();
            }

            @Override
            public Mend.Came mend(String when, String origin) {
                return Mend.asked(context, when, origin);
            }
        }, appOrigins);
        keys.listen(bridge.getWebView());
        pushes = new PushBridge(PushReceiver.book(context), notices, appOrigins);
        pushes.listen(bridge.getWebView());
        finger = new FingerBridge(fingers, appOrigins);
        finger.listen(bridge.getWebView());
        passkeys = new PasskeyBridge(bridge.getActivity(), appOrigins);
        passkeys.listen(bridge.getWebView());
    }

    private MoveWindow move;

    /** Has the pages opened from now on reach the window an account moves in. */
    void setMove(MoveWindow window) {
        move = window;
        move.listen(appOrigins);
    }

    /** Runs whenever a page starts loading: the page before it is gone. */
    private Runnable pageStarted = () -> {};

    void onPageStart(Runnable run) {
        pageStarted = run;
    }

    @Override
    public void onPageStarted(WebView view, String url, Bitmap favicon) {
        super.onPageStarted(view, url, favicon);
        steps.loads();
        back.setEnabled(false);
        pageStarted.run();
    }

    private final BackSteps steps = new BackSteps();
    /** Without it, Back would leave the app, whatever is open in the page. Off where there is no step to take, so that Android does its own. */
    private final OnBackPressedCallback back = new OnBackPressedCallback(false) {
        @Override
        public void handleOnBackPressed() {
            view.goBack();
        }
    };

    /**
     * Opens `url`, a page the app itself opens, and lets the view show app
     * pages on its server. A server that is new gets its way to the key store
     * and to notifications first, which only a page loaded after that has.
     */
    void open(WebView view, String url) {
        String origin = Routes.appOrigin(url);
        if (origin != null && opened.add(origin)) {
            appOrigins.add(origin);
            keys.listen(view);
            pushes.listen(view);
            finger.listen(view);
            passkeys.listen(view);
            move.listen(appOrigins);
        }
        view.loadUrl(url);
    }

    /** Whether the app's own view was opened for `origin`. On the view's thread. */
    boolean opened(String origin) {
        return opened.contains(origin);
    }

    /** Gives `window`, which is about to show the page an account moves to at `origin`, that page and its way to the key store. */
    void prepare(WebView window, String origin) {
        appOrigins.add(origin);
        keys.listen(window);
    }

    /** Whether the app's own page speaks, as KeyBridge asks it. */
    boolean isAppsOwn(String source, boolean isMainFrame, String page) {
        return KeyBridge.pageOrigin(source, isMainFrame, page, appOrigins) != null;
    }

    @Override
    public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
        WebResourceResponse own = answer(request, false);
        return own != null ? own : super.shouldInterceptRequest(view, request);
    }

    /**
     * What `request` gets in place of the network: the app's own file, or
     * nothing where it asks for another page. Null for what goes to the network
     * and for the setup page, which is Capacitor's to answer. `moves`: in the
     * window an account moves in.
     */
    WebResourceResponse answer(WebResourceRequest request, boolean moves) {
        String url = request.getUrl().toString();
        String origin = Routes.appOrigin(url);
        if ("GET".equals(request.getMethod()) && origin != null && appOrigins.contains(origin)) {
            String path = request.getUrl().getPath();
            String asset = Routes.isAppPage(url) || (moves && Routes.isMovePage(url)) ? "index.html" : path != null && !path.contains("..") ? path.substring(1) : null;
            WebResourceResponse file = asset == null || asset.isEmpty() ? null : open(asset);
            if (file != null) return file;
        }
        if (!Routes.refused(request.isForMainFrame(), url, moves)) return null;
        return new WebResourceResponse("text/plain", "utf-8", 403, "Forbidden", HEADERS, new ByteArrayInputStream(new byte[0]));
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
        if (request.isForMainFrame() && move.strays(asked)) return true;
        // Behind a door: opened at the page's own address, never asked of the server.
        String to = Routes.pageOf(asked);
        if (request.isForMainFrame() && Routes.mayNavigate(view.getUrl(), to)) {
            if (Routes.asksFirst(view.getUrl(), to)) {
                askToLeave(context, to, () -> open(view, to));
                return true;
            }
            if (to.equals(asked) && opened.contains(Routes.appOrigin(to))) return false;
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

    /** A server's page is there once a link has done its job (the app moves to "/"). */
    @Override
    public void doUpdateVisitedHistory(WebView view, String url, boolean isReload) {
        super.doUpdateVisitedHistory(view, url, isReload);
        steps.shows(view.copyBackForwardList().getCurrentIndex());
        back.setEnabled(steps.can());
        if (Routes.isAppRoot(url)) pushes.front(Routes.appOrigin(url));
    }

    private BooleanSupplier pageEnded = () -> false;

    /** Runs once the process that draws the app's pages has ended, with every view of them; false leaves the rest to Android, which ends the app. */
    void onPageEnd(BooleanSupplier run) {
        pageEnded = run;
    }

    @Override
    public boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
        return pageEnded.getAsBoolean();
    }

    /** What Back does in the page. To be asked for last, so that it comes before what a call does with it. */
    OnBackPressedCallback back() {
        return back;
    }

    /** The person looks at the page of `origin` again, or it has no account any more. */
    void seen(String origin) {
        pushes.seen(origin);
    }

    /** Whether pushes came for `origin` that its page hasn't shown. */
    boolean news(String origin) {
        return pushes.news(origin);
    }

    /** The app goes out of sight with the page of `origin`. */
    void left(String origin) {
        pushes.left(origin);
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
