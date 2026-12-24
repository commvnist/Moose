package io.github.commvnist.moose;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import android.webkit.PermissionRequest;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import org.junit.Test;

/** The microphone and camera for a call, from the page's asking to the person's answer. */
public class CapturesTest {
    private static final String MIC = MediaRequests.AUDIO;
    private static final String CAMERA = MediaRequests.VIDEO;

    private final List<String> did = new ArrayList<>();
    private final Set<String> allowed = new HashSet<>();
    private final Set<String> refusedForGood = new HashSet<>();
    private String page = "https://chat.example/";

    private final Captures captures = new Captures(new Captures.Phone() {
        @Override
        public String page() {
            return page;
        }

        @Override
        public Set<String> servers() {
            return Set.of("https://chat.example", "https://other.example");
        }

        @Override
        public boolean allows(String resource) {
            return allowed.contains(resource);
        }

        @Override
        public void ask(List<String> resources) {
            did.add("asks " + names(resources));
        }

        @Override
        public boolean asksAgain(String resource) {
            return !refusedForGood.contains(resource);
        }

        @Override
        public void sayWhere(List<String> resources) {
            did.add("says where to allow " + names(resources));
        }
    });

    private static String names(List<String> resources) {
        return String.join("+", resources).replace("android.webkit.resource.", "").replace("_CAPTURE", "").toLowerCase();
    }

    private void wantAt(String name, String origin, String... resources) {
        captures.asked(new Captures.Request() {
            @Override
            public String origin() {
                return origin;
            }

            @Override
            public String[] resources() {
                return resources;
            }

            @Override
            public void grant(String[] given) {
                did.add(name + " gets " + names(Arrays.asList(given)));
            }

            @Override
            public void deny() {
                did.add(name + " refused");
            }
        });
    }

    private void want(String name, String... resources) {
        wantAt(name, "https://chat.example/", resources);
    }

    private void did(String... expected) {
        assertEquals(Arrays.asList(expected), did);
        did.clear();
    }

    @Test
    public void aServersPageGetsWhatAndroidAllowsTheApp() {
        allowed.add(MIC);
        want("voice", MIC);
        did("voice gets audio");
        allowed.add(CAMERA);
        want("video", CAMERA);
        want("both", MIC, CAMERA);
        did("video gets video", "both gets audio+video");
    }

    @Test
    public void thePersonIsAskedOnceForWhatTheAppLacks() {
        want("voice", MIC);
        did("asks audio");
        allowed.add(MIC);
        captures.answered();
        did("voice gets audio");
        want("both", MIC, CAMERA);
        did("asks video");
        allowed.add(CAMERA);
        captures.answered();
        did("both gets audio+video");
    }

    @Test
    public void refusedOnceTheyAreAskedAgainNextTime() {
        want("voice", MIC);
        captures.answered();
        did("asks audio", "voice refused");
        want("voice", MIC);
        did("asks audio");
    }

    @Test
    public void refusedForGoodTheyLearnWhereToAllowIt() {
        refusedForGood.add(MIC);
        want("voice", MIC);
        captures.answered();
        did("asks audio", "voice refused", "says where to allow audio");
    }

    @Test
    public void onlyWhatIsAllowedIsGiven() {
        want("both", MIC, CAMERA);
        allowed.add(MIC);
        captures.answered();
        did("asks audio+video", "both gets audio");
    }

    @Test
    public void whatIsAskedMeanwhileWaitsForTheAnswer() {
        want("voice", MIC);
        want("video", CAMERA);
        did("asks audio");
        allowed.add(MIC);
        captures.answered();
        did("voice gets audio", "asks video");
        // What nobody would be asked about doesn't wait for it.
        wantAt("stranger", "https://stranger.example/", MIC);
        did("stranger refused");
        captures.answered();
        did("video refused");
    }

    @Test
    public void aPageThatIsGoneGetsNothing() {
        want("voice", MIC);
        captures.pageStarted();
        did("asks audio", "voice refused");
        allowed.add(MIC);
        captures.answered();
        did();
        // Gone, and the view didn't say so.
        allowed.clear();
        want("voice", MIC);
        page = "https://other.example/";
        allowed.add(MIC);
        captures.answered();
        did("asks audio", "voice refused");
    }

    @Test
    public void nobodyIsAskedForAnotherPage() {
        wantAt("other server, not in view", "https://other.example/", MIC);
        wantAt("stranger", "https://stranger.example/", MIC);
        wantAt("setup", "https://localhost/", MIC);
        want("more", MIC, "android.webkit.resource.PROTECTED_MEDIA_ID");
        want("nothing");
        page = "https://stranger.example/";
        want("page left", MIC);
        did("other server, not in view refused", "stranger refused", "setup refused", "more refused", "nothing refused", "page left refused");
    }

    @Test
    public void capacitorsOwnClientIsNotAsked() throws Exception {
        assertTrue(AppChromeClient.class.getDeclaredMethod("onPermissionRequest", PermissionRequest.class).getDeclaringClass() == AppChromeClient.class);
    }
}
