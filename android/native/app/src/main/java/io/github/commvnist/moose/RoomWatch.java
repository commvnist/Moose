package io.github.commvnist.moose;

import android.app.Activity;
import android.app.ActivityManager;
import android.app.AlarmManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.media.AudioManager;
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
    private static final long AWAY_MS = AlarmManager.INTERVAL_FIFTEEN_MINUTES;

    private final Activity activity;
    private final WebView page;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final HandlerThread thread = new HandlerThread("room");
    private final Handler looks;
    private boolean shown;
    private boolean ending;
    private View notice;
    /** Warned of again only once this little is left. */
    private long warnBelow = Long.MAX_VALUE;

    /**
     * Ends the process, with RoomActivity in its place, unless there is room.
     * Before anything of the WebView runs.
     */
    static void beforeStart(Activity activity) {
        Room room = Room.now(activity);
        if (room.within(Room.STOP)) end(activity, activity.getIntent(), room);
    }

    RoomWatch(Activity activity, WebView page) {
        this.activity = activity;
        this.page = page;
        thread.start();
        looks = new Handler(thread.getLooper());
        looks.post(this::look);
    }

    private void look() {
        Room room = Room.now(activity);
        main.post(() -> saw(room));
        looks.postDelayed(this::look, EVERY_MS);
    }

    private void saw(Room room) {
        if (ending) return;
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
        looks.post(this::look);
    }

    /**
     * Out of sight, Android may stop the process where it stands, and it looks
     * at nothing until it goes on: Away does, from a process of its own.
     */
    void stopped() {
        shown = false;
        activity.getSystemService(AlarmManager.class)
                .setInexactRepeating(AlarmManager.ELAPSED_REALTIME, SystemClock.elapsedRealtime() + AWAY_MS, AWAY_MS, away(activity));
    }

    void destroyed() {
        thread.quitSafely();
        main.removeCallbacksAndMessages(null);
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
            notice.findViewById(R.id.room_settings).setOnClickListener(v -> RoomActivity.openSettings(activity));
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
        Log.w("Moose", "ended for want of room: " + room.free + " of " + room.total + " bytes free, " + room.used + " stored");
        Process.killProcess(Process.myPid());
    }

    private static PendingIntent away(Context context) {
        return PendingIntent.getBroadcast(context, 0, new Intent(context, Away.class), PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    /**
     * Looks now and then while the app is in the background, in RoomActivity's
     * process, and ends the app's where room gets short. That loses nothing:
     * the page stored its drafts when it was hidden.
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
            // A call goes on for as long as it can.
            boolean call = context.getSystemService(AudioManager.class).getMode() != AudioManager.MODE_NORMAL;
            if (Room.now(context).within(call ? Room.STOP : Room.WARN)) Process.killProcess(app.pid);
        }
    }
}
