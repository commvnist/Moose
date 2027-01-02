package io.github.commvnist.moose;

import android.webkit.JavascriptInterface;
import java.util.StringJoiner;
import java.util.function.Consumer;
import java.util.function.Predicate;

/**
 * The pages' way to the list of servers, as `mooseServers`
 * (web/src/platform/androidBridges.ts, desktop/src/setup/setup.js): an app page
 * says whether somebody is signed in there, and leads back to the setup page;
 * one whose server is on the list hears of the other servers, and opens one of
 * them or an invite to a new one; the setup page alone takes a server off the
 * list. Which page asks is read from the view, never taken from the call.
 */
final class ServersBridge {
    /** The view the pages are in. */
    interface View {
        /** The address of the page in it. */
        String shown();
        /** Whether the app opened it for `origin`. */
        boolean opened(String origin);
        /** Opens a page of the app. */
        void open(String url);
        /** Opens the setup page with `text` filled in. */
        void setup(String text);
        /** Runs `script` in the page. */
        void run(String script);
        /** Runs `work` on the view's thread. */
        void post(Runnable work);
    }

    private final View view;
    private final Servers servers;
    private final Predicate<String> news;
    private final Consumer<String> seen;

    /** `news`: whether pushes came for an origin since its page was seen; `seen`: none count any more. */
    ServersBridge(View view, Servers servers, Predicate<String> news, Consumer<String> seen) {
        this.view = view;
        this.servers = servers;
        this.news = news;
        this.seen = seen;
    }

    /** Runs `work` with the origin of the app's page in the view, where there is one. */
    private void forPage(Consumer<String> work) {
        view.post(() -> {
            String url = view.shown();
            if (Routes.isAppPage(url)) work.accept(Routes.appOrigin(url));
        });
    }

    /** The same where its server is on the list: no other page hears of the others or opens one. */
    private void forListed(Consumer<String> work) {
        forPage(origin -> {
            if (servers.list().contains(origin)) work.accept(origin);
        });
    }

    @JavascriptInterface
    public void signedIn() {
        forPage(origin -> {
            // Only a server the app itself went to, whatever the view shows.
            if (!view.opened(origin)) return;
            servers.remember(origin);
            tell();
        });
    }

    @JavascriptInterface
    public void signedOut() {
        forListed(origin -> {
            servers.signedOut(origin);
            seen.accept(origin);
        });
    }

    /** What the community of the page's own server is called; "" where that is to be told to nobody. */
    @JavascriptInterface
    public void called(String name) {
        forListed(origin -> servers.called(origin, name == null ? "" : name));
    }

    /** Tells the page the other servers, by an event. */
    @JavascriptInterface
    public void list() {
        tell();
    }

    void tell() {
        forListed(origin -> {
            StringJoiner all = new StringJoiner(",", "[", "]");
            for (String other : servers.others(origin)) {
                all.add("{\"origin\":" + PushBridge.quoted(other) + ",\"name\":" + PushBridge.quoted(servers.name(other)) + ",\"news\":" + news.test(other) + "}");
            }
            // The view may be on its way to another page: only the one that is meant takes it.
            view.run("if(location.origin===" + PushBridge.quoted(origin) + ")dispatchEvent(new CustomEvent('mooseservers',{detail:" + PushBridge.quoted(all.toString()) + "}))");
        });
    }

    /** `link`: an invite to a server, or the bare address of one on the list. */
    @JavascriptInterface
    public void open(String link) {
        forListed(origin -> {
            String to = Routes.serverToOpen(link);
            if (to == null || (Routes.isAppRoot(to) && !servers.list().contains(Routes.appOrigin(to)))) return;
            view.open(to);
        });
    }

    /** `server` is filled in on the setup page, where the person goes on or doesn't. */
    @JavascriptInterface
    public void show(String server) {
        forPage(origin -> view.setup(server == null ? "" : server));
    }

    @JavascriptInterface
    public void forget(String origin) {
        view.post(() -> {
            if (Routes.isSetup(view.shown())) servers.forget(origin);
        });
    }
}
