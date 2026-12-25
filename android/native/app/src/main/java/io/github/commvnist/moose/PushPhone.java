package io.github.commvnist.moose;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.AlertDialog;
import android.app.BroadcastOptions;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.PowerManager;
import android.provider.Settings;
import android.webkit.CookieManager;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.appcompat.app.AppCompatActivity;
import androidx.lifecycle.Lifecycle;
import java.util.List;
import java.util.function.Consumer;
import java.util.stream.Collectors;

/** Android's side of PushBridge: UnifiedPush's intents to a distributor, the person's permission, and notifications. */
final class PushPhone implements PushBridge.Phone {
    private static final String REGISTER = "org.unifiedpush.android.distributor.REGISTER";
    private static final String UNREGISTER = "org.unifiedpush.android.distributor.UNREGISTER";

    private final AppCompatActivity activity;
    private final Questions questions;
    private final Notices notices;
    /** What waits until the distributor was before the person. */
    private final ActivityResultLauncher<Intent> up;
    private Runnable once;
    /** What waits until Android asked about the battery. */
    private final ActivityResultLauncher<Intent> power;
    private Runnable powered;

    /** While the activity is made. */
    PushPhone(AppCompatActivity activity, Questions questions) {
        this.activity = activity;
        this.questions = questions;
        up = activity.registerForActivityResult(new ActivityResultContracts.StartActivityForResult(), result -> wasUp());
        power = activity.registerForActivityResult(new ActivityResultContracts.StartActivityForResult(), result -> wasPowered());
        notices = new Notices(activity.getApplicationContext());
    }

    @Override
    public List<String> distributors() {
        return activity.getPackageManager().queryBroadcastReceivers(new Intent(REGISTER), 0).stream()
                .map(each -> each.activityInfo.packageName).distinct().sorted().collect(Collectors.toList());
    }

    @Override
    public long installed(String distributor) {
        try {
            return activity.getPackageManager().getPackageInfo(distributor, 0).firstInstallTime;
        } catch (PackageManager.NameNotFoundException e) {
            return 0;
        }
    }

    @Override
    public String label(String distributor) {
        PackageManager packages = activity.getPackageManager();
        try {
            return packages.getApplicationLabel(packages.getApplicationInfo(distributor, 0)).toString();
        } catch (PackageManager.NameNotFoundException e) {
            return distributor;
        }
    }

    @Override
    public void choose(List<String> distributors, Consumer<String> chosen) {
        String[] labels = distributors.stream().map(this::label).toArray(String[]::new);
        activity.runOnUiThread(() -> {
            if (activity.isFinishing() || activity.isDestroyed()) {
                chosen.accept(null);
                return;
            }
            new AlertDialog.Builder(activity)
                    .setTitle(R.string.push_choose)
                    .setItems(labels, (dialog, which) -> chosen.accept(distributors.get(which)))
                    .setOnCancelListener(dialog -> chosen.accept(null))
                    .show();
        });
    }

    @Override
    public void register(PushBook.Entry entry) {
        send(new Intent(REGISTER).putExtra("vapid", entry.vapid()), entry);
    }

    @Override
    public void raise(String distributor, Runnable then) {
        activity.runOnUiThread(() -> {
            wasUp();
            once = then;
            try {
                // The page a distributor has for this: it closes by itself.
                up.launch(new Intent(Intent.ACTION_VIEW, Uri.parse("unifiedpush://link")).setPackage(distributor));
            } catch (ActivityNotFoundException | SecurityException | IllegalStateException e) {
                wasUp();
            }
        });
    }

    private void wasUp() {
        Runnable next = once;
        once = null;
        if (next != null) next.run();
    }

    @Override
    public void unregister(PushBook.Entry entry) {
        send(new Intent(UNREGISTER), entry);
    }

    private void send(Intent intent, PushBook.Entry entry) {
        // An app just installed and never opened hears only what says so.
        intent.setPackage(entry.distributor()).putExtra("token", entry.token()).addFlags(Intent.FLAG_INCLUDE_STOPPED_PACKAGES);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            activity.sendBroadcast(intent, null, BroadcastOptions.makeBasic().setShareIdentityEnabled(true).toBundle());
            return;
        }
        // Says which app asks: it goes nowhere, and only its maker is read.
        Intent nowhere = new Intent().setPackage("org.unifiedpush.dummy_app");
        activity.sendBroadcast(intent.putExtra("pi", PendingIntent.getBroadcast(activity, 0, nowhere, PendingIntent.FLAG_IMMUTABLE)));
    }

    @Override
    public boolean allowed() {
        return activity.getSystemService(NotificationManager.class).areNotificationsEnabled();
    }

    @Override
    public boolean asks() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU;
    }

    @Override
    public void ask(Consumer<Boolean> asked) {
        if (!asks()) {
            asked.accept(false);
            return;
        }
        // Refused for good, Android answers for the person and shows nothing.
        activity.runOnUiThread(() -> questions.ask(new String[] { Manifest.permission.POST_NOTIFICATIONS }, () -> asked.accept(questions.shown())));
    }

    @Override
    public void show(String origin, String place, boolean conversation, String title, String body) {
        notices.show(origin, place, conversation, title, body);
    }

    @Override
    public void close(String origin, String place) {
        notices.close(origin, place);
    }

    @Override
    public void clear(String origin) {
        notices.clear(origin);
    }

    @Override
    public void opened(String origin) {
        activity.runOnUiThread(() -> {
            if (activity.getLifecycle().getCurrentState().isAtLeast(Lifecycle.State.STARTED)) notices.opened(origin);
        });
    }

    @Override
    public String own() {
        return activity.getPackageName();
    }

    @Override
    public void lines() {
        LineService.changed(activity.getApplicationContext());
    }

    @Override
    public String door(String origin) {
        return CookieManager.getInstance().getCookie(origin);
    }

    @Override
    public boolean awake() {
        return activity.getSystemService(PowerManager.class).isIgnoringBatteryOptimizations(activity.getPackageName());
    }

    @Override
    @SuppressLint("BatteryLife") // Without Google's pushes, messages come late to a sleeping phone else.
    public void keepAwake(Runnable asked) {
        activity.runOnUiThread(() -> {
            wasPowered();
            powered = asked;
            try {
                power.launch(new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.fromParts("package", activity.getPackageName(), null)));
            } catch (ActivityNotFoundException | SecurityException | IllegalStateException e) {
                wasPowered();
            }
        });
    }

    private void wasPowered() {
        Runnable next = powered;
        powered = null;
        if (next != null) next.run();
    }

    @Override
    public void settings() {
        activity.startActivity(new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, activity.getPackageName()));
    }
}
