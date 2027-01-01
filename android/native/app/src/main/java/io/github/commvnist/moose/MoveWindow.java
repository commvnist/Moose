package io.github.commvnist.moose;

import android.annotation.SuppressLint;
import android.app.AlertDialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.Message;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebBackForwardList;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.TextView;
import androidx.activity.ComponentDialog;
import androidx.activity.OnBackPressedCallback;
import androidx.annotation.NonNull;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;
import androidx.webkit.JavaScriptReplyProxy;
import androidx.webkit.WebMessageCompat;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Objects;
import java.util.Set;
import java.util.function.Consumer;

/**
 * The window an account moves in (Moves), over the app's own page, which goes
 * on under it: a second WebView, made for the window that page opens, so that
 * the two can message each other as `opener` and window. It is no activity,
 * so no other app can open or reach it.
 *
 * The account's page asks for it as `mooseMove`, a message listener as
 * KeyBridge is and for the same reasons (web/src/phoneMove.ts): it sends
 * "open &lt;address&gt;" and hears "ready", after which it opens the window,
 * or "refused"; "ended" once the window is gone again; and it sends "done"
 * when it has followed the move and the old home knows, or "untold".
 *
 * The window's own page says as `mooseMoving` when it starts to make the
 * account ("making"), and when that failed ("failed") or no answer came to it
 * ("unsure"), to this try or to one before. It says one of the last two as it
 * opens, too: that server's page keeps such tries (web/src/shared/moveTries.ts), and
 * says there how to sign in. This app keeps the server, to say so itself where
 * the window is gone, whatever ended it. And it says as "used" that the person
 * does something there, which the account's page hears too, as its lock counts
 * the time without that.
 */
final class MoveWindow implements Moves.Phone, WebViewCompat.WebMessageListener {
    private static final String NAME = "mooseMove";
    private static final String OPEN = "open ";
    private static final String DONE = "done";
    private static final String UNTOLD = "untold";
    private static final String WINDOWS_NAME = "mooseMoving";
    private static final String MAKING = "making";
    private static final String FAILED = "failed";
    private static final String UNSURE = "unsure";
    private static final String USED = "used";

    private static final String UNCLEAR = "unclear-move";
    private static final String UNTOLD_HOME = "untold-move";

    private final AppCompatActivity activity;
    private final SharedPreferences kept;
    private final WebView view;
    private final AppWebViewClient client;
    private final Servers servers;
    private final HomeNetwork home;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Moves moves = new Moves(this);
    /** The way back to the page that asked, while it is there. */
    private JavaScriptReplyProxy asker;
    private ComponentDialog window;
    private WebView page;
    /** Whether the window took up the page it was opened for. */
    private boolean began;
    private AlertDialog question;
    /** What the person asked the app for while it only waited to open the new home. */
    private Runnable then;

    MoveWindow(AppCompatActivity activity, WebView view, AppWebViewClient client, Servers servers, HomeNetwork home) {
        this.activity = activity;
        this.kept = activity.getSharedPreferences("moose", Context.MODE_PRIVATE);
        this.view = view;
        this.client = client;
        this.servers = servers;
        this.home = home;
    }

    /** As KeyBridge's, for the app's own view alone. */
    void listen(Set<String> origins) {
        if (origins.isEmpty() || !WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return;
        WebViewCompat.removeWebMessageListener(view, NAME);
        WebViewCompat.addWebMessageListener(view, NAME, new HashSet<>(origins), this);
    }

    @Override
    public void onPostMessage(
            @NonNull WebView from,
            @NonNull WebMessageCompat message,
            @NonNull Uri sourceOrigin,
            boolean isMainFrame,
            @NonNull JavaScriptReplyProxy reply) {
        if (message.getType() != WebMessageCompat.TYPE_STRING || (from != view && from != page)) return;
        String said = message.getData();
        if (said == null || !client.isAppsOwn(sourceOrigin.toString(), isMainFrame, from.getUrl())) return;
        if (from == page) {
            main.post(() -> {
                if (from != page) return;
                if (said.equals(MAKING)) moves.making();
                else if (said.equals(FAILED)) moves.failed();
                else if (said.equals(UNSURE)) moves.lost();
                else if (said.equals(USED)) tell(USED);
            });
        } else if (said.startsWith(OPEN)) {
            asker = reply;
            moves.ask(view.getUrl(), said.substring(OPEN.length()));
        } else if (said.equals(DONE) || said.equals(UNTOLD)) {
            moves.told(said.equals(DONE));
        }
    }

    /** Whether a window is open, which the person may leave for a moment, to fetch a password say. */
    boolean open() {
        return moves.to() != null;
    }

    boolean strays(String url) {
        return moves.strays(url);
    }

    /** The app's own view loads another page, or its page anew: the one that asked is gone. */
    void pageStarted() {
        asker = null;
        moves.left();
    }

    void destroyed() {
        asker = null;
        endQuestion();
        moves.stop();
        main.removeCallbacksAndMessages(null);
    }

    /**
     * Says what a move left open, once its window is gone: where the account may
     * have been made, and which old home may not know. At each start, until the
     * person read it.
     */
    void started() {
        if (question != null && question.isShowing()) return;
        String at = moves.owed();
        String old = moves.untold();
        if (at != null) say(R.string.move_unsure_title, unsureWhy(at), moves::read);
        else if (old != null) say(R.string.move_untold_title, activity.getString(R.string.move_untold_why, Uri.parse(old).getHost()), moves::readUntold);
    }

    private void say(int title, String text, Runnable read) {
        Runnable then = () -> {
            read.run();
            main.post(this::started);
        };
        question = new AlertDialog.Builder(activity)
                .setTitle(title)
                .setMessage(text)
                .setPositiveButton(android.R.string.ok, (dialog, which) -> then.run())
                .setOnCancelListener(dialog -> then.run())
                .show();
    }

    private String unsureWhy(String at) {
        return activity.getString(R.string.move_unsure_why, Uri.parse(at).getHost());
    }

    /** The app's own page opens a window: true where it gets one. */
    boolean opens(WebView from, boolean isDialog, boolean byPerson, Message result) {
        if (from != view || !moves.opens(byPerson && !isDialog)) return false;
        show();
        ((WebView.WebViewTransport) result.obj).setWebView(page);
        result.sendToTarget();
        return true;
    }

    @SuppressLint("SetJavaScriptEnabled")
    private void show() {
        page = new WebView(activity);
        began = false;
        // As the app's own view (MainActivity): it shows the same app.
        WebSettings settings = page.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setGeolocationEnabled(false);
        settings.setJavaScriptCanOpenWindowsAutomatically(false);
        page.setWebViewClient(new Pages());
        // Without onPermissionRequest and onShowFileChooser, it gets no camera, microphone or file.
        page.setWebChromeClient(new WebChromeClient() {
            @Override
            public void onCloseWindow(WebView closed) {
                if (closed == page) main.post(moves::stop);
            }
        });
        client.prepare(page, moves.to());
        WebViewCompat.addWebMessageListener(page, WINDOWS_NAME, Set.of(moves.to()), this);

        window = new ComponentDialog(activity, R.style.AppTheme_Move);
        window.setContentView(R.layout.move);
        window.setCanceledOnTouchOutside(false);
        ((TextView) window.findViewById(R.id.move_title)).setText(activity.getString(R.string.move_title, Uri.parse(moves.to()).getHost()));
        window.getOnBackPressedDispatcher().addCallback(window, new OnBackPressedCallback(true) {
            @Override
            public void handleOnBackPressed() {
                back();
            }
        });
        ((ViewGroup) window.findViewById(R.id.move_page)).addView(page, new ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        window.findViewById(R.id.move_stop).setOnClickListener(v -> leave(null, agreed -> {}));
        fill(window.getWindow(), window.findViewById(R.id.move_root));
        window.show();
        page.requestFocus();
    }

    /** Over the whole screen, clear of the system's bars and the keyboard. */
    private void fill(Window over, View root) {
        over.setLayout(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        over.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        WindowCompat.setDecorFitsSystemWindows(over, false);
        boolean dark = (activity.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        WindowInsetsControllerCompat bars = WindowCompat.getInsetsController(over, over.getDecorView());
        bars.setAppearanceLightStatusBars(!dark);
        bars.setAppearanceLightNavigationBars(!dark);
        Themes.buttons(over);
        ViewCompat.setOnApplyWindowInsetsListener(root, (all, insets) -> {
            Insets taken = insets.getInsets(WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout() | WindowInsetsCompat.Type.ime());
            all.setPadding(taken.left, taken.top, taken.right, taken.bottom);
            // Else the WebView makes room for them once more.
            return WindowInsetsCompat.CONSUMED;
        });
    }

    /** The phone's size of text is another. */
    void textSized(int percent) {
        if (page != null) page.getSettings().setTextZoom(percent);
    }

    private void back() {
        if (moves.arrived() || page == null) return;
        // A question the page asks is a step in its history (web/src/ui/back.ts).
        WebBackForwardList steps = page.copyBackForwardList();
        int now = steps.getCurrentIndex();
        String before = now > 0 ? Routes.appOrigin(steps.getItemAtIndex(now - 1).getUrl()) : null;
        if (before != null && before.equals(Routes.appOrigin(page.getUrl()))) page.goBack();
        else leave(null, agreed -> {});
    }

    /** Asks whether to stop the move, then runs `next`, which hears that the person agreed. While the account is being made it says why that can't be. Once it was, `next` runs at the new home, unasked. `to`: the link that opens then, or null. */
    void leave(String to, Consumer<Boolean> next) {
        if (moves.arrived()) {
            then = () -> next.accept(false);
            return;
        }
        endQuestion();
        if (!moves.mayStop()) {
            question = new AlertDialog.Builder(activity)
                    .setTitle(R.string.move_making_title)
                    .setMessage(activity.getString(R.string.move_making_why, Uri.parse(moves.to()).getHost()))
                    .setPositiveButton(R.string.move_go_on, null)
                    .show();
            return;
        }
        boolean unsure = moves.unsure();
        List<String> why = new ArrayList<>();
        if (unsure) why.add(unsureWhy(moves.to()));
        else if (moves.untouched()) why.add(activity.getString(R.string.move_stop_why));
        if (to != null) why.add(activity.getString(R.string.move_stop_then, Uri.parse(to).getHost()));
        question = new AlertDialog.Builder(activity)
                .setTitle(R.string.move_stop_title)
                .setMessage(String.join("\n\n", why))
                .setPositiveButton(R.string.move_stop, (dialog, which) -> {
                    // The account may be on its way meanwhile.
                    if (!moves.mayStop()) return;
                    moves.stop();
                    if (unsure) moves.read();
                    next.accept(true);
                })
                .setNegativeButton(R.string.move_go_on, null)
                .show();
    }

    /** What the window loads: the page it was opened for, from the app's own files, and nothing else. */
    private final class Pages extends WebViewClient {
        @Override
        public WebResourceResponse shouldInterceptRequest(WebView from, WebResourceRequest request) {
            return client.answer(request, true);
        }

        @Override
        public boolean shouldOverrideUrlLoading(WebView from, WebResourceRequest request) {
            if (from != page || !request.isForMainFrame()) return true;
            if (moves.loads(request.getUrl().toString())) {
                began = true;
                home.opened(moves.to() + "/", () -> {});
                return false;
            }
            // A window opened for anything but what was asked for is none; from the page itself, a link goes to the browser.
            if (!began) main.post(moves::stop);
            else AppWebViewClient.openOutside(activity, request.getUrl());
            return true;
        }

        @Override
        public boolean onRenderProcessGone(WebView from, RenderProcessGoneDetail detail) {
            return client.onRenderProcessGone(from, detail);
        }

        @Override
        public void onPageStarted(WebView from, String url, Bitmap icon) {
            main.post(() -> {
                if (from == page && Routes.isMovePage(url)) moves.reloaded();
            });
        }

        @Override
        public void doUpdateVisitedHistory(WebView from, String url, boolean isReload) {
            main.post(() -> {
                if (from == page) moves.shows(url);
            });
        }
    }

    private void endQuestion() {
        if (question != null) question.dismiss();
        question = null;
    }

    // What Moves needs of Android.

    @Override
    public String unclear() {
        return kept.getString(UNCLEAR, null);
    }

    @Override
    public void unclear(String origin) {
        // At once: the app may be ended right after.
        if (!Objects.equals(origin, unclear())) kept.edit().putString(UNCLEAR, origin).commit();
    }

    @Override
    public String untold() {
        return kept.getString(UNTOLD_HOME, null);
    }

    @Override
    public void untold(String origin) {
        if (!Objects.equals(origin, untold())) kept.edit().putString(UNTOLD_HOME, origin).commit();
    }

    @Override
    public void windows(boolean may) {
        view.getSettings().setSupportMultipleWindows(may);
    }

    @Override
    public void tell(String what) {
        if (asker != null) asker.postMessage(what);
    }

    @Override
    public void arrived(String origin) {
        // First of all: from here on the app opens there, whatever happens to it.
        servers.remember(origin);
        endQuestion();
        page.setVisibility(View.INVISIBLE);
        window.findViewById(R.id.move_stop).setVisibility(View.GONE);
        TextView done = window.findViewById(R.id.move_done);
        done.setText(activity.getString(R.string.move_done, Uri.parse(origin).getHost()));
        done.setVisibility(View.VISIBLE);
    }

    @Override
    public void close() {
        if (window == null) return;
        endQuestion();
        ComponentDialog shown = window;
        WebView old = page;
        window = null;
        page = null;
        ((ViewGroup) old.getParent()).removeView(old);
        shown.dismiss();
        // Gone before the app's own view opens the same server. Its own calls lead here only by `main`, as none of them may destroy it.
        old.stopLoading();
        old.destroy();
        main.post(this::started);
    }

    @Override
    public void open(String url) {
        client.open(view, url);
        if (then != null) main.post(then);
        then = null;
    }

    @Override
    public void later(Runnable what, long ms) {
        main.postDelayed(what, ms);
    }

    @Override
    public void forget(Runnable what) {
        main.removeCallbacks(what);
    }
}
