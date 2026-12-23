package io.github.commvnist.moose;

import android.app.Activity;
import android.app.ActivityManager;
import android.app.AlarmManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.media.AudioManager;
import android.net.TrafficStats;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.Process;
import android.os.SystemClock;
import android.util.Log;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.WebView;
import android.widget.TextView;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;
import java.util.function.BooleanSupplier;

/**
 * Keeps the WebView from running where it would delete what the app stored
 * (Room.java): the app's process ends before that, as the WebView deletes
 * only while its process runs, and RoomActivity, in a process without one,
 * says how much to free.
 */
final class RoomWatch {
    private static final long EVERY_MS = 10_000;
    /** The page stores a draft within a second of the last key, and at once when it is hidden. */
    private static final long SAVED_MS = 1_500;
    /** Out of sight this long, the app ends if room is near its end: Android 14 stops it where it stands after 10 seconds. */
    private static final long LEAVE_MS = 5_000;
    /** Bytes a second that a file on its way takes at the least, and the open connection alone doesn't. */
    private static final long BUSY = 4_000;
    private static final long CACHES_MS = 10 * 60_000;
    private static final long AWAY_MS = AlarmManager.INTERVAL_FIFTEEN_MINUTES;

    /** Ends the process once no activity is left; the next one takes that back. */
    private static final Handler last = new Handler(Looper.getMainLooper());

    private final Activity activity;
    private final WebView page;
    /** Whether the person is in another app to pick a file for the page. */
    private final BooleanSupplier choosing;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final HandlerThread thread = new HandlerThread("room");
    private final Handler looks;
    private final Runnable nextLook = this::look;
    private volatile boolean shown;
    private boolean ending;
    private long hiddenAt = SystemClock.elapsedRealtime();
    private Network network = new Network();
    private long cleared = -CACHES_MS;
    private View notice;
    /** Warned of again only once this little is left. */
    private long warnBelow = Long.MAX_VALUE;

    /**
     * Ends the process, with RoomActivity in its place, unless there is room.
     * Before anything of the WebView runs. `asked` is what the app is opened
     * with, or null.
     */
    static void beforeStart(Activity activity, Intent asked) {
        last.removeCallbacksAndMessages(null);
        Room room = Room.now(activity);
        if (room.within(Room.STOP)) end(activity, asked, room);
    }

    RoomWatch(Activity activity, WebView page, BooleanSupplier choosing) {
        this.activity = activity;
        this.page = page;
        this.choosing = choosing;
        // Nobody is warned again of what RoomActivity just said.
        if (activity.getIntent().getBooleanExtra(RoomActivity.SAID, false)) warnBelow = Room.now(activity).limit() + Room.STOP + (Room.GO - Room.STOP) / 2;
        thread.start();
        looks = new Handler(thread.getLooper());
        looks.post(nextLook);
    }

    private void look() {
        Room room = Room.now(activity);
        if (room.within(Room.WARN)) {
            Room.remember(activity);
            if (shown && !room.within(Room.STOP) && SystemClock.elapsedRealtime() - cleared >= CACHES_MS) {
                cleared = SystemClock.elapsedRealtime();
                room.clearCaches(activity, Room.WARN);
                room = Room.now(activity);
            }
        }
        Network before = network;
        network = new Network();
        boolean busy = network.busySince(before);
        Room seen = room;
        main.post(() -> saw(seen, busy));
        looks.removeCallbacks(nextLook);
        looks.postDelayed(nextLook, !shown && room.near(Room.LEAVE) ? LEAVE_MS / 2 : EVERY_MS);
    }

    private void saw(Room room, boolean busy) {
        if (ending) return;
        if (!shown && SystemClock.elapsedRealtime() - hiddenAt >= LEAVE_MS && room.near(Room.LEAVE)
                && !busy && !inCall(activity) && !choosing.getAsBoolean()) {
            endProcess(room);
            return;
        }
        if (room.within(Room.STOP)) {
            ending = true;
            // Hidden, the page stores what is written and not sent.
            page.setVisibility(View.INVISIBLE);
            page.onPause();
            main.postDelayed(() -> {
                if (shown) end(activity, null, room);
                else endProcess(room);
            }, SAVED_MS);
        } else if (!room.within(Room.WARN)) {
            warnBelow = Long.MAX_VALUE;
            hideNotice();
        } else if (notice != null || (shown && room.free < warnBelow)) {
            warnBelow = room.free - (room.free - room.limit() - Room.STOP) / 2;
            showNotice(room);
        }
    }

    /** The app is before the person again. */
    void started() {
        shown = true;
        activity.getSystemService(AlarmManager.class).cancel(away(activity));
        looks.removeCallbacksAndMessages(null);
        looks.post(() -> Room.remember(activity));
        looks.post(nextLook);
    }

    /**
     * Out of sight, Android may stop the process where it stands, and it looks
     * at nothing until it goes on. So it ends before that where the room is
     * near its end, and else Away looks, from a process of its own.
     */
    void stopped() {
        shown = false;
        hiddenAt = SystemClock.elapsedRealtime();
        looks.removeCallbacks(nextLook);
        looks.post(() -> Room.remember(activity));
        // The network's use is told from two looks.
        looks.postDelayed(nextLook, LEAVE_MS / 2);
        activity.getSystemService(AlarmManager.class)
                .setInexactRepeating(AlarmManager.ELAPSED_REALTIME, SystemClock.elapsedRealtime() + AWAY_MS, AWAY_MS, away(activity));
    }

    /** Without an activity nothing looks any more: the process ends with the last. */
    void destroyed() {
        thread.quitSafely();
        main.removeCallbacksAndMessages(null);
        if (activity.isChangingConfigurations()) return;
        Context app = activity.getApplicationContext();
        last.postDelayed(() -> endProcess(Room.now(app)), SAVED_MS);
    }

    private void showNotice(Room room) {
        ViewGroup window = activity.findViewById(android.R.id.content);
        if (notice == null) {
            notice = activity.getLayoutInflater().inflate(R.layout.room_notice, window, false);
            int[] own = { notice.getPaddingLeft(), notice.getPaddingTop(), notice.getPaddingRight(), notice.getPaddingBottom() };
            ViewCompat.setOnApplyWindowInsetsListener(notice, (view, insets) -> {
                Insets bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
                view.setPadding(own[0] + bars.left, own[1] + bars.top, own[2] + bars.right, own[3]);
                return insets;
            });
            notice.findViewById(R.id.room_make).setOnClickListener(v -> RoomActivity.makeRoom(activity, Room.WARN));
            notice.findViewById(R.id.room_close).setOnClickListener(v -> hideNotice());
            window.addView(notice);
            ViewCompat.requestApplyInsets(notice);
        }
        String text = activity.getString(R.string.room_warning, Room.amount(room.toFree(Room.WARN)));
        TextView said = notice.findViewById(R.id.room_text);
        if (!text.contentEquals(said.getText())) said.setText(text);
    }

    private void hideNotice() {
        if (notice == null) return;
        ((ViewGroup) notice.getParent()).removeView(notice);
        notice = null;
    }

    private static void end(Activity activity, Intent asked, Room room) {
        activity.startActivity(RoomActivity.insteadOf(activity, asked));
        endProcess(room);
    }

    private static void endProcess(Room room) {
        Log.w("Moose", "ended: " + room.free + " of " + room.total + " bytes free, " + room.used + " stored");
        Process.killProcess(Process.myPid());
    }

    /** A call goes on in the background for as long as it can. */
    private static boolean inCall(Context context) {
        return context.getSystemService(AudioManager.class).getMode() != AudioManager.MODE_NORMAL;
    }

    /** What the app had sent and received, and when. */
    private static final class Network {
        private final long bytes = TrafficStats.getUidTxBytes(Process.myUid()) + TrafficStats.getUidRxBytes(Process.myUid());
        private final long at = SystemClock.elapsedRealtime();

        boolean busySince(Network before) {
            return (bytes - before.bytes) * 1000 > BUSY * (at - before.at);
        }
    }

    private static PendingIntent away(Context context) {
        return PendingIntent.getBroadcast(context, 0, new Intent(context, Away.class), PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    /**
     * Looks now and then while the app is in the background, in RoomActivity's
     * process, and ends the app's where the room is near its end. The page
     * stored its drafts when it was hidden. What it can't store goes with the
     * process: files picked for a message and an edit not yet sent. A call, and a
     * file on its way, it leaves alone.
     */
    public static final class Away extends BroadcastReceiver {
        @Override
        public void onReceive(Context context, Intent intent) {
            ActivityManager.RunningAppProcessInfo app = null;
            for (ActivityManager.RunningAppProcessInfo each : context.getSystemService(ActivityManager.class).getRunningAppProcesses()) {
                if (each.processName.equals(context.getPackageName())) app = each;
            }
            if (app == null) {
                context.getSystemService(AlarmManager.class).cancel(away(context));
                return;
            }
            // Before the person again: it looks itself.
            if (app.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_VISIBLE) return;
            Room room = Room.now(context);
            if (!room.near(Room.LEAVE)) return;
            int pid = app.pid;
            Network before = new Network();
            PendingResult result = goAsync();
            new Handler(Looper.getMainLooper()).postDelayed(() -> {
                boolean busy = inCall(context) || new Network().busySince(before);
                if (!busy || room.within(Room.STOP)) Process.killProcess(pid);
                result.finish();
            }, 2_000);
        }
    }
}
