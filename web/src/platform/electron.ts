// The desktop app's platform: its preload bridge (desktop/src/preload.cjs)
// supplies the system's key store and disk helpers.

import type { DesktopBridge } from "../desktop";
import type { KeyStoreAnswer } from "../shared/keyStore";
import type { Platform } from "./types";

/// How long a call from the desktop's key store may take before the page
/// says it waits: nobody is asked for anything meanwhile.
const WAIT_MS = 30_000;

/// `answer`, or none where it doesn't come as soon as a phone's would.
const inTime = (answer: Promise<KeyStoreAnswer>) =>
  Promise.race([answer, new Promise<KeyStoreAnswer>((resolve) => setTimeout(resolve, WAIT_MS, { error: "later" }))]);

export function electron(desktop: DesktopBridge): Platform {
  return {
    name: "electron",
    inApp: true,
    inPhoneApp: false,
    async askKeyStore(call, bytes) {
      // Only the word: a mark behind it is as it is.
      if (call.startsWith("mend")) {
        return desktop.mend(call.slice(4).replace(/^\w+/, (word) => word.toLowerCase()) as Parameters<DesktopBridge["mend"]>[0]);
      }
      if (call === "freeSpace") return inTime(desktop.freeSpace());
      if (call === "keyStore") return desktop.keyStore();
      return call === "sealKey" ? desktop.sealKey(bytes!) : desktop.openKey(bytes!);
    },
  };
}
