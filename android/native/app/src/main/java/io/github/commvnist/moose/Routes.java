package io.github.commvnist.moose;

import java.net.URI;
import java.net.URISyntaxException;
import java.util.List;
import java.util.Set;

/**
 * Which addresses the app opens as its own pages: the Android twin of
 * desktop/src/setup/routes.js, which the setup page itself runs. Change both
 * together. Unlike the desktop app, only HTTPS: the phone is no server, and
 * https://localhost is Capacitor's own origin for the setup page.
 */
final class Routes {
    /** The setup page's origin (Capacitor's local server). */
    static final String SETUP_ORIGIN = "https://localhost";

    /** The paths the web app answers itself (web/src/App.tsx `route()`). */
    private static final Set<String> APP_PATHS = Set.of("/", "/invite", "/claim", "/join");

    private Routes() {}

    /** `text` as a URI, or null when it isn't one. */
    private static URI parse(String text) {
        if (text == null) return null;
        try {
            return new URI(text.trim());
        } catch (URISyntaxException e) {
            return null;
        }
    }

    /** The origin of a server the app may run its pages for, or null. */
    static String appOrigin(String url) {
        URI uri = parse(url);
        if (uri == null || !"https".equals(uri.getScheme()) || uri.getRawUserInfo() != null) return null;
        String host = uri.getHost();
        if (host == null || host.isEmpty() || host.equalsIgnoreCase("localhost")) return null;
        // Written as WebView's URL parser writes it, without the default
        // port, so the origin matches the requests the view makes.
        int port = uri.getPort();
        return "https://" + host.toLowerCase(java.util.Locale.ROOT) + (port == -1 || port == 443 ? "" : ":" + port);
    }

    /** Whether `url` is one of the app's pages, shown from the app's own files. */
    static boolean isAppPage(String url) {
        URI uri = parse(url);
        return appOrigin(url) != null && APP_PATHS.contains(pathOf(uri));
    }

    private static String pathOf(URI uri) {
        String path = uri.getRawPath();
        return path == null || path.isEmpty() ? "/" : path;
    }

    /** Whether `url` is the app's root on its server: where a link has done its job. */
    static boolean isAppRoot(String url) {
        return isAppPage(url) && pathOf(parse(url)).equals("/");
    }

    /** An invite or setup link (`https://chat.example/invite#…`), else null. */
    static String linkToOpen(String text) {
        URI uri = parse(text);
        if (uri == null || appOrigin(text) == null) return null;
        String path = pathOf(uri);
        String fragment = uri.getRawFragment();
        boolean opens = path.equals("/invite") || path.equals("/claim");
        return opens && fragment != null && !fragment.isEmpty() ? uri.toString() : null;
    }

    /**
     * The invite or setup link a `moose://` link stands for, the scheme the
     * app is registered for: `moose://chat.example/invite#…` is
     * `https://chat.example/invite#…`. Null for anything else.
     */
    static String linkFromAppLink(String text) {
        URI uri = parse(text);
        if (uri == null) return null;
        if (!"moose".equalsIgnoreCase(uri.getScheme())) return null;
        String authority = uri.getRawAuthority();
        if (authority == null || uri.getRawQuery() != null) return null;
        String path = uri.getRawPath() == null ? "" : uri.getRawPath();
        String fragment = uri.getRawFragment() == null ? "" : "#" + uri.getRawFragment();
        // Parsed again as HTTPS, which checks the host as a web address does
        // and refuses a user name in it.
        return linkToOpen("https://" + authority + path + fragment);
    }

    /**
     * Whether a page at `from` may move the view to `to`. The setup page opens
     * links and the servers this device holds an account on; an app page
     * opens other app pages, and another server's root only as part of a link.
     */
    static boolean mayNavigate(String from, String to, List<String> servers) {
        URI source = parse(from);
        if (source == null || parse(to) == null) return false;
        if ((source.getScheme() + "://" + source.getAuthority()).equals(SETUP_ORIGIN)) {
            return linkToOpen(to) != null || (isAppRoot(to) && servers.contains(appOrigin(to)));
        }
        if (!isAppPage(from) || !isAppPage(to)) return false;
        return !isAppRoot(to) || appOrigin(to).equals(appOrigin(from));
    }

    /**
     * Whether the person is asked before a page at `from` moves the view to
     * `to`, where it may: at the app's root, where people read and call, an
     * invite or setup link is one somebody wrote. The app itself goes from
     * one server's link to another's only while it opens one.
     */
    static boolean asksFirst(String from, String to) {
        return isAppRoot(from) && !isAppRoot(to);
    }
}
