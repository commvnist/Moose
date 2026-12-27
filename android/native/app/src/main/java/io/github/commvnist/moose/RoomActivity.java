package io.github.commvnist.moose;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.os.storage.StorageManager;
import android.provider.Settings;
import android.view.View;
import android.widget.TextView;
import androidx.activity.EdgeToEdge;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

/**
 * Says how much room to free before the app runs (RoomWatch), and goes on to
 * it by itself once there is. In a process of its own, which has no WebView.
 */
public class RoomActivity extends AppCompatActivity {
    /** What the app was opened with, to go on with: the intent's action, link and text. */
    private static final String ACTION = "action";
    private static final String LINK = "link";
    private static final String TEXT = "text";
    /** Tells the app that it comes from here. */
    static final String SAID = "io.github.commvnist.moose.ROOM_SAID";
    private static final long EVERY_MS = 2_000;
    private static final long CACHES_MS = 60_000;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable look = this::look;
    private long cleared = -CACHES_MS;

    /** This page in place of the app, which was opened with `asked` (null: by itself). */
    static Intent insteadOf(Activity activity, Intent asked) {
        return insteadOf(activity, RoomActivity.class, asked);
    }

    static Intent insteadOf(Activity activity, Class<? extends Activity> page, Intent asked) {
        Intent intent = new Intent(activity, page);
        if (asked == null) return intent;
        return intent.putExtra(ACTION, asked.getAction()).putExtra(LINK, asked.getDataString()).putExtra(TEXT, asked.getStringExtra(Intent.EXTRA_TEXT));
    }

    /** The app, as it was opened before `page` came in its place. */
    static Intent asked(Activity page) {
        Intent held = page.getIntent();
        Intent asked = new Intent(held.getStringExtra(ACTION), null, page, MainActivity.class);
        if (held.getStringExtra(LINK) != null) asked.setData(Uri.parse(held.getStringExtra(LINK)));
        return asked.putExtra(SAID, true).putExtra(Intent.EXTRA_TEXT, held.getStringExtra(TEXT));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        Themes.beforeStart(this);
        super.onCreate(savedInstanceState);
        EdgeToEdge.enable(this);
        Themes.buttons(getWindow());
        setContentView(R.layout.room);
        keepClearOfBars(findViewById(R.id.room_page));
        findViewById(R.id.room_make).setOnClickListener(v -> makeRoom(this, Room.GO));
        findViewById(R.id.room_settings).setOnClickListener(v -> open(this, storage(), new Intent(Settings.ACTION_SETTINGS)));
    }

    static void keepClearOfBars(View page) {
        ViewCompat.setOnApplyWindowInsetsListener(page, (view, insets) -> {
            Insets bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom);
            return insets;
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
        boolean account = new Servers(this).hold();
        Room.Kept kept = account ? Room.kept(this) : Room.Kept.UNKNOWN;
        int why = kept == Room.Kept.YES ? R.string.room_why : kept == Room.Kept.NO ? R.string.room_why_gone : R.string.room_why_new;
        ((TextView) findViewById(R.id.room_why)).setText(why);
        findViewById(R.id.room_keep).setVisibility(account && kept != Room.Kept.NO ? View.VISIBLE : View.GONE);
        look();
    }

    @Override
    protected void onPause() {
        super.onPause();
        main.removeCallbacks(look);
    }

    private void look() {
        Room room = Room.now(this);
        if (!room.within(Room.GO)) {
            startActivity(asked(this));
            finish();
            return;
        }
        TextView title = findViewById(R.id.room_title);
        String text = getString(R.string.room_title, Room.amount(room.toFree(Room.GO)));
        if (!text.contentEquals(title.getText())) title.setText(text);
        main.postDelayed(look, EVERY_MS);
        if (SystemClock.elapsedRealtime() - cleared < CACHES_MS) return;
        cleared = SystemClock.elapsedRealtime();
        new Thread(() -> room.clearCaches(getApplicationContext(), Room.GO)).start();
    }

    private static Intent storage() {
        return new Intent(Settings.ACTION_INTERNAL_STORAGE_SETTINGS);
    }

    /** Opens Android's own page of what could go, told how much is wanted, else the one on storage. */
    static void makeRoom(Activity activity, long margin) {
        Intent make = new Intent(StorageManager.ACTION_MANAGE_STORAGE).putExtra(StorageManager.EXTRA_REQUESTED_BYTES, Room.now(activity).limit() + margin);
        open(activity, make, storage(), new Intent(Settings.ACTION_SETTINGS));
    }

    /** Opens the first of `pages` that the phone has. */
    static void open(Activity activity, Intent... pages) {
        for (Intent page : pages) {
            try {
                activity.startActivity(page);
                return;
            } catch (ActivityNotFoundException e) {
                // The next one.
            }
        }
    }
}
