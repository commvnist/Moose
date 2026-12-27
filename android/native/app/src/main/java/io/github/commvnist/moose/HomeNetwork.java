package io.github.commvnist.moose;

import android.app.AlertDialog;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.RouteInfo;
import android.net.Uri;
import android.provider.Settings;
import android.webkit.WebView;
import androidx.appcompat.app.AppCompatActivity;
import java.net.InetAddress;
import java.net.UnknownHostException;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

/**
 * Lets the app reach a server in the person's own network. From Android 17 on
 * that takes a permission, without which such a server just doesn't answer.
 * It is asked for only when a page of a server at such an address is open.
 */
final class HomeNetwork {
    /** Manifest.permission.ACCESS_LOCAL_NETWORK, and the first Android that has it. */
    private static final String PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK";
    private static final int SINCE = 37;

    private final AppCompatActivity activity;
    private final WebView view;
    private final Questions questions;
    private final ExecutorService finds = finder();
    /** The servers asked for in this run of the app: each once. */
    private final Set<String> asked = new HashSet<>();
    private boolean refused;

    HomeNetwork(AppCompatActivity activity, WebView view, Questions questions) {
        this.activity = activity;
        this.view = view;
        this.questions = questions;
    }

    /** The page at `url` opened, or is before the person again. */
    void opened(String url) {
        opened(url, view::reload);
    }

    /** `anew`: loads that page once the app may reach its server. */
    void opened(String url, Runnable anew) {
        if (android.os.Build.VERSION.SDK_INT < SINCE || !Routes.isAppPage(url)) return;
        if (allowed()) {
            // In the settings, meanwhile.
            if (refused) anew.run();
            refused = false;
            return;
        }
        String host = Uri.parse(url).getHost();
        if (host == null || asked.contains(host)) return;
        finds.execute(() -> {
            if (atHome(host)) activity.runOnUiThread(() -> ask(host, anew));
        });
    }

    /** One look after another. A page can still tell of itself once the app's window is gone: nothing is looked up for it then. */
    static ExecutorService finder() {
        return new ThreadPoolExecutor(1, 1, 0, TimeUnit.MILLISECONDS, new LinkedBlockingQueue<>(), new ThreadPoolExecutor.DiscardPolicy());
    }

    void destroyed() {
        finds.shutdownNow();
    }

    private boolean allowed() {
        return activity.checkSelfPermission(PERMISSION) == PackageManager.PERMISSION_GRANTED;
    }

    private void ask(String host, Runnable anew) {
        if (activity.isFinishing() || activity.isDestroyed() || allowed() || !asked.add(host)) return;
        // Android's own question speaks of devices nearby, not of a server.
        new AlertDialog.Builder(activity)
                .setTitle(activity.getString(R.string.home_title, host))
                .setMessage(R.string.home_why)
                .setPositiveButton(R.string.home_next, (dialog, which) -> questions.ask(new String[] { PERMISSION }, () -> {
                    if (allowed()) anew.run();
                    else sayWhere(host);
                }))
                .setNegativeButton(R.string.home_not_now, (dialog, which) -> refused = true)
                .setOnCancelListener((dialog) -> refused = true)
                .show();
    }

    private void sayWhere(String host) {
        refused = true;
        new AlertDialog.Builder(activity)
                .setTitle(activity.getString(R.string.home_refused_title, host))
                .setMessage(R.string.home_refused)
                .setPositiveButton(R.string.home_settings, (dialog, which) ->
                        activity.startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", activity.getPackageName(), null))))
                .setNegativeButton(R.string.home_not_now, null)
                .show();
    }

    private boolean atHome(String host) {
        // Android asks the network itself for these names, and that alone needs the permission.
        if (host.endsWith(".local")) return true;
        try {
            for (InetAddress address : InetAddress.getAllByName(host)) {
                if (isLocal(address)) return true;
            }
        } catch (UnknownHostException e) {
            // Nothing to reach at all just now.
        }
        return false;
    }

    /**
     * Whether Android takes `address` for the local network of one this phone
     * is in, as its ConnectivityService does (getEffectiveLocalPrefixes): the
     * subnets of the phone's own addresses, and in a network with a router
     * also the routes that hold them, and those to private IPv6 addresses by
     * another router. So what a VPN leads to isn't limited, but for the VPN's
     * own subnet.
     */
    private boolean isLocal(InetAddress address) {
        ConnectivityManager networks = activity.getSystemService(ConnectivityManager.class);
        for (Network network : networks.getAllNetworks()) {
            LinkProperties links = networks.getLinkProperties(network);
            if (links == null || links.getHttpProxy() != null) continue;
            for (LinkAddress own : links.getLinkAddresses()) {
                if (isLimited(own.getAddress(), own.getPrefixLength(), address)) return true;
            }
            Set<InetAddress> routers = new HashSet<>();
            boolean routed = false;
            for (RouteInfo route : links.getRoutes()) {
                routed |= route.hasGateway();
                if (route.isDefaultRoute()) routers.add(route.getGateway());
            }
            if (!routed) continue;
            for (RouteInfo route : links.getRoutes()) {
                if (route.isDefaultRoute() || !route.matches(address)) continue;
                if (isPrivate6(address) && !routers.contains(route.getGateway())) return true;
                for (LinkAddress own : links.getLinkAddresses()) if (route.matches(own.getAddress())) return true;
            }
        }
        return false;
    }

    /**
     * Whether `address` is in the subnet of the phone's address `own`, and
     * Android limits that one: any for IPv6, and for IPv4 10/8, 172.16/12,
     * 192.168/16, 169.254/16 and 100.64/10.
     */
    static boolean isLimited(InetAddress own, int length, InetAddress address) {
        byte[] a = own.getAddress(), b = address.getAddress();
        if (a.length != b.length || length == 0) return false;
        for (int bit = 0; bit < length; bit++) {
            if (((a[bit / 8] ^ b[bit / 8]) & (0x80 >> bit % 8)) != 0) return false;
        }
        boolean shared = (a[0] & 0xff) == 100 && (a[1] & 0xc0) == 64;
        return a.length == 16 || shared || own.isSiteLocalAddress() || own.isLinkLocalAddress();
    }

    /** fc00::/7, IPv6's own private addresses. */
    private static boolean isPrivate6(InetAddress address) {
        byte[] bytes = address.getAddress();
        return bytes.length == 16 && (bytes[0] & 0xfe) == 0xfc;
    }
}
