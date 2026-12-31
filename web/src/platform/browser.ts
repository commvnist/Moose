// The website's platform: no app bridges, and no system key store. The
// browser's own Badging API and pointer test are still used where present.

import type { Platform, PlatformEnvironment } from "./types";

export function webBadge(count: number): void {
  if (!("setAppBadge" in navigator)) return;
  // Refused where the app isn't installed, or badges are off: nothing to show then.
  void (count > 0 ? navigator.setAppBadge(count) : navigator.clearAppBadge()).catch(() => {});
}

export function phoneLayout(): boolean {
  return /Android|Mobi/.test(navigator.userAgent) || matchMedia("(pointer: coarse) and (hover: none)").matches;
}

export function browser(env: PlatformEnvironment): Platform {
  return {
    ...env,
    name: "browser",
    askKeyStore: async () => ({ error: "none" }),
    chooseTheme: () => {},
    globalHotkeys: false,
    onMuteKey: () => null,
    setMuteKey: () => null,
    setUnreadBadge: webBadge,
    systemIdle: async () => null,
    canRestart: false,
    restartable: () => {},
    canPreview: false,
    preview: async () => null,
    canCheckDisk: false,
    freeSpace: async () => null,
    phoneLayout,
    updates: null,
    finger: null,
    passkey: null,
    push: null,
    openMoveWindow: async (_url, link) => window.open(link, "_blank"),
    moveWindowHandled: false,
    moveWindowDone: () => {},
    sayMoveMaking: () => {},
    sayMoveUsed: () => {},
    moveUsed: () => 0,
  };
}
