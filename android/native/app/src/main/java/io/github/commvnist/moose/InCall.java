package io.github.commvnist.moose;

import android.Manifest;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import android.webkit.JavascriptInterface;
import android.webkit.WebView;
import androidx.activity.OnBackPressedCallback;
import androidx.appcompat.app.AppCompatActivity;

/**
 * Keeps a call going while the person is in another app or the screen is
 * locked, where Android would stop the app within seconds (CallService). The
 * page says how its call stands, as `mooseCall` (web/src/phoneCall.ts); it
 * learns nothing by it.
 */
final class InCall {
    /** What the page is told when the person leaves the call in the notification. */
    private static final String LEAVE = "dispatchEvent(new Event('moosecallleave'))";
    private static final String ASKED = "asked-notifications";

    /** The one whose call the service keeps going. */
    private static InCall current;

    private final AppCompatActivity activity;
    private final WebView view;
    private final Questions questions;
    /** Runs when the call is over. */
    private final Runnable over;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Leave leave;
    private final OnBackPressedCallback back;
    private boolean on;

    /** `end`: ends the app's process, and the call with it. */
    InCall(AppCompatActivity activity, WebView view, Questions questions, Runnable over, Runnable end) {
        this.activity = activity;
        this.view = view;
        this.questions = questions;
        this.over = over;
        leave = new Leave(new Leave.Phone() {
            @Override
            public void tell(Runnable answered) {
                view.evaluateJavascript(LEAVE, said -> answered.run());
            }

            @Override
            public void later(Runnable what, long ms) {
                main.postDelayed(what, ms);
            }

            @Override
            public void forget(Runnable what) {
                main.removeCallbacks(what);
            }

            @Override
            public void reload() {
                view.reload();
            }

            @Override
            public void end() {
                end.run();
            }
        });
        // Up to Android 11, Back would close the app and the call with it.
        back = new OnBackPressedCallback(false) {
            @Override
            public void handleOnBackPressed() {
                activity.moveTaskToBack(true);
            }
        };
        activity.getOnBackPressedDispatcher().addCallback(activity, back);
    }

    /** `how`: "connecting", "connected", or "none" once there is no call. */
    @JavascriptInterface
    public void state(String how) {
        main.post(() -> {
            boolean connected = "connected".equals(how);
            if (!connected && !"connecting".equals(how)) end();
            else if (Routes.isAppPage(view.getUrl())) {
                start();
                if (connected) askForNotice();
            }
        });
    }

    private void start() {
        on = true;
        current = this;
        back.setEnabled(true);
        try {
            activity.startService(new Intent(activity, CallService.class));
        } catch (IllegalStateException e) {
            // Out of sight already: the call lasts as long as Android lets it.
            Log.w("Moose", "the call isn't kept in the background", e);
        }
    }

    /** The app may use the microphone now, so the service may as well. */
    void allowed() {
        if (on) start();
    }

    /** The call ended, or the page or the app that was in it is gone. */
    void end() {
        leave.over();
        if (!on) return;
        on = false;
        if (current == this) current = null;
        back.setEnabled(false);
        CallService.stop(activity);
        over.run();
    }

    /** Leaves the call from the notification; false if there is none. */
    static boolean leave() {
        InCall call = current;
        if (call == null) return false;
        call.leave.ask();
        return true;
    }

    /** From Android 13 on the notification shows only if the person allows it: asked once, in their first call. */
    private void askForNotice() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return;
        if (activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return;
        SharedPreferences kept = activity.getSharedPreferences("moose", Context.MODE_PRIVATE);
        if (kept.getBoolean(ASKED, false)) return;
        questions.ask(new String[] { Manifest.permission.POST_NOTIFICATIONS }, () -> {
            if (questions.shown()) kept.edit().putBoolean(ASKED, true).apply();
            allowed();
        });
    }
}
