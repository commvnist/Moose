package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.UiModeManager;
import androidx.appcompat.app.AppCompatDelegate;
import org.junit.Test;

/** What lies behind Android 15's navigation buttons, which are drawn for the phone's setting. */
public class ButtonsTest {
    private static final int LIGHT = UiModeManager.MODE_NIGHT_NO, DARK = UiModeManager.MODE_NIGHT_YES, AUTO = UiModeManager.MODE_NIGHT_AUTO;

    @Test
    public void theyHaveAGroundOfTheirOwnOnlyWhereTheAppLooksOtherwise() {
        for (boolean phone : new boolean[] { true, false }) for (boolean app : new boolean[] { true, false }) assertEquals(0, Buttons.ground(app, true, phone));
        assertEquals(0, Buttons.ground(true, false, true));
        assertEquals(0, Buttons.ground(false, false, false));
        assertEquals(0xffffffff, Buttons.ground(true, false, false));
        assertEquals(0xff16161b, Buttons.ground(false, false, true));
    }

    @Test
    public void aPhoneThatChangesByTheHourIsAsItGivesTheApp() {
        for (int byTheHour : new int[] { AUTO, UiModeManager.MODE_NIGHT_CUSTOM }) {
            assertTrue(Buttons.phoneDark(byTheHour, true));
            assertFalse(Buttons.phoneDark(byTheHour, false));
        }
        assertTrue(Buttons.phoneDark(DARK, false));
        assertFalse(Buttons.phoneDark(LIGHT, true));
    }

    @Test
    public void onlyTheAppsOwnProcessTellsAndroidTheTheme() {
        assertTrue(Themes.knows("io.github.commvnist.moose", "io.github.commvnist.moose"));
        assertFalse(Themes.knows("io.github.commvnist.moose:room", "io.github.commvnist.moose"));
        assertFalse(Themes.knows(null, "io.github.commvnist.moose"));
    }

    @Test
    public void thereAndroidIsntToldTheAppsOwnThemeOnAndroid15() {
        int dark = AppCompatDelegate.MODE_NIGHT_YES, light = AppCompatDelegate.MODE_NIGHT_NO, system = AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM;
        assertEquals(AUTO, Themes.told(dark, AUTO, 35));
        assertEquals(AUTO, Themes.told(light, UiModeManager.MODE_NIGHT_CUSTOM, 35));
        assertEquals(DARK, Themes.told(dark, LIGHT, 35));
        assertEquals(LIGHT, Themes.told(light, DARK, 35));
        assertEquals(DARK, Themes.told(dark, AUTO, 34));
        assertEquals(LIGHT, Themes.told(light, AUTO, 37));
        assertEquals(AUTO, Themes.told(system, DARK, 35));
    }
}
