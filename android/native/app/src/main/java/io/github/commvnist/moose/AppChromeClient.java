package io.github.commvnist.moose;

import android.Manifest;
import android.app.AlertDialog;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Message;
import android.provider.Settings;
import android.webkit.PermissionRequest;
import android.webkit.ValueCallback;
import android.webkit.WebView;
import androidx.appcompat.app.AppCompatActivity;
import com.getcapacitor.Bridge;
import com.getcapacitor.BridgeWebChromeClient;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * Gives the app's own pages the microphone and camera for calls (Captures),
 * and refuses every other permission a page asks for, as the desktop app does
 * (desktop/src/permissions.js). Capacitor's own client gives them to pages of
 * its own address alone, not of a server's, so it is never asked.
 */
final class AppChromeClient extends BridgeWebChromeClient implements Captures.Phone {
    private final AppCompatActivity activity;
    private final WebView view;
    private final Servers servers;
    private final Captures captures = new Captures(this);
    private final Questions questions;
    /** What the person had refused once before Android asked this time. */
    private final Set<String> refusedOnce = new HashSet<>();
    /** Runs when the person answered Android. */
    private final Runnable answered;
    private final MoveWindow move;
    /** Whether the person is picking a file, or taking a picture, for the page. */
    private boolean choosing;

    AppChromeClient(Bridge bridge, AppCompatActivity activity, Servers servers, Questions questions, Runnable answered, MoveWindow move) {
        super(bridge);
        this.activity = activity;
        this.view = bridge.getWebView();
        this.servers = servers;
        this.questions = questions;
        this.answered = answered;
        this.move = move;
    }

    /** A page starts loading: what the one before it asked for is refused. */
    void pageStarted() {
        captures.pageStarted();
    }

    boolean choosing() {
        return choosing;
    }

    @Override
    public boolean onShowFileChooser(WebView view, ValueCallback<Uri[]> chosen, FileChooserParams params) {
        choosing = true;
        return super.onShowFileChooser(view, (files) -> {
            choosing = false;
            chosen.onReceiveValue(files);
        }, params);
    }

    /** Only while an account's page may open the one an account moves in. */
    @Override
    public boolean onCreateWindow(WebView view, boolean isDialog, boolean isUserGesture, Message resultMsg) {
        return move.opens(view, isDialog, isUserGesture, resultMsg);
    }

    @Override
    public void onPermissionRequest(PermissionRequest request) {
        captures.asked(new Captures.Request() {
            @Override
            public String origin() {
                return request.getOrigin() == null ? null : request.getOrigin().toString();
            }

            @Override
            public String[] resources() {
                return request.getResources();
            }

            @Override
            public void grant(String[] resources) {
                request.grant(resources);
            }

            @Override
            public void deny() {
                request.deny();
            }
        });
    }

    @Override
    public String page() {
        return view.getUrl();
    }

    @Override
    public Set<String> servers() {
        return new HashSet<>(servers.list());
    }

    private static String permission(String resource) {
        return MediaRequests.AUDIO.equals(resource) ? Manifest.permission.RECORD_AUDIO : Manifest.permission.CAMERA;
    }

    @Override
    public boolean allows(String resource) {
        return activity.checkSelfPermission(permission(resource)) == PackageManager.PERMISSION_GRANTED;
    }

    @Override
    public void ask(List<String> resources) {
        refusedOnce.clear();
        for (String each : resources) if (activity.shouldShowRequestPermissionRationale(permission(each))) refusedOnce.add(each);
        questions.ask(resources.stream().map(AppChromeClient::permission).toArray(String[]::new), () -> {
            answered.run();
            captures.answered();
        });
    }

    @Override
    public boolean asksAgain(String resource) {
        // Refused never or for good, Android says the same; put away, the question was shown.
        return activity.shouldShowRequestPermissionRationale(permission(resource)) || (!refusedOnce.contains(resource) && questions.shown());
    }

    @Override
    public void sayWhere(List<String> resources) {
        String what = resources.size() > 1 ? "microphone and camera" : resources.contains(MediaRequests.AUDIO) ? "microphone" : "camera";
        new AlertDialog.Builder(activity)
                .setTitle("Moose isn't allowed to use the " + what)
                .setMessage("To allow it, open Moose's settings, then Permissions. After that, turn the " + what + " on here again.")
                .setPositiveButton("Open settings", (dialog, which) ->
                        activity.startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", activity.getPackageName(), null))))
                .setNegativeButton("Not now", null)
                .show();
    }
}
