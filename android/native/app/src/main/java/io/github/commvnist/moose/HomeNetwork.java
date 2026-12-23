package io.github.commvnist.moose;

import android.app.AlertDialog;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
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
import java.util.concurrent.Executors;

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
    private final ExecutorService finds = Executors.newSingleThreadExecutor();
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
        if (android.os.Build.VERSION.SDK_INT < SINCE || !Routes.isAppPage(url)) return;
        if (allowed()) {
            // In the settings, meanwhile.
            if (refused) view.reload();
            refused = false;
            return;
        }
        String host = Uri.parse(url).getHost();
        if (host == null || asked.contains(host)) return;
        finds.execute(() -> {
            if (atHome(host)) activity.runOnUiThread(() -> ask(host));
        });
    }

    void destroyed() {
        finds.shutdownNow();
    }

    private boolean allowed() {
        return activity.checkSelfPermission(PERMISSION) == PackageManager.PERMISSION_GRANTED;
    }

    private void ask(String host) {
        if (activity.isFinishing() || activity.isDestroyed() || allowed() || !asked.add(host)) return;
        // Android's own question speaks of devices nearby, not of a server.
        new AlertDialog.Builder(activity)
                .setTitle(activity.getString(R.string.home_title, host))
                .setMessage(R.string.home_why)
                .setPositiveButton(R.string.home_next, (dialog, which) -> questions.ask(new String[] { PERMISSION }, () -> {
                    if (allowed()) view.reload();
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
        try {
            for (InetAddress address : InetAddress.getAllByName(host)) {
                if (isPrivate(address) || isLinked(address)) return true;
            }
        } catch (UnknownHostException e) {
            // Nothing to reach at all just now.
        }
        return false;
    }

    /** Whether `address` is in the network this phone is in, whatever its number. */
    private boolean isLinked(InetAddress address) {
        ConnectivityManager networks = activity.getSystemService(ConnectivityManager.class);
        LinkProperties links = networks.getLinkProperties(networks.getActiveNetwork());
        if (links == null) return false;
        for (RouteInfo route : links.getRoutes()) {
            if (!route.hasGateway() && !route.isDefaultRoute() && route.matches(address)) return true;
        }
        return false;
    }

    /**
     * The addresses Android takes for the local network: 10/8, 172.16/12,
     * 192.168/16, 169.254/16, 100.64/10, fe80::/10, and fc00::/7, which are
     * never on the internet. This phone itself isn't one.
     */
    static boolean isPrivate(InetAddress address) {
        byte[] bytes = address.getAddress();
        if (bytes.length == 4 && (bytes[0] & 0xff) == 100 && (bytes[1] & 0xc0) == 64) return true;
        if (bytes.length == 16 && (bytes[0] & 0xfe) == 0xfc) return true;
        return address.isSiteLocalAddress() || address.isLinkLocalAddress();
    }
}
