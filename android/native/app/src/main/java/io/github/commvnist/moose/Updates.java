package io.github.commvnist.moose;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.util.Log;
import java.io.IOException;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Tells the person, once, when a newer version of the app is out: the
 * Android twin of desktop/src/update.js and of `checkUpdate` in
 * desktop/src/main.js. Change them together. Only a version number is taken
 * from the answer, and the app opens only RELEASES, so no server and no
 * release can send a person to an address or a file of its choosing.
 */
final class Updates {
    /**
     * The page of the newest release. GitHub answers it by naming that
     * release's own page, …/releases/tag/v&lt;version&gt;.
     */
    static final String RELEASES = "https://github.com/commvnist/Moose/releases/latest";

    private static final Pattern TAG =
        Pattern.compile("https://github\\.com/commvnist/Moose/releases/tag/v([0-9]{1,6})\\.([0-9]{1,6})\\.([0-9]{1,6})");
    private static final Pattern VERSION = Pattern.compile("([0-9]{1,6})\\.([0-9]{1,6})\\.([0-9]{1,6})");

    /** When the newest release was last known and, if newer, told of; and the version last told of. */
    private static final String ASKED = "updateAsked";
    private static final String TOLD = "updateTold";
    private static final long DAY_MS = 24 * 3600_000L;
    private static final int TIMEOUT_MS = 10_000;

    private final Activity activity;
    private final SharedPreferences prefs;
    /** Whether an answer is awaited or shown, so there is one at a time. */
    private boolean busy = false;

    Updates(Activity activity) {
        this.activity = activity;
        prefs = activity.getSharedPreferences("moose", Context.MODE_PRIVATE);
    }

    /**
     * The version `location` (where RELEASES leads) names, if it is newer
     * than `current`, else null.
     */
    static String newerVersion(String location, String current) {
        if (location == null || current == null) return null;
        Matcher found = TAG.matcher(location);
        Matcher own = VERSION.matcher(current);
        if (!found.matches() || !own.matches()) return null;
        for (int i = 1; i <= 3; i++) {
            int theirs = Integer.parseInt(found.group(i));
            int ours = Integer.parseInt(own.group(i));
            if (theirs != ours) {
                return theirs > ours
                    ? Integer.parseInt(found.group(1)) + "." + Integer.parseInt(found.group(2)) + "." + Integer.parseInt(found.group(3))
                    : null;
            }
        }
        return null;
    }

    /**
     * Asks for the newest release, once a day, or whenever the app comes to
     * the front while there is no answer (offline, say). Only from a release:
     * Android installs none over a build signed with another key. On the main
     * thread.
     */
    void check() {
        long since = System.currentTimeMillis() - prefs.getLong(ASKED, 0);
        // A clock set back leaves the last time in the future: ask again.
        if (busy || (since >= 0 && since < DAY_MS) || !isRelease()) return;
        busy = true;
        new Thread(() -> {
            try {
                String newer = newerVersion(newestRelease(), ownVersion());
                activity.runOnUiThread(() -> tell(newer));
            } catch (IOException | PackageManager.NameNotFoundException e) {
                Log.i("Moose", "couldn't ask for the newest release", e);
                activity.runOnUiThread(() -> busy = false);
            }
        }, "updates").start();
    }

    /** Where RELEASES leads, or null. Asked without naming the app's version or the phone. */
    private static String newestRelease() throws IOException {
        // Capacitor's cookie plugin is off (capacitor.config.json), which
        // would keep the cookies GitHub sends and give them back each day.
        HttpURLConnection connection = (HttpURLConnection) new URL(RELEASES).openConnection();
        try {
            connection.setRequestMethod("HEAD");
            connection.setInstanceFollowRedirects(false);
            connection.setConnectTimeout(TIMEOUT_MS);
            connection.setReadTimeout(TIMEOUT_MS);
            connection.setRequestProperty("User-Agent", "Moose");
            int status = connection.getResponseCode();
            if (status / 100 != 3) throw new IOException("the releases page answered " + status);
            return connection.getHeaderField("Location");
        } finally {
            connection.disconnect();
        }
    }

    /** Whether this app is signed with the key releases are (android/release-certificate). */
    @SuppressWarnings("deprecation") // What replaces it came with Android 9.
    private boolean isRelease() {
        try {
            PackageInfo own = activity.getPackageManager().getPackageInfo(activity.getPackageName(), PackageManager.GET_SIGNATURES);
            StringBuilder found = new StringBuilder();
            for (byte b : MessageDigest.getInstance("SHA-256").digest(own.signatures[0].toByteArray())) {
                found.append(found.length() == 0 ? "" : ":").append(String.format("%02X", b));
            }
            return BuildConfig.RELEASE_CERTIFICATE.contentEquals(found);
        } catch (PackageManager.NameNotFoundException | NoSuchAlgorithmException e) {
            Log.w("Moose", "couldn't tell which key signed this app", e);
            return false;
        }
    }

    private String ownVersion() throws PackageManager.NameNotFoundException {
        return activity.getPackageManager().getPackageInfo(activity.getPackageName(), 0).versionName;
    }

    /**
     * Offers the page to get `version` from, unless it is null or the person
     * was told of it before. Android closes the notice unseen when it makes
     * the screen anew, so the day starts only once the notice is dismissed.
     */
    private void tell(String version) {
        if (version == null || version.equals(prefs.getString(TOLD, null))) {
            busy = false;
            prefs.edit().putLong(ASKED, System.currentTimeMillis()).apply();
            return;
        }
        if (activity.isFinishing() || activity.isDestroyed()) return;
        new AlertDialog.Builder(activity)
                .setTitle("Moose " + version + " is available")
                .setMessage("The download page opens in your browser. Install the new version over this one: your account stays on the phone.")
                .setPositiveButton("Open the download page", (dialog, which) ->
                        AppWebViewClient.openOutside(activity, Uri.parse(RELEASES)))
                .setNegativeButton("Dismiss", null)
                .setOnDismissListener((dialog) -> {
                    busy = false;
                    prefs.edit().putString(TOLD, version).putLong(ASKED, System.currentTimeMillis()).apply();
                })
                .show();
    }
}
