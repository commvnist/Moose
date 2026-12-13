package io.github.commvnist.comvoip;

import java.util.Set;

/**
 * Which pages may use the microphone and camera: only the app's own pages,
 * the ones it shows from its own files, and only for those two devices
 * (desktop/src/permissions.js decides the same on the desktop).
 */
final class MediaRequests {
    /** android.webkit.PermissionRequest.RESOURCE_AUDIO_CAPTURE and RESOURCE_VIDEO_CAPTURE. */
    static final String AUDIO = "android.webkit.resource.AUDIO_CAPTURE";
    static final String VIDEO = "android.webkit.resource.VIDEO_CAPTURE";

    private MediaRequests() {}

    /** Whether a page at `origin` (as WebView gives it) may have `resources`. */
    static boolean mayCapture(String origin, Set<String> appOrigins, String[] resources) {
        String app = origin == null ? null : Routes.appOrigin(origin);
        if (app == null || !appOrigins.contains(app) || resources == null || resources.length == 0) return false;
        for (String resource : resources) {
            if (!AUDIO.equals(resource) && !VIDEO.equals(resource)) return false;
        }
        return true;
    }
}
