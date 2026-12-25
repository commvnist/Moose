package io.github.commvnist.moose;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.util.Log;
import java.io.IOException;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Tells the person, once each, of a newer version of the app that UpdateJob
 * found, over the app and only as it is opened: for who sees no notifications
 * of it, and to ask whether updates install themselves. The Android twin of
 * desktop/src/update.js; change them together. Of the newest release only a
 * version number is taken, so no server and no release can send a person to
 * an address or a file of its choosing.
 */
final class Updates {
    /**
     * The page of the newest release. GitHub answers it by naming that
     * release's own page, …/releases/tag/v&lt;version&gt;.
     */
    static final String RELEASES = "https://github.com/commvnist/Moose/releases/latest";

    private static final Pattern TAG =
        Pattern.compile("https://github\\.com/commvnist/Moose/releases/tag/v([0-9]{1,6})\\.([0-9]{1,6})\\.([0-9]{1,6})");

    /** The version last told of here. */
    private static final String TOLD = "updateTold";
    private static final int TIMEOUT_MS = 10_000;

    private final Activity activity;
    private final SharedPreferences prefs;
    private boolean asking = false;

    Updates(Activity activity) {
        this.activity = activity;
        prefs = activity.getSharedPreferences("moose", Context.MODE_PRIVATE);
    }

    /** The version `location` (where RELEASES leads) names, or null. */
    static String versionAt(String location) {
        Matcher found = location == null ? null : TAG.matcher(location);
        if (found == null || !found.matches()) return null;
        return Integer.parseInt(found.group(1)) + "." + Integer.parseInt(found.group(2)) + "." + Integer.parseInt(found.group(3));
    }

    /** As the app is opened, on the main thread. */
    void check() {
        UpdateJob.schedule(activity);
        AppUpdate update = new AppUpdate(activity);
        UpdateNotes notes = update.notes();
        notes.tidy(update.current());
        if (asking || notes.waiting.isEmpty()) return;
        String version = notes.waiting.get(0).version();
        // They install themselves: only one that couldn't is worth a word.
        if (Boolean.TRUE.equals(notes.auto) && update.silent() && !version.equals(notes.failed)) return;
        if (version.equals(prefs.getString(TOLD, null))) return;
        asking = true;
        new AlertDialog.Builder(activity)
                .setTitle(activity.getString(R.string.update_available, version))
                .setMessage(R.string.update_ask)
                .setPositiveButton(R.string.update_see, (dialog, which) -> open(activity))
                .setNegativeButton(R.string.home_not_now, null)
                .setOnDismissListener((dialog) -> {
                    asking = false;
                    // Android closes it unseen when it makes the screen anew.
                    if (!activity.isChangingConfigurations() && !activity.isDestroyed()) prefs.edit().putString(TOLD, version).apply();
                })
                .show();
    }

    static void open(Activity activity) {
        activity.startActivity(new Intent(activity, UpdateActivity.class));
    }

    /** Where RELEASES leads, or null. Asked without naming the app's version or the phone. */
    static String newestRelease() throws IOException {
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
    static boolean isRelease(Context context) {
        try {
            PackageInfo own = context.getPackageManager().getPackageInfo(context.getPackageName(), PackageManager.GET_SIGNATURES);
            return BuildConfig.RELEASE_CERTIFICATE.equals(certificate(own.signatures[0]));
        } catch (PackageManager.NameNotFoundException e) {
            Log.w("Moose", "couldn't tell which key signed this app", e);
            return false;
        }
    }

    /** The certificate's SHA-256, as android/release-certificate has it. */
    static String certificate(Signature signer) {
        try {
            StringBuilder found = new StringBuilder();
            for (byte b : MessageDigest.getInstance("SHA-256").digest(signer.toByteArray())) {
                found.append(found.length() == 0 ? "" : ":").append(String.format("%02X", b));
            }
            return found.toString();
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException(e);
        }
    }
}
