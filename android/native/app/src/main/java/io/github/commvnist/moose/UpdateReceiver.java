package io.github.commvnist.moose;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.util.Log;
import androidx.core.app.NotificationCompat;
import androidx.core.content.IntentCompat;
import java.io.IOException;

/** How Android's install of an update went, and its question to the person where it has one. */
public final class UpdateReceiver extends BroadcastReceiver {
    static final String VERSION = "version";
    /** PackageInstaller.EXTRA_DEVELOPER_VERIFICATION_FAILURE_REASON, which Android has from 16 on. */
    private static final String DEVELOPER = "android.content.pm.extra.DEVELOPER_VERIFICATION_FAILURE_REASON";
    private static final String CHANNEL = "updates";
    private static final int ID = 30;

    @Override
    public void onReceive(Context context, Intent intent) {
        int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        String version = intent.getStringExtra(VERSION);
        if (status == PackageInstaller.STATUS_SUCCESS || version == null) return;
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent question = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_INTENT, Intent.class);
            if (question != null && !UpdateActivity.ask(question)) tell(context, version, R.string.update_ready, PendingIntent.getActivity(context, 1, question.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
            return;
        }
        // The rest of what Android says names files of its own; the log has it.
        Log.w("Moose", "the update wasn't installed: " + status + " " + intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE));
        UpdateFailure.Why why = intent.hasExtra(DEVELOPER) ? UpdateFailure.Why.UNKNOWN_MAKER : UpdateFailure.Why.of(status);
        PendingResult result = goAsync();
        new Thread(() -> {
            failed(context, version, why);
            result.finish();
        }, "update").start();
    }

    /** Notes it, so that the version isn't tried again by itself, and says it. */
    static void failed(Context context, String version, UpdateFailure.Why why) {
        synchronized (AppUpdate.LOCK) {
            UpdateNotes notes = new AppUpdate(context).notes();
            notes.failed = version;
            notes.why = why.name();
            notes.told = version;
            try {
                notes.write();
            } catch (IOException e) {
                Log.w("Moose", "couldn't note the update that failed", e);
            }
        }
        if (!UpdateActivity.changed() && why != UpdateFailure.Why.ABORTED) tell(context, version, R.string.update_failed, null);
    }

    /** A notification that opens `at`, or the window about updates. */
    static void tell(Context context, String version, int text, PendingIntent at) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(CHANNEL, context.getString(R.string.update_channel), NotificationManager.IMPORTANCE_DEFAULT));
        PendingIntent open = at != null ? at : PendingIntent.getActivity(context, 0, new Intent(context, UpdateActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE);
        Notification notification = new NotificationCompat.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_notice)
                .setContentTitle(context.getString(text, version))
                .setContentText(context.getString(R.string.update_tap))
                .setContentIntent(open)
                .setCategory(NotificationCompat.CATEGORY_STATUS)
                .setOnlyAlertOnce(true)
                .setAutoCancel(true)
                .build();
        manager.notify(ID, notification);
    }

    static void untell(Context context) {
        context.getSystemService(NotificationManager.class).cancel(ID);
    }
}
