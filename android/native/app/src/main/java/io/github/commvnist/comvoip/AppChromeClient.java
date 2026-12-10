package io.github.commvnist.comvoip;

import android.webkit.PermissionRequest;
import com.getcapacitor.Bridge;
import com.getcapacitor.BridgeWebChromeClient;

/**
 * Gives the app's own pages the microphone and camera for calls, asking
 * Android for them as Capacitor's client does, and refuses every other
 * permission a page asks for, as the desktop app does
 * (desktop/src/permissions.js). Capacitor's own client would grant every
 * page everything.
 */
final class AppChromeClient extends BridgeWebChromeClient {
    private final AppWebViewClient pages;

    AppChromeClient(Bridge bridge, AppWebViewClient pages) {
        super(bridge);
        this.pages = pages;
    }

    @Override
    public void onPermissionRequest(PermissionRequest request) {
        String origin = request.getOrigin() == null ? null : request.getOrigin().toString();
        if (pages.mayCapture(origin, request.getResources())) {
            super.onPermissionRequest(request);
        } else {
            request.deny();
        }
    }
}
