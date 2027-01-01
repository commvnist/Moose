// The desktop app's platform: its preload bridge (desktop/src/preload.cjs)
// supplies the system's key store, disk helpers, hotkeys, previews and tray.

import type { DesktopBridge } from "../desktop";
import type { KeyStoreAnswer } from "../shared/keyStore";
import type { Platform, PlatformEnvironment } from "./types";

/// How long a call from the desktop's key store may take before the page
/// says it waits: nobody is asked for anything meanwhile.
const WAIT_MS = 30_000;

/// `answer`, or none where it doesn't come as soon as a phone's would.
const inTime = (answer: Promise<KeyStoreAnswer>) =>
  Promise.race([answer, new Promise<KeyStoreAnswer>((resolve) => setTimeout(resolve, WAIT_MS, { error: "later" }))]);

/// The preload script's bridge: absent outside the desktop app.
export function desktopBridge(): DesktopBridge | undefined {
  return (globalThis as { mooseDesktop?: DesktopBridge }).mooseDesktop;
}

export function electron(desktop: DesktopBridge, env: PlatformEnvironment): Platform {
  return {
    ...env,
    name: "electron",
    async askKeyStore(call, bytes) {
      // Only the word: a mark behind it is as it is.
      if (call.startsWith("mend")) {
        return desktop.mend(call.slice(4).replace(/^\w+/, (word) => word.toLowerCase()) as Parameters<DesktopBridge["mend"]>[0]);
      }
      if (call === "freeSpace") return inTime(desktop.freeSpace());
      if (call === "keyStore") return desktop.keyStore();
      return call === "sealKey" ? desktop.sealKey(bytes!) : desktop.openKey(bytes!);
    },
    chooseTheme: () => {},
    globalHotkeys: true,
    onMuteKey: (listener) => desktop.onMuteKey(listener),
    setMuteKey: (hotkey) => desktop.setMuteKey(hotkey),
    setUnreadBadge: (count) => void desktop.setBadge(count),
    systemIdle: () => desktop.systemIdle(),
    canRestart: true,
    restartable: (can, busy, call) => desktop.restartable(can, busy, call),
    canPreview: true,
    preview: (url) => desktop.preview(url),
    canCheckDisk: true,
    freeSpace: () => desktop.freeSpace().then((answer) => ("bytes" in answer ? answer.bytes : null), () => null),
    phoneLayout: () => false,
    phonePointer: () => false,
    updates: null,
    finger: null,
    passkey: null,
    push: null,
    openMoveWindow: async (url) => window.open(url, `move:${crypto.randomUUID()}`),
    moveWindowHandled: false,
    moveWindowDone: () => {},
    sayMoveMaking: () => {},
    sayMoveUsed: () => {},
    moveUsed: () => 0,
  };
}
