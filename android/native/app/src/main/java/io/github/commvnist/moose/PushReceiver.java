package io.github.commvnist.moose;

import android.app.ActivityManager;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.os.Binder;
import android.os.Build;
import android.os.IBinder;
import android.util.Log;
import java.io.File;
import java.io.IOException;

/**
 * Takes what the person's distributor sends the app (Pushes) and shows it. In
 * RoomActivity's process, so a push neither starts the WebView nor wakes one
 * that Android stopped, which would look at the room on the phone before the
 * app does (RoomWatch).
 */
public final class PushReceiver extends BroadcastReceiver {
    private static final String ACK = "org.unifiedpush.android.distributor.MESSAGE_ACK";
    /** Tells the app, if it is before the person, that its page has to look at where pushes go. */
    static final String NEWS = "io.github.commvnist.moose.PUSH_NEWS";
    /** Tells it that something came for a page it doesn't show, for the list of servers. */
    static final String ARRIVED = "io.github.commvnist.moose.PUSH_ARRIVED";
    private static final int LONGEST_ID = 100;

    static PushBook book(Context context) {
        return new PushBook(new File(context.getFilesDir(), "push"));
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        PushBook book = book(context);
        Pushes.Outcome outcome;
        String id;
        try {
            // From Android 14 on, where the distributor lets Android say who it is.
            String sender = Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE ? getSentFromPackage() : null;
            id = intent.getStringExtra("id");
            outcome = Pushes.received(book, new Pushes.Sent(intent.getAction(), intent.getStringExtra("token"), sender,
                    intent.getStringExtra("endpoint"), intent.getByteArrayExtra("bytesMessage"), intent.getStringExtra("reason")), System.currentTimeMillis());
        } catch (IOException | RuntimeException e) {
            // Any app may send anything, also what doesn't unpack. Without the
            // error's own words, which may name the token.
            Log.w("Moose", "a push intent wasn't taken: " + e.getClass().getSimpleName());
            return;
        }
        // What comes over the app's own line no other app brings.
        if (outcome.entry() == null || outcome.entry().distributor().equals(context.getPackageName())) {
            Log.w("Moose", "ignored a push intent that isn't from the chosen app");
            return;
        }
        if (id != null && id.length() <= LONGEST_ID) {
            context.sendBroadcast(new Intent(ACK).setPackage(outcome.entry().distributor()).putExtra("token", outcome.entry().token()).putExtra("id", id));
        }
        show(context, book, outcome);
    }

    /** Shows what came of a push, or of its end. */
    static void show(Context context, PushBook book, Pushes.Outcome outcome) {
        if (outcome.news()) context.sendBroadcast(new Intent(NEWS).setPackage(context.getPackageName()));
        // Looked at, the page shows what arrived itself.
        if (outcome.notice() == null || (inFront(context) && outcome.notice().origin().equals(book.front()))) return;
        new Notices(context).show(outcome.notice());
        if (!outcome.notice().isNews()) return;
        try {
            book.arrived(outcome.entry().token());
        } catch (IOException e) {
            Log.w("Moose", "a server's mark for news wasn't kept", e);
            return;
        }
        context.sendBroadcast(new Intent(ARRIVED).setPackage(context.getPackageName()));
    }

    private static boolean inFront(Context context) {
        for (ActivityManager.RunningAppProcessInfo each : context.getSystemService(ActivityManager.class).getRunningAppProcesses()) {
            if (each.processName.equals(context.getPackageName())) return each.importance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND;
        }
        return false;
    }

    /** What a distributor binds to for a moment, so that Android runs the receiver at once. It does nothing. */
    public static final class Raise extends Service {
        @Override
        public IBinder onBind(Intent intent) {
            return new Binder();
        }
    }
}
