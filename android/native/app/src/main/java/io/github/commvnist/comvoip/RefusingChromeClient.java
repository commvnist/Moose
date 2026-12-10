package io.github.commvnist.comvoip;

import android.webkit.PermissionRequest;
import com.getcapacitor.Bridge;
import com.getcapacitor.BridgeWebChromeClient;

/**
 * Refuses every permission a page asks for, as the desktop app does
 * (desktop/src/main.js): the app uses none yet. Capacitor's own client
 * would grant all but the camera and microphone.
 */
final class RefusingChromeClient extends BridgeWebChromeClient {
    RefusingChromeClient(Bridge bridge) {
        super(bridge);
    }

    @Override
    public void onPermissionRequest(PermissionRequest request) {
        request.deny();
    }
}
