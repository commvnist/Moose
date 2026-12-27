package io.github.commvnist.moose;

import android.app.Activity;
import android.app.AlertDialog;
import android.os.Build;
import android.os.SystemClock;
import android.webkit.WebView;
import android.webkit.WebViewRenderProcess;
import android.webkit.WebViewRenderProcessClient;
import androidx.annotation.RequiresApi;

/**
 * Asks the person about a page that takes nothing they do any more: Android
 * itself asks only about an app that hangs, and to it this one is well.
 */
@RequiresApi(Build.VERSION_CODES.Q)
final class Hung extends WebViewRenderProcessClient {
    /** Asked to wait, it is asked about again no sooner. */
    private static final long AGAIN_MS = 30_000;

    private final Activity activity;
    private final Runnable again;
    private AlertDialog question;
    private long waitUntil;

    /** `again` opens the app anew. */
    Hung(Activity activity, Runnable again) {
        this.activity = activity;
        this.again = again;
    }

    /** Said again every few seconds while it goes on. */
    @Override
    public void onRenderProcessUnresponsive(WebView view, WebViewRenderProcess renderer) {
        if (question != null || SystemClock.elapsedRealtime() < waitUntil || activity.isFinishing() || activity.isDestroyed()) return;
        question = new AlertDialog.Builder(activity)
                .setTitle(R.string.hung_title)
                .setMessage(R.string.hung_why)
                .setPositiveButton(R.string.hung_again, (dialog, which) -> again.run())
                .setNegativeButton(R.string.hung_wait, null)
                .setOnDismissListener(dialog -> {
                    question = null;
                    waitUntil = SystemClock.elapsedRealtime() + AGAIN_MS;
                })
                .show();
    }

    @Override
    public void onRenderProcessResponsive(WebView view, WebViewRenderProcess renderer) {
        close();
        waitUntil = 0;
    }

    void close() {
        if (question != null) question.dismiss();
    }
}
