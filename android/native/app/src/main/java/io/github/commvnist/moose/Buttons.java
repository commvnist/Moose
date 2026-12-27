package io.github.commvnist.moose;

import android.app.UiModeManager;
import android.content.res.Configuration;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.Insets;
import android.graphics.PixelFormat;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import androidx.annotation.RequiresApi;
import androidx.appcompat.app.AppCompatDelegate;
import androidx.core.view.WindowCompat;

/**
 * Android 15's own launcher draws the three navigation buttons for the phone's
 * setting, light or dark, whatever an app asks for. In an app that goes by the
 * other they could hardly be seen, so there they get a ground of their own.
 */
@RequiresApi(Build.VERSION_CODES.VANILLA_ICE_CREAM)
final class Buttons extends View {
    private static final int LIGHT = 0xffffffff;
    private static final int DARK = 0xff16161b;
    /** Either kind of button can be seen on it. */
    private static final int BETWEEN = 0xff73738a;

    private final Window window;
    private Insets at = Insets.NONE;
    private int ground;

    private Buttons(Window window) {
        super(window.getContext());
        this.window = window;
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
    }

    /** Over all that `window` shows. */
    static void over(Window window) {
        Buttons buttons = new Buttons(window);
        ViewGroup all = (ViewGroup) window.getDecorView();
        all.addView(buttons, new ViewGroup.LayoutParams(0, 0));
        // Not in the view itself: Capacitor pads the window for the bars, and no view in it reaches the strip then.
        all.getOverlay().add(buttons.new Strip(all));
        buttons.requestApplyInsets();
    }

    /** What is drawn behind the buttons: 0, nothing, where the app looks as the phone does. `phone`: UiModeManager's night mode; one that changes by the hour doesn't say what it is now. */
    static int ground(boolean appDark, boolean asPhone, int phone) {
        if (asPhone) return 0;
        if (phone == UiModeManager.MODE_NIGHT_YES) return appDark ? 0 : DARK;
        if (phone == UiModeManager.MODE_NIGHT_NO) return appDark ? LIGHT : 0;
        return BETWEEN;
    }

    /** The app's theme or the phone's may be another. */
    private void look() {
        boolean dark = getResources().getConfiguration().isNightModeActive();
        boolean asPhone = AppCompatDelegate.getDefaultNightMode() == AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM;
        int phone = getContext().getSystemService(UiModeManager.class).getNightMode();
        int now = at.bottom + at.left + at.right == 0 ? 0 : ground(dark, asPhone, phone);
        // For launchers that do heed the app: as that ground wants them.
        WindowCompat.getInsetsController(window, this).setAppearanceLightNavigationBars(now == 0 ? !dark : now == LIGHT);
        if (now == ground) return;
        ground = now;
        window.getDecorView().invalidate();
    }

    @Override
    public WindowInsets onApplyWindowInsets(WindowInsets insets) {
        // Where a tap is the system's: with three buttons the whole of their strip, and nothing with gestures.
        at = insets.getInsets(WindowInsets.Type.tappableElement());
        look();
        window.getDecorView().invalidate();
        return insets;
    }

    @Override
    protected void onConfigurationChanged(Configuration now) {
        look();
    }

    /** The ground itself, over all else in the window. */
    private final class Strip extends Drawable {
        private final View all;

        Strip(View all) {
            this.all = all;
        }

        @Override
        public void draw(Canvas canvas) {
            if (ground == 0) return;
            int right = all.getWidth(), bottom = all.getHeight();
            fill(canvas, 0, bottom - at.bottom, right, bottom);
            fill(canvas, 0, 0, at.left, bottom);
            fill(canvas, right - at.right, 0, right, bottom);
        }

        private void fill(Canvas canvas, int left, int top, int right, int bottom) {
            if (left >= right || top >= bottom) return;
            canvas.save();
            canvas.clipRect(left, top, right, bottom);
            canvas.drawColor(ground);
            canvas.restore();
        }

        @Override
        public void setAlpha(int alpha) {}

        @Override
        public void setColorFilter(ColorFilter filter) {}

        @Override
        public int getOpacity() {
            return PixelFormat.TRANSLUCENT;
        }
    }
}
