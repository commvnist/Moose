package io.github.commvnist.moose;

import android.app.Activity;
import android.app.ActivityManager;
import android.app.AlarmManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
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
 *
 * While the app runs, it looks every 10 seconds, and ends at STOP. Out of
 * sight Android stops the process where it stands, and once it goes on the
 * WebView's look comes first: so there it ends at LEAVE, before Android stops
 * it. `margin` alone says which of the two holds.
 */
final class RoomWatch {
    private static final long EVERY_MS = 10_000;
    /** The page stores a draft within a second of the last key, and at once when it is hidden. */
    private static final long SAVED_MS = 1_500;
    /** Out of sight this long, the app ends if it is short of LEAVE: Android 14 stops it where it stands after 10 seconds. */
    private static final long LEAVE_MS = 5_000;
    private static final long CACHES_MS = 10 * 60_000;
    private static final long AWAY_MS = AlarmManager.INTERVAL_FIFTEEN_MINUTES;
    /** While a file is picked, as a video taken for it may fill the phone, and in a call, which stops it only at STOP. */
    private static final long OFTEN_MS = 60_000;
    /** When the page's process last ended. */
    private static final String PAGE_ENDED = "page-ended";
    /** The margin for Away. */
    private static final String MARGIN = "margin";

    /** Ends the process once no activity is left; the next one takes that back. */
    private static final Handler last = new Handler(Looper.getMainLooper());
    private static int living;

    private final Activity activity;
    private final WebView page;
    /** Whether the person may be in another app for something the page waits for, which gets it only if it is still there: a file, or a password for an account that moves. */
    private final BooleanSupplier choosing;
    /** Whether the app never had a server, so nothing stored to lose. */
    private final BooleanSupplier empty;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final HandlerThread thread = new HandlerThread("room");
    private final Handler looks;
    private final Runnable nextLook = this::look;
    private volatile boolean shown;
    private boolean ending;
    private long hiddenAt = SystemClock.elapsedRealtime();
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
        living++;
        last.removeCallbacksAndMessages(null);
        endWithoutRoom(activity, asked);
    }

    /** The same once more, after anything that may have taken some. */
    static void endWithoutRoom(Activity activity, Intent asked) {
        Room room = Room.now(activity);
        if (room.within(Room.STOP)) end(activity, asked, room);
    }

    RoomWatch(Activity activity, WebView page, BooleanSupplier choosing, BooleanSupplier empty) {
        this.activity = activity;
        this.page = page;
        this.choosing = choosing;
        this.empty = empty;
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
        Room seen = room;
        main.post(() -> saw(seen));
        looks.removeCallbacks(nextLook);
        looks.postDelayed(nextLook, shown || CallService.runs() ? EVERY_MS : LEAVE_MS);
    }

    /**
     * The room the app needs to go on. STOP where it looks for itself: in
     * sight, and in a call that Android keeps running. Else LEAVE, but for a
     * file being picked or an account being moved, which Away watches more closely, and for an app with
     * nothing to lose.
     */
    private long margin() {
        return shown || CallService.runs() || choosing.getAsBoolean() || empty.getAsBoolean() ? Room.STOP : Room.LEAVE;
    }

    private void saw(Room room) {
        if (ending) return;
        long margin = margin();
        if (margin != Room.STOP) {
            if (room.within(margin) && SystemClock.elapsedRealtime() - hiddenAt >= LEAVE_MS) endProcess(room);
            return;
        }
        if (room.within(margin)) {
            ending = true;
            // Hidden, the page stores what is written and not sent.
            page.setVisibility(View.INVISIBLE);
            page.onPause();
            main.postDelayed(() -> {
                if (shown) {
                    end(activity, MainActivity.unfinished(Routes.linkToOpen(page.getUrl())), room);
                    return;
                }
                if (CallService.runs()) CallService.sayEnded(activity, R.string.call_ended_why);
                endProcess(room);
            }, SAVED_MS);
        } else if (!room.within(Room.WARN)) {
            warnBelow = Long.MAX_VALUE;
            hideNotice();
        } else if (notice != null || (shown && room.free < warnBelow)) {
            warnBelow = room.warnAgainBelow();
            showNotice(room);
        }
    }

    /** The app is before the person again. */
    void started() {
        shown = true;
        AppUpdate.hold(activity, false);
        activity.getSystemService(AlarmManager.class).cancel(away(activity));
        looks.removeCallbacksAndMessages(null);
        looks.post(() -> Room.remember(activity));
        looks.post(nextLook);
    }

    /**
     * Out of sight, Android may stop the process where it stands, and it looks
     * at nothing until it goes on. What can happen from then on, Away looks
     * at, from a process of its own.
     */
    void stopped() {
        shown = false;
        left();
        looks.post(() -> Room.remember(activity));
        if (empty.getAsBoolean()) return;
        boolean picks = choosing.getAsBoolean();
        AppUpdate.hold(activity, picks);
        long every = picks || CallService.runs() ? OFTEN_MS : AWAY_MS;
        PendingIntent away = PendingIntent.getBroadcast(activity, 0,
                new Intent(activity, Away.class).putExtra(MARGIN, picks ? Room.PICK : Room.LEAVE), PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        activity.getSystemService(AlarmManager.class).setInexactRepeating(AlarmManager.ELAPSED_REALTIME, SystemClock.elapsedRealtime() + every, every, away);
    }

    /** Ends the process, as its page hangs; before the person it starts again, by way of RoomActivity. */
    void restart() {
        if (ending) return;
        ending = true;
        Room room = Room.now(activity);
        CallService.stop(activity);
        if (shown) end(activity, MainActivity.unfinished(Routes.linkToOpen(page.getUrl())), room);
        else endProcess(room);
    }

    /**
     * The page's own process ended, most often as Android took its memory
     * back: the app starts again, as nothing can be shown in the view any more.
     * False where that was so a moment ago, so that a page that ends at each
     * start doesn't start for ever.
     */
    boolean pageEnded() {
        SharedPreferences kept = activity.getSharedPreferences("moose", Context.MODE_PRIVATE);
        long now = System.currentTimeMillis();
        // Either way the process ends, and the call with it.
        if (!ending && !shown && CallService.runs()) CallService.sayEnded(activity, R.string.call_ended_page);
        if (!ending && Room.againSoon(kept.getLong(PAGE_ENDED, 0), now)) return false;
        // At once: the process ends right after.
        kept.edit().putLong(PAGE_ENDED, now).commit();
        restart();
        return true;
    }

    /** From now on nothing may keep the app running out of sight: a call ended there, say. */
    void left() {
        if (shown) return;
        hiddenAt = SystemClock.elapsedRealtime();
        looks.removeCallbacks(nextLook);
        looks.postDelayed(nextLook, LEAVE_MS);
    }

    /** Without an activity nothing looks any more: the process ends with the last. */
    void destroyed() {
        thread.quitSafely();
        main.removeCallbacksAndMessages(null);
        if (--living > 0 || activity.isChangingConfigurations()) return;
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

    private static PendingIntent away(Context context) {
        return PendingIntent.getBroadcast(context, 0, new Intent(context, Away.class), PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    /**
     * Looks now and then while the app is in the background, in RoomActivity's
     * process, and ends the app's where it is short of the margin it was left
     * with. The page stored its drafts when it was hidden. What it can't store
     * goes with the process: files picked for a message, one on its way, and
     * an edit not yet sent.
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
            // In a call (CallService) it runs and looks itself, unless the phone's maker has it stopped all the same.
            boolean calls = app.importance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE;
            // Before the person again it looks itself.
            if (!calls && app.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_VISIBLE) return;
            if (!Room.now(context).within(calls ? Room.STOP : intent.getLongExtra(MARGIN, Room.LEAVE))) return;
            Process.killProcess(app.pid);
            if (calls) CallService.sayEnded(context, R.string.call_ended_why);
        }
    }
}
