package io.github.commvnist.moose;

import android.app.AlarmManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.Log;
import androidx.core.app.NotificationCompat;
import androidx.core.app.ServiceCompat;
import java.io.IOException;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.ThreadLocalRandom;

/**
 * Keeps the app's own line open to each server that turned notifications on
 * this way (PushLine), also while the app is closed. In the process without a
 * WebView, like PushReceiver. Android asks for a notification that stays while
 * this runs; the person can hide it.
 */
public final class LineService extends Service {
    private static final String CHANNEL = "line";
    private static final int ID = 20;
    /** How often the lines are looked at while the phone sleeps, about: Android puts it off as it likes. */
    private static final long LOOK_MS = AlarmManager.INTERVAL_FIFTEEN_MINUTES;
    /** The longest the phone is kept awake for one thing. */
    private static final long BUSY_MS = 30_000;

    /** The one there is; on the main thread. */
    private static LineService runs;

    private record Running(PushLine line, Thread thread) {}

    /** By token; on the main thread. */
    private final Map<String, Running> lines = new HashMap<>();
    private PushBook book;
    private ConnectivityManager.NetworkCallback watch;
    /** The one the lines were last opened over. */
    private Network network;
    /** Whether Android was shown the notification it wants of a service that was started this way: ended before, it ends the process. */
    private boolean shown;
    private int lastStart;

    /** Has the lines be as the book says now, once that changed. */
    static void changed(Context context) {
        if (wanted(context)) start(context);
        // Only the service itself knows when it may end.
        else context.sendBroadcast(new Intent(context, Look.class));
    }

    /**
     * Opens the lines there are to be. Where Android doesn't let it start, as
     * the app has long been out of sight, the person is told.
     */
    static void start(Context context) {
        if (!wanted(context)) return;
        try {
            context.startForegroundService(new Intent(context, LineService.class));
        } catch (IllegalStateException | SecurityException e) {
            // From Android 12 on: ForegroundServiceStartNotAllowedException.
            Log.w("Moose", "the line for notifications isn't kept open: " + e.getClass().getSimpleName());
            sayStopped(context);
        }
    }

    private static boolean wanted(Context context) {
        // What nobody would see is not worth a line.
        return context.getSystemService(NotificationManager.class).areNotificationsEnabled() && !PushReceiver.book(context).listening().isEmpty();
    }

    private static void sayStopped(Context context) {
        Notices notices = new Notices(context);
        for (PushBook.Entry entry : PushReceiver.book(context).listening()) notices.show(new Pushes.Notice(Pushes.What.STOPPED, entry.origin(), null));
    }

    @Override
    public void onCreate() {
        runs = this;
        book = PushReceiver.book(this);
        watch = new ConnectivityManager.NetworkCallback() {
            @Override
            public void onAvailable(Network now) {
                getMainExecutor().execute(() -> {
                    // Said once at first, too. One that was lost meanwhile isn't
                    // this one: what went over it is of no use either.
                    if (network != null && !now.equals(network)) lines.values().forEach(each -> each.line().anew());
                    else lines.values().forEach(each -> each.line().look());
                    network = now;
                });
            }
        };
        getSystemService(ConnectivityManager.class).registerDefaultNetworkCallback(watch);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        try {
            ServiceCompat.startForeground(this, ID, notification(), Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE ? ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING : 0);
        } catch (IllegalStateException | SecurityException e) {
            Log.w("Moose", "the line for notifications isn't kept open: " + e.getClass().getSimpleName());
            sayStopped(this);
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        shown = true;
        lastStart = startId;
        if (!settle()) return START_NOT_STICKY;
        lookLater();
        return START_STICKY;
    }

    /** Whether it goes on, with its lines as they are to be now. */
    private boolean settle() {
        follow();
        if (!lines.isEmpty()) return true;
        // Not where it was started once more meanwhile: that start is still to be answered.
        if (shown) stopSelf(lastStart);
        return false;
    }

    /** Opens and ends lines, as the book has them now. */
    private void follow() {
        Map<String, PushBook.Entry> wanted = new HashMap<>();
        if (wanted(this)) for (PushBook.Entry entry : book.listening()) wanted.put(entry.token(), entry);
        lines.entrySet().removeIf(each -> {
            boolean over = !wanted.containsKey(each.getKey()) || !each.getValue().thread().isAlive();
            if (over) each.getValue().line().stop();
            return over;
        });
        lines.values().forEach(each -> each.line().look());
        for (PushBook.Entry entry : wanted.values()) {
            if (lines.containsKey(entry.token())) continue;
            PushLine line = new PushLine(entry.origin(), entry.token(), new Phone(entry.token()));
            Thread thread = new Thread(line, "line");
            lines.put(entry.token(), new Running(line, thread));
            thread.start();
        }
    }

    private void lookLater() {
        PendingIntent look = PendingIntent.getBroadcast(this, 0, new Intent(this, Look.class), PendingIntent.FLAG_IMMUTABLE);
        getSystemService(AlarmManager.class).setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + LOOK_MS, look);
    }

    private Notification notification() {
        NotificationChannel channel = new NotificationChannel(CHANNEL, getString(R.string.line_channel), NotificationManager.IMPORTANCE_LOW);
        channel.setShowBadge(false);
        channel.setLockscreenVisibility(Notification.VISIBILITY_SECRET);
        getSystemService(NotificationManager.class).createNotificationChannel(channel);
        Intent hide = new Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, getPackageName())
                .putExtra(Settings.EXTRA_CHANNEL_ID, CHANNEL)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        String why = getString(R.string.line_hide);
        return new NotificationCompat.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_notice)
                .setContentTitle(getString(R.string.line_title))
                .setContentText(why)
                .setStyle(new NotificationCompat.BigTextStyle().bigText(why))
                .setContentIntent(PendingIntent.getActivity(this, 0, hide, PendingIntent.FLAG_IMMUTABLE))
                .setCategory(NotificationCompat.CATEGORY_SERVICE)
                .setVisibility(NotificationCompat.VISIBILITY_SECRET)
                .setShowWhen(false)
                .setOngoing(true)
                .build();
    }

    @Override
    public void onDestroy() {
        runs = null;
        getSystemService(ConnectivityManager.class).unregisterNetworkCallback(watch);
        lines.values().forEach(each -> each.line().stop());
        lines.clear();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    /** What one line does on this phone, on the line's own thread. */
    private final class Phone implements PushLine.Phone {
        private final String token;
        private final PowerManager.WakeLock awake;

        Phone(String token) {
            this.token = token;
            awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "moose:line");
            awake.setReferenceCounted(false);
        }

        @Override
        public long now() {
            return SystemClock.elapsedRealtime();
        }

        @Override
        public double chance() {
            return ThreadLocalRandom.current().nextDouble();
        }

        @Override
        public void busy(boolean busy) {
            if (busy) awake.acquire(BUSY_MS);
            else awake.release();
        }

        @Override
        public void push(byte[] body) {
            hear(new Pushes.Sent(Pushes.MESSAGE, token, getPackageName(), null, body, null));
        }

        @Override
        public void ended() {
            hear(new Pushes.Sent(Pushes.UNREGISTERED, token, getPackageName(), null, null, null));
            getMainExecutor().execute(() -> {
                if (runs == LineService.this) settle();
            });
        }

        private void hear(Pushes.Sent sent) {
            try {
                PushReceiver.show(LineService.this, book, Pushes.received(book, sent, System.currentTimeMillis()));
            } catch (IOException | RuntimeException e) {
                Log.w("Moose", "a push wasn't taken: " + e.getClass().getSimpleName());
            }
        }

        @Override
        public String door() {
            PushBook.Entry entry = book.find(token);
            return entry == null ? null : entry.door();
        }

        @Override
        public HttpURLConnection open(URL url, int readMs) throws IOException {
            HttpURLConnection connection = (HttpURLConnection) url.openConnection();
            connection.setReadTimeout(readMs);
            return connection;
        }

        @Override
        public boolean network() {
            return getSystemService(ConnectivityManager.class).getActiveNetwork() != null;
        }

        @Override
        public void silent() {
            PushBook.Entry entry = book.find(token);
            if (entry != null) new Notices(LineService.this).show(new Pushes.Notice(Pushes.What.STOPPED, entry.origin(), null));
        }
    }

    /** Looks at the lines now and then: an alarm runs also while the phone sleeps, a thread's waiting doesn't. */
    public static final class Look extends BroadcastReceiver {
        @Override
        public void onReceive(Context context, Intent intent) {
            LineService service = runs;
            if (service == null) {
                start(context);
                return;
            }
            if (service.settle()) service.lookLater();
        }
    }

    /** The phone started again, or the app was updated. */
    public static final class Boot extends BroadcastReceiver {
        @Override
        public void onReceive(Context context, Intent intent) {
            String action = intent.getAction();
            if (Intent.ACTION_BOOT_COMPLETED.equals(action) || Intent.ACTION_MY_PACKAGE_REPLACED.equals(action)) {
                if (wanted(context)) start(context);
            }
        }
    }
}
