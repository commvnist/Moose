package io.github.commvnist.moose;

import android.content.Context;
import android.os.StatFs;
import android.os.storage.StorageManager;
import android.util.Log;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;

/**
 * How much room the disk has, against the rule by which the WebView deletes
 * what its pages stored. Below a limit it deletes the storage of whole sites,
 * the app's page among them, though the page is open.
 *
 * The rule is Chromium's, in storage/browser/quota: quota_settings.cc (the
 * limit: kShouldRemainAvailableBytes and kShouldRemainAvailableRatio) and
 * quota_temporary_storage_evictor.cc (the half:
 * kDiskSpaceShortageAllowanceRatio), the same from version 91 to 156. It is
 * looked at when the storage is first used, or 5 minutes later from version
 * 132 on, then every 30 minutes, and when the disk is full. The test
 * RoomOnPhoneTest finds whether a WebView still keeps to it.
 */
final class Room {
    static final long MB = 1_000_000;

    /** What the WebView wants free: this much, or a tenth of a smaller disk. */
    static final long WANTED = 2048L << 20;
    static final int WANTED_PART = 10;
    /** It deletes nothing where the storage is less than this part of what is missing. */
    static final int LEAST_PART = 2;

    /** The app doesn't run with less room than this above the limit. */
    static final long STOP = 100 * MB;
    /** Stopped, it runs again only with this much: it takes some room itself, and would stop at once. */
    static final long GO = STOP + 200 * MB;
    /** While a file is picked: more than a video recorded for it takes between two looks. */
    static final long PICK = 1000 * MB;
    /** It warns from here on: a phone's video camera writes about 400 MB a minute. */
    static final long WARN = 500 * MB;
    /**
     * With less than this it doesn't stay in the background, whatever it
     * stores: Android stops a process there where it stands, and once it goes
     * on, the WebView's look comes before the app's own.
     */
    static final long LEAVE = 4000 * MB;

    final long free;
    final long total;
    /** What the WebView stores for the app. */
    final long used;

    Room(long free, long total, long used) {
        this.free = free;
        this.total = total;
        this.used = used;
    }

    static Room now(Context context) {
        File data = context.getDataDir();
        StatFs disk = new StatFs(data.getPath());
        Room room = new Room(disk.getAvailableBytes(), disk.getTotalBytes(), 0);
        if (!room.near(WARN)) return room;
        return new Room(room.free, room.total, size(new File(data, "app_webview")));
    }

    /** The bytes of the files in `at`; one that goes meanwhile counts as none. */
    static long size(File at) {
        File[] inside = at.listFiles();
        if (inside == null) return at.length();
        long all = 0;
        for (File file : inside) all += size(file);
        return all;
    }

    long limit() {
        return Math.min(WANTED, total / WANTED_PART);
    }

    /** Whether the WebView would delete the storage now, by its rule alone. */
    boolean deletes() {
        return free < limit() && used >= (limit() - free) / LEAST_PART;
    }

    /** Whether there is less than `margin` above the limit, whatever is stored. */
    boolean near(long margin) {
        return free < limit() + margin;
    }

    /**
     * Whether it might with `margin` less room, and more stored than was
     * counted: somewhat for STOP, and further the wider the margin, so that
     * the app warns before it stops here too. Far below the limit little is
     * stored for what is missing, and the WebView leaves it.
     */
    boolean within(long margin) {
        long more = used / 4 + 20 * MB + (margin - STOP) / 4;
        return near(margin) && used + more >= (limit() - free) / LEAST_PART;
    }

    /** Warned of now, the next warning comes with less than this. */
    long warnAgainBelow() {
        return free - Math.max(50 * MB, (free - limit() - STOP) / 2);
    }

    /** What to free to be `margin` above the limit. */
    long toFree(long margin) {
        return Math.max(0, limit() + margin - free);
    }

    /**
     * Has Android clear what other apps keep only as a cache, which they can
     * fetch again, if that alone leaves `margin` above the limit. Takes
     * seconds: not for the main thread. Android asks for a minute between two.
     */
    void clearCaches(Context context, long margin) {
        StorageManager storage = context.getSystemService(StorageManager.class);
        try {
            if (storage.getAllocatableBytes(StorageManager.UUID_DEFAULT) < limit() + margin) return;
            storage.allocateBytes(StorageManager.UUID_DEFAULT, limit() + margin);
        } catch (IOException | RuntimeException e) {
            Log.w("Moose", "no caches cleared", e);
        }
    }

    /** Whether what the app stored is still there, as far as its size tells. */
    enum Kept { YES, NO, UNKNOWN }

    static Kept kept(long now, long last) {
        if (last >= MB && now < last / 4) return Kept.NO;
        return last > 0 && now >= last / 4 * 3 ? Kept.YES : Kept.UNKNOWN;
    }

    static Kept kept(Context context) {
        return kept(size(databases(context)), last(context));
    }

    /** Remembers for `kept` how much the app stores now. */
    static void remember(Context context) {
        long now = size(databases(context));
        // Below the limit less can mean that the WebView deleted it.
        if (now(context).near(0) && kept(now, last(context)) == Kept.NO) return;
        File next = new File(context.getFilesDir(), "stored.new");
        try {
            Files.write(next.toPath(), Long.toString(now).getBytes(StandardCharsets.UTF_8));
            Files.move(next.toPath(), lastAt(context).toPath(), StandardCopyOption.REPLACE_EXISTING);
        } catch (IOException e) {
            Log.w("Moose", "how much is stored wasn't noted", e);
        }
    }

    private static long last(Context context) {
        try {
            return Long.parseLong(new String(Files.readAllBytes(lastAt(context).toPath()), StandardCharsets.UTF_8));
        } catch (IOException | NumberFormatException e) {
            return 0;
        }
    }

    /** A file, as both of the app's processes read it. */
    private static File lastAt(Context context) {
        return new File(context.getFilesDir(), "stored");
    }

    private static File databases(Context context) {
        return new File(context.getDataDir(), "app_webview/Default/IndexedDB");
    }

    /** `bytes` as Android's settings count them, rounded up: "420 MB", "1.3 GB". */
    static String amount(long bytes) {
        long tens = Math.max(1, (bytes + 10 * MB - 1) / (10 * MB));
        if (tens < 100) return tens * 10 + " MB";
        long tenths = (bytes + 100 * MB - 1) / (100 * MB);
        return tenths / 10 + (tenths % 10 == 0 ? "" : "." + tenths % 10) + " GB";
    }

    /** Whether the page's process ended a moment before too, so that starting the app again wouldn't help. */
    static boolean againSoon(long before, long now) {
        return now >= before && now - before < 60_000;
    }
}
