package io.github.commvnist.moose;

import java.net.URI;
import java.net.URISyntaxException;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Which addresses the app opens as its own pages: the Android twin of
 * desktop/src/setup/routes.js, which the setup page itself runs. Change both
 * together. Unlike the desktop app, only HTTPS: the phone is no server, and
 * https://localhost is Capacitor's own origin for the setup page.
 */
final class Routes {
    /** The setup page's origin (Capacitor's local server). */
    static final String SETUP_ORIGIN = "https://localhost";

    /** The paths the web app answers itself (web/src/entry/route.tsx `route()`). */
    private static final Set<String> APP_PATHS = Set.of("/", "/invite", "/claim", "/join", "/friend");

    /**
     * A private server's door: the first part of the path in a link people
     * send (`https://chat.example/<door>/invite#…`), the end of the fragment
     * in the page's own address (`https://chat.example/invite#…!<door>`),
     * which no request carries.
     */
    private static final Pattern DOOR_FIRST = Pattern.compile("/([0-9a-f]{32})(/.*)?");
    private static final Pattern DOOR_LAST = Pattern.compile("![0-9a-f]{32}$");

    private Routes() {}

    /** Whether `url` is the setup page's. */
    static boolean isSetup(String url) {
        return url != null && (url.equals(SETUP_ORIGIN) || url.startsWith(SETUP_ORIGIN + "/"));
    }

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

    /**
     * Whether `url` is the page that takes in an account that moves to its
     * server (web/src/entry/Onboarding.tsx `MoveHere`). Only a window of its own shows it
     * (MoveWindow).
     */
    static boolean isMovePage(String url) {
        URI uri = parse(url);
        return appOrigin(url) != null && pathOf(uri).equals("/move") && uri.getRawQuery() == null
                && DOOR_LAST.matcher(fragmentOf(uri)).replaceFirst("").isEmpty();
    }

    /**
     * Whether the page at `from` may open the window at `to` that an account
     * moves in, once its person said where to (web/src/Settings.tsx `startMove`).
     */
    static boolean mayMove(String from, String to) {
        return isAppRoot(from) && isMovePage(to) && !appOrigin(to).equals(appOrigin(from));
    }

    private static String pathOf(URI uri) {
        String path = uri.getRawPath();
        return path == null || path.isEmpty() ? "/" : path;
    }

    private static String fragmentOf(URI uri) {
        String fragment = uri.getRawFragment();
        return fragment == null ? "" : fragment;
    }

    /**
     * The page's own address for `url`, where that is a page behind a door;
     * any other `url` as it is.
     */
    static String pageOf(String url) {
        URI uri = parse(url);
        String origin = appOrigin(url);
        if (origin == null) return url;
        Matcher behind = DOOR_FIRST.matcher(pathOf(uri));
        String fragment = fragmentOf(uri);
        if (!behind.matches() || DOOR_LAST.matcher(fragment).find()) return url;
        String page = behind.group(2) == null ? "/" : behind.group(2);
        boolean opens = page.equals("/")
                ? fragment.isEmpty() && uri.getRawQuery() == null
                : (page.equals("/invite") || page.equals("/claim") || page.equals("/friend")) && !fragment.isEmpty();
        if (!opens) return url;
        String query = uri.getRawQuery() == null ? "" : "?" + uri.getRawQuery();
        return origin + page + query + "#" + fragment + "!" + behind.group(1);
    }

    /**
     * Whether `url` is the app's root on its server, where a link has done its
     * job: not yet while the address holds a door.
     */
    static boolean isAppRoot(String url) {
        return isAppPage(url) && pathOf(parse(url)).equals("/") && !DOOR_LAST.matcher(fragmentOf(parse(url))).find();
    }

    /**
     * The page to open for an invite or setup link
     * (`https://chat.example/invite#…`), or a private server's own
     * (`https://chat.example/<door>/`), else null.
     */
    static String linkToOpen(String text) {
        URI uri = parse(text);
        if (uri == null || appOrigin(text) == null) return null;
        String page = pageOf(uri.toString());
        uri = parse(page);
        String path = pathOf(uri);
        String secret = DOOR_LAST.matcher(fragmentOf(uri)).replaceFirst("");
        boolean link = (path.equals("/invite") || path.equals("/claim")) && !secret.isEmpty();
        boolean server = path.equals("/") && secret.isEmpty() && !isAppRoot(page) && uri.getRawQuery() == null;
        return link || server ? page : null;
    }

    /**
     * The link of those a `moose://` link stands for, the scheme the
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
     * links and servers' front pages, where people sign in; an app page
     * opens other app pages, and another server's root only with its door. A
     * page behind a door is asked about as `pageOf` gives it.
     */
    static boolean mayNavigate(String from, String to) {
        URI source = parse(from);
        if (source == null || parse(to) == null) return false;
        if ((source.getScheme() + "://" + source.getAuthority()).equals(SETUP_ORIGIN)) {
            return linkToOpen(to) != null || isAppRoot(to);
        }
        if (!isAppPage(from) || !isAppPage(to)) return false;
        return !pathOf(parse(to)).equals("/") || appOrigin(to).equals(appOrigin(from)) || linkToOpen(to) != null;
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
