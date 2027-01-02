package io.github.commvnist.moose;

import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.provider.Settings;
import android.util.Log;
import android.view.View;
import android.widget.CompoundButton;
import android.widget.TextView;
import androidx.activity.EdgeToEdge;
import androidx.appcompat.app.AppCompatActivity;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * The app's own window about its updates: whether they install themselves, and
 * a button to install now. Its own, so that no server's page can answer for
 * the person; a page can only have it opened. In the process without a WebView.
 */
public final class UpdateActivity extends AppCompatActivity {
    /** The one before the person; on the main thread. */
    private static volatile UpdateActivity shown;

    private final ExecutorService work = Executors.newSingleThreadExecutor();
    private AppUpdate update;
    private CompoundButton auto;
    /** What is under way, or null. */
    private Integer doing;
    /** Whether that is still done here, not by Android. */
    private boolean running;
    /** What went wrong here, or null. */
    private UpdateFailure.Why wrong;
    /** The person was sent to Android's settings, to come back and go on. */
    private boolean allowing;
    private boolean looked;

    /** Shows Android's question over this window; false where it isn't before the person. */
    static boolean ask(Intent question) {
        UpdateActivity at = shown;
        if (at == null) return false;
        at.runOnUiThread(() -> at.startActivity(question));
        return true;
    }

    /** Shows anew what is known; false where it isn't before the person. */
    static boolean changed() {
        UpdateActivity at = shown;
        if (at == null) return false;
        at.runOnUiThread(() -> {
            at.doing = null;
            at.show();
        });
        return true;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        Themes.beforeStart(this);
        super.onCreate(savedInstanceState);
        EdgeToEdge.enable(this);
        Themes.buttons(getWindow());
        setContentView(R.layout.updates);
        RoomActivity.keepClearOfBars(findViewById(R.id.update_page));
        update = new AppUpdate(this);
        auto = findViewById(R.id.update_auto);
        auto.setOnClickListener(v -> choose(auto.isChecked()));
        findViewById(R.id.update_allow).setOnClickListener(v -> allow());
        findViewById(R.id.update_now).setOnClickListener(v -> now());
        findViewById(R.id.update_page_open).setOnClickListener(v -> AppWebViewClient.openOutside(this, Uri.parse(Updates.RELEASES)));
        allowing = savedInstanceState != null && savedInstanceState.getBoolean("allowing");
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putBoolean("allowing", allowing);
    }

    @Override
    protected void onResume() {
        super.onResume();
        shown = this;
        UpdateReceiver.untell(this);
        // Android may have ended an install without a word.
        if (!running) doing = null;
        show();
        if (allowing && update.allowed()) {
            allowing = false;
            if (Boolean.TRUE.equals(update.notes().auto)) UpdateJob.chosen(this);
        }
        if (!looked) run(R.string.update_looking, () -> {
            update.look();
            looked = true;
        });
    }

    @Override
    protected void onPause() {
        super.onPause();
        if (shown == this) shown = null;
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        work.shutdown();
    }

    private interface Work {
        void run() throws IOException, UpdateFailure;
    }

    private void run(int what, Work todo) {
        if (doing != null) return;
        doing = what;
        running = true;
        wrong = null;
        show();
        work.execute(() -> {
            UpdateFailure.Why why = null;
            synchronized (AppUpdate.LOCK) {
                try {
                    todo.run();
                } catch (UpdateFailure e) {
                    Log.w("Moose", "the update can't be installed", e);
                    why = e.why;
                } catch (IOException e) {
                    Log.i("Moose", "no update", e);
                    why = UpdateFailure.Why.OFFLINE;
                } catch (RuntimeException e) {
                    // This process is also the one that brings the notifications.
                    Log.w("Moose", "the update can't be installed", e);
                    why = UpdateFailure.Why.OTHER;
                }
            }
            UpdateFailure.Why ended = why;
            runOnUiThread(() -> {
                // Android goes on with it, and UpdateReceiver hears of it.
                running = false;
                if (ended != null || what != R.string.update_installing) doing = null;
                wrong = ended;
                show();
            });
        });
    }

    private void show() {
        UpdateNotes notes = update.notes();
        notes.tidy(update.current());
        String newest = notes.waiting.isEmpty() ? null : notes.waiting.get(0).version();
        text(R.id.update_title, newest == null ? getString(R.string.update_none) : getString(R.string.update_available, newest));
        text(R.id.update_have, getString(R.string.update_have, update.current()));
        auto.setChecked(Boolean.TRUE.equals(notes.auto));
        UpdateFailure.Why why = wrong != null ? wrong : newest != null && newest.equals(notes.failed) ? UpdateFailure.Why.of(notes.why) : null;
        List<String> said = new ArrayList<>();
        if (doing != null) said.add(getString(doing));
        else if (why != null) said.add(getString(why.text));
        if (notes.hides != null) {
            ReleaseHistory.Fork fork = notes.hides.fork();
            said.add(getString(R.string.update_hides, notes.hides.version()) + ". " + getString(R.string.update_hides_why, fork.number(), fork.here(), fork.there()));
        }
        if (notes.isMissing(System.currentTimeMillis())) said.add(getString(R.string.update_missing, notes.ran) + ". " + getString(R.string.update_missing_why));
        text(R.id.update_said, said.isEmpty() ? null : String.join("\n\n", said));
        see(R.id.update_allow, Boolean.TRUE.equals(notes.auto) && !update.allowed());
        see(R.id.update_allow_why, Boolean.TRUE.equals(notes.auto) && !update.allowed());
        see(R.id.update_now, newest != null);
        findViewById(R.id.update_now).setEnabled(doing == null);
        see(R.id.update_page_open, newest != null && why != null && doing == null);
    }

    private void text(int id, String text) {
        TextView view = findViewById(id);
        view.setVisibility(text == null ? View.GONE : View.VISIBLE);
        if (text != null && !text.contentEquals(view.getText())) view.setText(text);
    }

    private void see(int id, boolean seen) {
        findViewById(id).setVisibility(seen ? View.VISIBLE : View.GONE);
    }

    private void choose(boolean on) {
        work.execute(() -> {
            synchronized (AppUpdate.LOCK) {
                UpdateNotes notes = update.notes();
                notes.auto = on;
                try {
                    notes.write();
                } catch (IOException e) {
                    Log.w("Moose", "couldn't keep the choice about updates", e);
                }
            }
            if (on && update.silent()) UpdateJob.chosen(this);
            runOnUiThread(this::show);
        });
    }

    /** Android's own page, where the person lets this app install its updates. */
    private void allow() {
        allowing = true;
        RoomActivity.open(this, new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + getPackageName())), new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES));
    }

    /** Without the wait, which the person skips; everything else is checked as ever. */
    private void now() {
        run(R.string.update_installing, () -> {
            UpdateNotes notes = update.look();
            if (notes.waiting.isEmpty()) throw new UpdateFailure(UpdateFailure.Why.CHANGED);
            update.fetch(notes.waiting.get(0));
            update.install();
        });
    }
}
