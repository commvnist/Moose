package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import java.io.File;
import java.util.Arrays;
import java.util.List;
import javax.xml.parsers.DocumentBuilderFactory;
import org.junit.Test;
import org.w3c.dom.Element;
import org.w3c.dom.NodeList;

/** What Android is told of the app's windows. */
public class ManifestTest {
    private static Element manifest() throws Exception {
        return DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(new File("src/main/AndroidManifest.xml")).getDocumentElement();
    }

    /** With a name for its tasks, as the package's is without this, another app's window could be among the app's own before Android 11. */
    @Test
    public void noOtherAppCanJoinItsTasks() throws Exception {
        Element app = (Element) manifest().getElementsByTagName("application").item(0);
        assertTrue(app.hasAttribute("android:taskAffinity"));
        assertEquals("", app.getAttribute("android:taskAffinity"));
        NodeList windows = app.getElementsByTagName("activity");
        assertTrue(windows.getLength() > 0);
        for (int i = 0; i < windows.getLength(); i++) {
            Element window = (Element) windows.item(i);
            assertEquals(window.getAttribute("android:name"), "", window.getAttribute("android:taskAffinity"));
            assertEquals(window.getAttribute("android:name"), "", window.getAttribute("android:allowTaskReparenting"));
        }
    }

    /** Whatever of these isn't named has Android make the window anew, which ends a call. */
    @Test
    public void nothingThePersonChangesOnThePhoneEndsACall() throws Exception {
        NodeList windows = manifest().getElementsByTagName("activity");
        Element main = null;
        for (int i = 0; i < windows.getLength(); i++) if (((Element) windows.item(i)).getAttribute("android:name").equals(".MainActivity")) main = (Element) windows.item(i);
        List<String> kept = Arrays.asList(main.getAttribute("android:configChanges").split("\\|"));
        for (String each : new String[] { "orientation", "screenSize", "smallestScreenSize", "screenLayout", "density", "uiMode", "locale", "layoutDirection", "fontScale", "fontWeightAdjustment", "keyboard", "keyboardHidden", "navigation", "touchscreen", "colorMode", "grammaticalGender" }) {
            assertTrue(each, kept.contains(each));
        }
    }
}
