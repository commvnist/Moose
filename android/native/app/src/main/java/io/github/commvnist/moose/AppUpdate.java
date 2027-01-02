package io.github.commvnist.moose;

import android.app.ActivityManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.os.Build;
import android.util.Log;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.List;
import java.util.function.BooleanSupplier;

/**
 * Finds, fetches and installs the app's own updates, in the process without a
 * WebView. Releases says which; this asks the project's page and Android.
 * Only for the app as released: Android installs none over a build signed
 * with another key.
 */
final class AppUpdate {
    private static final String FILE = "moose-android.apk";
    private static final String DOWNLOAD = "https://github.com/commvnist/Moose/releases/download/v";
    private static final int TIMEOUT_MS = 30_000;
    private static final int LARGEST_TEXT = 1_000_000;
    private static final int LARGEST = 200_000_000;
    /** What is to stay free on the phone besides. */
    private static final long SPARE = 20_000_000;
    /** The person may be in another app for something the page waits for (RoomWatch): so long at most. */
    private static final long HELD_MS = 3600_000;

    /** One thing at a time. */
    static final Object LOCK = new Object();

    private final Context context;
    private final File folder;

    AppUpdate(Context context) {
        this.context = context.getApplicationContext();
        folder = folder(context);
    }

    private static File folder(Context context) {
        return new File(context.getNoBackupFilesDir(), "updates");
    }

    UpdateNotes notes() {
        return UpdateNotes.read(new File(folder, "notes"));
    }

    String current() {
        return own().versionName;
    }

    private PackageInfo own() {
        try {
            return context.getPackageManager().getPackageInfo(context.getPackageName(), 0);
        } catch (PackageManager.NameNotFoundException e) {
            throw new IllegalStateException(e);
        }
    }

    /** Looks for newer releases. Throws where the page doesn't answer. Under LOCK. */
    UpdateNotes look() throws IOException {
        String newest = Updates.versionAt(Updates.newestRelease());
        if (newest == null) throw new IOException("the releases page names no version");
        UpdateNotes notes = notes();
        long now = System.currentTimeMillis();
        notes.look(now, current(), newest, AppUpdate::about);
        notes.looked = now;
        notes.tidy(current());
        notes.write();
        if (notes.ready == null) apk().delete();
        return notes;
    }

    private static Releases.Said about(String version) {
        try {
            byte[] sums = text(version, "SHA256SUMS");
            byte[] about = sums == null ? null : text(version, "RELEASE");
            if (about == null) return Releases.Said.GONE;
            List<byte[]> signatures = new ArrayList<>();
            for (String name : Releases.signatureFiles(BuildConfig.RELEASE_SIGNERS)) {
                byte[] signature = text(version, name);
                if (signature == null) return Releases.Said.GONE;
                signatures.add(signature);
            }
            return Releases.read(version, sums, signatures, about, text(version, ReleaseHistory.LIST), FILE, BuildConfig.RELEASE_SIGNERS);
        } catch (IOException e) {
            Log.i("Moose", "no answer about version " + version, e);
            return null;
        }
    }

    /** Null where there is no such file. */
    private static byte[] text(String version, String name) throws IOException {
        HttpURLConnection connection = open(version, name);
        try {
            int status = connection.getResponseCode();
            if (status == 404 || status == 410) return null;
            if (status != 200) throw new IOException(name + " answered " + status);
            try (InputStream in = connection.getInputStream()) {
                return read(in, LARGEST_TEXT);
            }
        } finally {
            connection.disconnect();
        }
    }

    /** Redirects are followed, as GitHub keeps files elsewhere; never to an address without HTTPS. */
    private static HttpURLConnection open(String version, String name) throws IOException {
        HttpURLConnection connection = (HttpURLConnection) new URL(DOWNLOAD + version + "/" + name).openConnection();
        connection.setConnectTimeout(TIMEOUT_MS);
        connection.setReadTimeout(TIMEOUT_MS);
        connection.setUseCaches(false);
        connection.setRequestProperty("User-Agent", "Moose");
        connection.setRequestProperty("Accept-Encoding", "identity");
        return connection;
    }

    private static byte[] read(InputStream in, int most) throws IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        copy(in, bytes, most);
        return bytes.toByteArray();
    }

    private static void copy(InputStream in, OutputStream out, long most) throws IOException {
        byte[] part = new byte[64 * 1024];
        long size = 0;
        for (int n; (n = in.read(part)) >= 0; ) {
            size += n;
            if (size > most) throw new IOException("too large");
            out.write(part, 0, n);
        }
    }

    private File apk() {
        return new File(folder, FILE);
    }

    /**
     * Fetches the file of `one` and looks at it: it must be the one listed,
     * and this very app, of that version, newer, and signed by the release's
     * certificate alone. Under LOCK.
     */
    void fetch(Releases.Waiting one) throws IOException, UpdateFailure {
        UpdateNotes notes = notes();
        if (one.version().equals(notes.ready) && one.sums().equals(notes.readySums) && apk().isFile()) return;
        Releases.Said said = about(one.version());
        if (said == null) throw new IOException("no answer");
        if (!one.sums().equals(said.sums()) || said.hash() == null) throw new UpdateFailure(UpdateFailure.Why.CHANGED);
        notes.ready = null;
        File file = apk();
        HttpURLConnection connection = open(one.version(), FILE);
        try {
            if (connection.getResponseCode() != 200) throw new IOException("answered " + connection.getResponseCode());
            file.delete();
            if (full(connection.getContentLengthLong())) throw new UpdateFailure(UpdateFailure.Why.FULL);
            try (InputStream in = connection.getInputStream(); FileOutputStream out = new FileOutputStream(file)) {
                copy(in, out, LARGEST);
                out.getFD().sync();
            }
            if (!said.hash().equals(hashOf(file))) throw new UpdateFailure(UpdateFailure.Why.CHANGED);
            check(file, one.version());
        } catch (IOException e) {
            boolean full = full(0);
            file.delete();
            if (full) throw new UpdateFailure(UpdateFailure.Why.FULL);
            throw e;
        } catch (UpdateFailure e) {
            file.delete();
            throw e;
        } finally {
            connection.disconnect();
        }
        notes.ready = one.version();
        notes.readySums = one.sums();
        notes.write();
    }

    /** Whether the phone has no room for `size` more. */
    private boolean full(long size) {
        return folder.getUsableSpace() < Math.max(size, 0) + SPARE;
    }

    private static String hashOf(File file) throws IOException {
        try (InputStream in = new FileInputStream(file)) {
            MessageDigest hash = MessageDigest.getInstance("SHA-256");
            byte[] part = new byte[64 * 1024];
            for (int n; (n = in.read(part)) >= 0; ) hash.update(part, 0, n);
            return Releases.hex(hash.digest());
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException(e);
        }
    }

    @SuppressWarnings("deprecation") // What replaces them came with Android 9.
    private void check(File file, String version) throws UpdateFailure {
        PackageInfo its = context.getPackageManager().getPackageArchiveInfo(file.getPath(), PackageManager.GET_SIGNATURES);
        if (its == null || its.signatures == null || its.signatures.length != 1) throw new UpdateFailure(UpdateFailure.Why.CHANGED);
        if (!isUpdate(its.packageName, its.versionName, its.versionCode, Updates.certificate(its.signatures[0]), context.getPackageName(), version, own().versionCode)) {
            throw new UpdateFailure(UpdateFailure.Why.CHANGED);
        }
    }

    static boolean isUpdate(String name, String version, int code, String certificate, String ownName, String offered, int ownCode) {
        return ownName.equals(name) && offered.equals(version) && code > ownCode && BuildConfig.RELEASE_CERTIFICATE.equals(certificate);
    }

    /** Whether Android lets the app install its own updates without a question of its own. */
    boolean silent() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && allowed();
    }

    /** Whether the person let this app install apps, which Android asks for once. */
    boolean allowed() {
        return context.getPackageManager().canRequestPackageInstalls();
    }

    /**
     * Whether an update now would end nothing the person is at: the app isn't
     * before them, in no call, and waits for no file picked in another app.
     */
    boolean outOfSight() {
        File held = new File(folder, "held");
        long since = System.currentTimeMillis() - held.lastModified();
        if (held.exists() && since >= 0 && since < HELD_MS) return false;
        for (ActivityManager.RunningAppProcessInfo each : context.getSystemService(ActivityManager.class).getRunningAppProcesses()) {
            if (each.processName.equals(context.getPackageName()) && each.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_VISIBLE) return false;
        }
        return true;
    }

    /** From the app's own process: whether what the page waits for holds an update back (RoomWatch). */
    static void hold(Context context, boolean held) {
        File file = new File(folder(context), "held");
        if (!held) {
            file.delete();
            return;
        }
        File folder = file.getParentFile();
        if (!folder.isDirectory()) folder.mkdirs();
        try (FileOutputStream out = new FileOutputStream(file)) {
            out.write(1);
        } catch (IOException e) {
            Log.w("Moose", "couldn't hold updates back", e);
        }
    }

    /**
     * Hands the version that is ready to Android, which checks it all once
     * more; UpdateReceiver hears how it went. Under LOCK.
     */
    void install() throws IOException, UpdateFailure {
        UpdateNotes notes = notes();
        File file = apk();
        if (notes.ready == null || !file.isFile()) throw new IOException("nothing is ready");
        check(file, notes.ready);
        install(() -> hand(file, notes.ready), () -> full(file.length()));
    }

    interface Hands {
        void over() throws IOException;
    }

    /** Whatever Android throws here is a reason, and never the end of this process, which also brings the notifications. */
    static void install(Hands hands, BooleanSupplier full) throws UpdateFailure {
        try {
            hands.over();
        } catch (SecurityException e) {
            throw new UpdateFailure(UpdateFailure.Why.BLOCKED, e);
        } catch (IOException | RuntimeException e) {
            throw new UpdateFailure(full.getAsBoolean() ? UpdateFailure.Why.FULL : UpdateFailure.Why.OTHER, e);
        }
    }

    private void hand(File file, String version) throws IOException {
        PackageInstaller installer = context.getPackageManager().getPackageInstaller();
        // One that was left half-way.
        for (PackageInstaller.SessionInfo old : installer.getMySessions()) installer.abandonSession(old.getSessionId());
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(context.getPackageName());
        params.setSize(file.length());
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED);
        int id = installer.createSession(params);
        try (PackageInstaller.Session session = installer.openSession(id)) {
            try (InputStream in = new FileInputStream(file); OutputStream out = session.openWrite("moose", 0, file.length())) {
                copy(in, out, LARGEST);
                session.fsync(out);
            }
            Intent heard = new Intent(context, UpdateReceiver.class).putExtra(UpdateReceiver.VERSION, version);
            // Android adds what it has to say.
            int flags = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ? PendingIntent.FLAG_MUTABLE : 0);
            session.commit(PendingIntent.getBroadcast(context, id, heard, flags).getIntentSender());
        } catch (IOException | RuntimeException e) {
            installer.abandonSession(id);
            throw e;
        }
    }
}
