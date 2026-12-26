package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;

import androidx.appcompat.app.AppCompatDelegate;
import java.util.ArrayList;
import java.util.List;
import org.junit.Test;

public class ThemesTest {
    @Test
    public void onlyAThemeThereIsReachesTheApp() {
        List<String> told = new ArrayList<>();
        Themes themes = new Themes(told::add);
        for (String said : new String[] { "dark", "Dark", "", null, "light", "night", "system" }) themes.chosen(said);
        assertEquals(List.of("dark", "light", "system"), told);
    }

    @Test
    public void eachThemeHasItsMode() {
        assertEquals(AppCompatDelegate.MODE_NIGHT_YES, Themes.mode("dark"));
        assertEquals(AppCompatDelegate.MODE_NIGHT_NO, Themes.mode("light"));
        assertEquals(AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM, Themes.mode("system"));
        assertEquals(AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM, Themes.mode("other"));
    }
}
