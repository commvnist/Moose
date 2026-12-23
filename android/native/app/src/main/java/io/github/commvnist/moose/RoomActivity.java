package io.github.commvnist.moose;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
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
    private static final long EVERY_MS = 2_000;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable look = this::look;

    /** This page in place of the app, which was opened with `asked` (null: by itself). */
    static Intent insteadOf(Activity activity, Intent asked) {
        Intent intent = new Intent(activity, RoomActivity.class);
        if (asked == null) return intent;
        return intent.putExtra(ACTION, asked.getAction()).putExtra(LINK, asked.getDataString()).putExtra(TEXT, asked.getStringExtra(Intent.EXTRA_TEXT));
    }

    private Intent asked() {
        Intent held = getIntent();
        Intent asked = new Intent(held.getStringExtra(ACTION), null, this, MainActivity.class);
        if (held.getStringExtra(LINK) != null) asked.setData(Uri.parse(held.getStringExtra(LINK)));
        return asked.putExtra(Intent.EXTRA_TEXT, held.getStringExtra(TEXT));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        EdgeToEdge.enable(this);
        setContentView(R.layout.room);
        View page = findViewById(R.id.room_page);
        ViewCompat.setOnApplyWindowInsetsListener(page, (view, insets) -> {
            Insets bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom);
            return insets;
        });
        findViewById(R.id.room_settings).setOnClickListener(v -> openSettings(this));
        boolean account = !new Servers(this).list().isEmpty();
        ((TextView) findViewById(R.id.room_why)).setText(account ? R.string.room_why : R.string.room_why_new);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
    }

    @Override
    protected void onResume() {
        super.onResume();
        look();
    }

    @Override
    protected void onPause() {
        super.onPause();
        main.removeCallbacks(look);
    }

    private void look() {
        Room room = Room.now(this);
        if (!room.within(Room.STOP)) {
            startActivity(asked());
            finish();
            return;
        }
        TextView title = findViewById(R.id.room_title);
        String text = getString(R.string.room_title, Room.amount(room.toFree(Room.STOP)));
        if (!text.contentEquals(title.getText())) title.setText(text);
        main.postDelayed(look, EVERY_MS);
    }

    /** Android's own page on storage, else its settings. */
    static void openSettings(Activity activity) {
        for (String page : new String[] { Settings.ACTION_INTERNAL_STORAGE_SETTINGS, Settings.ACTION_SETTINGS }) {
            try {
                activity.startActivity(new Intent(page));
                return;
            } catch (ActivityNotFoundException e) {
                // The next one.
            }
        }
    }
}
