package io.github.commvnist.moose;

import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Bundle;
import android.os.Process;
import android.provider.Settings;
import android.view.View;
import android.widget.Button;
import android.widget.TextView;
import androidx.activity.EdgeToEdge;
import androidx.appcompat.app.AppCompatActivity;

/**
 * Says that the phone's WebView is too old for the app, and goes on to the
 * app by itself once it isn't. In RoomActivity's process, which has no
 * WebView, and with its layout.
 */
public class WebViewActivity extends AppCompatActivity {
    private static final String STORE = "https://play.google.com/store/apps/details?id=";
    /** What phones without an app for it get it from. */
    private static final String USUAL = "com.google.android.webview";

    /** Ends the process, with this page in its place, unless the WebView is new enough. Before anything of it runs. */
    static void beforeStart(Activity activity, Intent asked) {
        if (WebViewVersion.of(activity).works()) return;
        activity.startActivity(RoomActivity.insteadOf(activity, WebViewActivity.class, asked));
        Process.killProcess(Process.myPid());
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        Themes.beforeStart(this);
        super.onCreate(savedInstanceState);
        EdgeToEdge.enable(this);
        Themes.buttons(getWindow());
        setContentView(R.layout.room);
        RoomActivity.keepClearOfBars(findViewById(R.id.room_page));
        ((TextView) findViewById(R.id.room_next)).setText(R.string.webview_next);
        findViewById(R.id.room_keep).setVisibility(View.GONE);
        Button store = findViewById(R.id.room_make);
        store.setText(R.string.webview_store);
        store.setOnClickListener(v -> {
            String by = WebViewVersion.of(this).by;
            String id = by == null ? USUAL : by;
            RoomActivity.open(this, new Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=" + id)), new Intent(Intent.ACTION_VIEW, Uri.parse(STORE + id)));
        });
        Button settings = findViewById(R.id.room_settings);
        settings.setOnClickListener(v -> {
            String by = WebViewVersion.of(this).by;
            Intent all = new Intent(Settings.ACTION_MANAGE_APPLICATIONS_SETTINGS);
            if (by == null) RoomActivity.open(this, all);
            else RoomActivity.open(this, new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + by)), all);
        });
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
    }

    @Override
    protected void onResume() {
        super.onResume();
        WebViewVersion has = WebViewVersion.of(this);
        if (has.works()) {
            startActivity(RoomActivity.asked(this));
            finish();
            return;
        }
        // Up to Android 9 it is Chrome, as a rule.
        ((TextView) findViewById(R.id.room_title)).setText(has.by == null ? getString(R.string.webview_title_none) : getString(R.string.webview_title, label(has.by)));
        ((Button) findViewById(R.id.room_settings)).setText(has.by == null ? R.string.webview_apps : R.string.webview_settings);
        String why = has.by == null ? getString(R.string.webview_none) : getString(R.string.webview_old, has.number, WebViewVersion.TRIED);
        ((TextView) findViewById(R.id.room_why)).setText(why);
    }

    private String label(String app) {
        try {
            return getPackageManager().getApplicationLabel(getPackageManager().getApplicationInfo(app, 0)).toString();
        } catch (PackageManager.NameNotFoundException e) {
            return getString(R.string.webview_name);
        }
    }
}
