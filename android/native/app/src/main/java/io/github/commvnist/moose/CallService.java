package io.github.commvnist.moose;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.util.Log;
import androidx.core.app.NotificationCompat;
import androidx.core.app.ServiceCompat;

/**
 * Runs while this phone is in a call (InCall): with it Android neither stops
 * the app out of sight nor takes the microphone from it. The notification it
 * needs says nothing of the call but that there is one, as a locked screen
 * shows it too.
 */
public final class CallService extends Service {
    private static final String LEAVE = "io.github.commvnist.moose.LEAVE";
    private static final String CHANNEL = "calls";
    private static final int ID = 1;
    private static final String ENDED_CHANNEL = "room";
    private static final int ENDED_ID = 2;

    /** Whether Android keeps the app running for a call. */
    private static volatile boolean runs;

    private PowerManager.WakeLock awake;

    static boolean runs() {
        return runs;
    }

    static void stop(Context context) {
        runs = false;
        context.stopService(new Intent(context, CallService.class));
    }

    /** Tells the person that the call ended for want of room, as the app ends out of sight. */
    static void sayEnded(Context context) {
        NotificationManager notices = context.getSystemService(NotificationManager.class);
        notices.createNotificationChannel(new NotificationChannel(ENDED_CHANNEL, context.getString(R.string.call_ended_channel), NotificationManager.IMPORTANCE_DEFAULT));
        String why = context.getString(R.string.call_ended_why);
        notices.notify(ENDED_ID, new NotificationCompat.Builder(context, ENDED_CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_warning)
                .setContentTitle(context.getString(R.string.call_ended))
                .setContentText(why)
                .setStyle(new NotificationCompat.BigTextStyle().bigText(why))
                .setContentIntent(openApp(context))
                .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
                .setAutoCancel(true)
                .build());
    }

    private static PendingIntent openApp(Context context) {
        return PendingIntent.getActivity(context, 0,
                new Intent(context, MainActivity.class).setAction(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                PendingIntent.FLAG_IMMUTABLE);
    }

    @Override
    public void onCreate() {
        NotificationChannel channel = new NotificationChannel(CHANNEL, getString(R.string.call_channel), NotificationManager.IMPORTANCE_LOW);
        channel.setShowBadge(false);
        getSystemService(NotificationManager.class).createNotificationChannel(channel);
        awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "moose:call");
        awake.acquire();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && LEAVE.equals(intent.getAction())) {
            if (!InCall.leave()) stopSelf();
            return START_NOT_STICKY;
        }
        getSystemService(NotificationManager.class).cancel(ENDED_ID);
        // Playing alone needs no permission of the person's: they may only listen.
        int plays = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK;
        boolean speaks = checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED;
        runs = (speaks && show(plays | ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)) || show(plays);
        if (!runs) stopSelf();
        return START_NOT_STICKY;
    }

    private boolean show(int types) {
        try {
            ServiceCompat.startForeground(this, ID, notification(), types);
            // Android can also refuse without a word.
            return Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || getForegroundServiceType() != ServiceInfo.FOREGROUND_SERVICE_TYPE_NONE;
        } catch (IllegalStateException | SecurityException e) {
            // Android refuses either to an app out of sight.
            Log.w("Moose", "the call isn't kept in the background", e);
            return false;
        }
    }

    private Notification notification() {
        PendingIntent leave = PendingIntent.getService(this, 0, new Intent(this, CallService.class).setAction(LEAVE), PendingIntent.FLAG_IMMUTABLE);
        return new NotificationCompat.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_phone_call)
                .setContentTitle(getString(R.string.call_title))
                .setContentIntent(openApp(this))
                .addAction(0, getString(R.string.call_leave), leave)
                .setCategory(NotificationCompat.CATEGORY_CALL)
                .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
                .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
                .setOngoing(true)
                .build();
    }

    /** The person closed the app in the list of recent ones. */
    @Override
    public void onTaskRemoved(Intent rootIntent) {
        stopSelf();
    }

    @Override
    public void onDestroy() {
        runs = false;
        awake.release();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
