package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;

import android.app.UiModeManager;
import org.junit.Test;

/** What lies behind Android 15's navigation buttons, which are drawn for the phone's setting. */
public class ButtonsTest {
    @Test
    public void theyHaveAGroundOfTheirOwnOnlyWhereTheAppLooksOtherwise() {
        int light = UiModeManager.MODE_NIGHT_NO, dark = UiModeManager.MODE_NIGHT_YES, auto = UiModeManager.MODE_NIGHT_AUTO;
        for (int phone : new int[] { light, dark, auto }) for (boolean app : new boolean[] { true, false }) assertEquals(0, Buttons.ground(app, true, phone));
        assertEquals(0, Buttons.ground(true, false, dark));
        assertEquals(0, Buttons.ground(false, false, light));
        assertEquals(0xffffffff, Buttons.ground(true, false, light));
        assertEquals(0xff16161b, Buttons.ground(false, false, dark));
        assertEquals(0xff73738a, Buttons.ground(true, false, auto));
        assertEquals(0xff73738a, Buttons.ground(false, false, auto));
    }
}
