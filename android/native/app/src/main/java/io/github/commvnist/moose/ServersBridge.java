package io.github.commvnist.moose;

import android.webkit.JavascriptInterface;
import java.util.function.Consumer;
import java.util.function.Supplier;

/**
 * The pages' way to the list of servers, as `mooseServers`
 * (web/src/appServers.ts, desktop/src/setup/setup.js): an app page says that
 * somebody is signed in there, and leads back to the setup page; the setup
 * page alone takes a server off the list. Which page asks is read from the
 * view, never taken from the call.
 */
final class ServersBridge {
    private final Supplier<String> shown;
    private final Consumer<String> remember;
    private final Consumer<String> forget;
    private final Consumer<String> setup;
    private final Consumer<Runnable> main;

    /**
     * `shown`: the address of the page in the view; `remember` and `forget`
     * change the list by a server's origin; `setup` opens the setup page with
     * a text filled in; `main` runs on the view's thread.
     */
    ServersBridge(Supplier<String> shown, Consumer<String> remember, Consumer<String> forget, Consumer<String> setup, Consumer<Runnable> main) {
        this.shown = shown;
        this.remember = remember;
        this.forget = forget;
        this.setup = setup;
        this.main = main;
    }

    @JavascriptInterface
    public void signedIn() {
        main.accept(() -> {
            if (Routes.isAppPage(shown.get())) remember.accept(Routes.appOrigin(shown.get()));
        });
    }

    /** `server` is filled in on the setup page, where the person goes on or doesn't. */
    @JavascriptInterface
    public void show(String server) {
        main.accept(() -> {
            if (Routes.isAppPage(shown.get())) setup.accept(server == null ? "" : server);
        });
    }

    @JavascriptInterface
    public void forget(String origin) {
        main.accept(() -> {
            if (Routes.isSetup(shown.get())) forget.accept(origin);
        });
    }
}
