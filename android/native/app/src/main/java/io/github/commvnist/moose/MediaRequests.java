package io.github.commvnist.moose;

import java.util.Set;

/**
 * Which pages may use the microphone and camera: only the app's page in view,
 * of a server the person has in the app, and only for those two devices
 * (desktop/src/permissions.js decides the same on the desktop).
 */
final class MediaRequests {
    /** android.webkit.PermissionRequest.RESOURCE_AUDIO_CAPTURE and RESOURCE_VIDEO_CAPTURE. */
    static final String AUDIO = "android.webkit.resource.AUDIO_CAPTURE";
    static final String VIDEO = "android.webkit.resource.VIDEO_CAPTURE";

    private MediaRequests() {}

    /**
     * Whether what asks at `origin` (as WebView gives it) may have `resources`
     * while the view shows `page`.
     */
    static boolean mayCapture(String origin, String page, Set<String> servers, String[] resources) {
        String app = origin == null ? null : Routes.appOrigin(origin);
        if (app == null || !servers.contains(app) || resources == null || resources.length == 0) return false;
        if (!Routes.isAppPage(page) || !app.equals(Routes.appOrigin(page))) return false;
        for (String resource : resources) {
            if (!AUDIO.equals(resource) && !VIDEO.equals(resource)) return false;
        }
        return true;
    }
}
