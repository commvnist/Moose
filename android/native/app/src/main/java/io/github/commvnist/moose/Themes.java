package io.github.commvnist.moose;

import android.app.Activity;
import android.app.UiModeManager;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.os.Build;
import android.view.Window;
import android.webkit.JavascriptInterface;
import androidx.annotation.RequiresApi;
import androidx.appcompat.app.AppCompatDelegate;
import androidx.core.content.res.ResourcesCompat;
import java.util.function.Consumer;

/**
 * Light or dark for all that Android draws of the app: behind the system's
 * bars, their icons, and the app's own windows. As the page chose it under
 * Settings › Appearance (web/src/appearance.ts), which says so as
 * `mooseTheme`; kept, so that the next start has it before a page is there.
 */
final class Themes {
    private static final String KEPT = "theme";

    /** What Android was told in this run of the app. */
    private static int told = -1;

    private final Consumer<String> chosen;

    /** `chosen` is told what the page chose, on the page's own thread. */
    Themes(Consumer<String> chosen) {
        this.chosen = chosen;
    }

    @JavascriptInterface
    public void chosen(String theme) {
        if (known(theme)) chosen.accept(theme);
    }

    static boolean known(String theme) {
        return "system".equals(theme) || "light".equals(theme) || "dark".equals(theme);
    }

    /** AppCompat's mode for `theme`; the phone's own for anything not known. */
    static int mode(String theme) {
        if ("dark".equals(theme)) return AppCompatDelegate.MODE_NIGHT_YES;
        return "light".equals(theme) ? AppCompatDelegate.MODE_NIGHT_NO : AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM;
    }

    /** Before an activity is made: what was chosen last. */
    static void beforeStart(Context context) {
        AppCompatDelegate.setDefaultNightMode(mode(kept(context).getString(KEPT, "system")));
    }

    /** Making the first WebView has Android forget the theme that was taken for `activity`, and AppCompat doesn't notice. */
    static void afterWebView(Activity activity) {
        int mode = AppCompatDelegate.getDefaultNightMode();
        if (mode != AppCompatDelegate.MODE_NIGHT_YES && mode != AppCompatDelegate.MODE_NIGHT_NO) return;
        Configuration now = new Configuration(activity.getResources().getConfiguration());
        int night = mode == AppCompatDelegate.MODE_NIGHT_YES ? Configuration.UI_MODE_NIGHT_YES : Configuration.UI_MODE_NIGHT_NO;
        now.uiMode = now.uiMode & ~Configuration.UI_MODE_NIGHT_MASK | night;
        activity.getResources().updateConfiguration(now, null);
        ResourcesCompat.ThemeCompat.rebase(activity.getTheme());
    }

    /** Whether `process` always has what was chosen last: the app's own, in which it is chosen. Another reads it once. */
    static boolean knows(String process, String app) {
        return app.equals(process);
    }

    /** Tells Android what was chosen, as what it shows while the app starts goes by this alone. */
    @RequiresApi(Build.VERSION_CODES.S)
    static void tell(Context context) {
        UiModeManager modes = context.getSystemService(UiModeManager.class);
        int now = told(mode(kept(context).getString(KEPT, "system")), modes.getNightMode(), Build.VERSION.SDK_INT);
        if (now == told) return;
        told = now;
        modes.setApplicationNightMode(now);
    }

    /**
     * An app that Android was told a theme of never hears again how the phone
     * looks. On Android 15 it has to know that (Buttons.java), and where the
     * phone changes by the hour it has no other way to: the start looks as the
     * phone does there.
     */
    static int told(int mode, int phone, int android) {
        boolean byTheHour = phone != UiModeManager.MODE_NIGHT_YES && phone != UiModeManager.MODE_NIGHT_NO;
        if (android == Build.VERSION_CODES.VANILLA_ICE_CREAM && byTheHour) return UiModeManager.MODE_NIGHT_AUTO;
        if (mode == AppCompatDelegate.MODE_NIGHT_YES) return UiModeManager.MODE_NIGHT_YES;
        return mode == AppCompatDelegate.MODE_NIGHT_NO ? UiModeManager.MODE_NIGHT_NO : UiModeManager.MODE_NIGHT_AUTO;
    }

    /** Has Android's navigation buttons be seen in `window`, whatever the theme. */
    static void buttons(Window window) {
        if (Build.VERSION.SDK_INT == Build.VERSION_CODES.VANILLA_ICE_CREAM) Buttons.over(window);
    }

    /** From now on `theme`. False where it is that already. */
    static boolean take(Context context, String theme) {
        SharedPreferences kept = kept(context);
        if (theme.equals(kept.getString(KEPT, "system"))) return false;
        kept.edit().putString(KEPT, theme).apply();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) tell(context);
        AppCompatDelegate.setDefaultNightMode(mode(theme));
        return true;
    }

    private static SharedPreferences kept(Context context) {
        return context.getSharedPreferences("moose", Context.MODE_PRIVATE);
    }
}
