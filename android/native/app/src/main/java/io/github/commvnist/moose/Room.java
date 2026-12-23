package io.github.commvnist.moose;

import android.content.Context;
import android.os.StatFs;
import java.io.File;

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
    /** Nor stays in the background with less than this, and warns from here on: a phone's video camera writes about 400 MB a minute. */
    static final long WARN = 500 * MB;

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
        return new Room(disk.getAvailableBytes(), disk.getTotalBytes(), size(new File(data, "app_webview")));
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

    /**
     * Whether it might with `margin` less room, and somewhat more stored than
     * was counted. Far below the limit little is stored for what is missing,
     * and the WebView leaves it.
     */
    boolean within(long margin) {
        return free < limit() + margin && used + used / 4 + 20 * MB >= (limit() - free) / LEAST_PART;
    }

    /** What to free to be `margin` above the limit. */
    long toFree(long margin) {
        return Math.max(0, limit() + margin - free);
    }

    /** `bytes` as Android's settings count them, rounded up: "420 MB", "1.3 GB". */
    static String amount(long bytes) {
        long tens = Math.max(1, (bytes + 10 * MB - 1) / (10 * MB));
        if (tens < 100) return tens * 10 + " MB";
        long tenths = (bytes + 100 * MB - 1) / (100 * MB);
        return tenths / 10 + (tenths % 10 == 0 ? "" : "." + tenths % 10) + " GB";
    }
}
