// The page's way to the system's key store: the platform port (platform/)
// wraps the desktop app's bridge or the Android app's. Neither can be
// reached from the worker, which asks through the page (client.ts). The
// website has none.

import { useSyncExternalStore } from "react";
import { heardOfMending, setFree } from "./shared/disk";
import type { KeyStoreAnswer, KeyStoreCall } from "./shared/keyStore";
import { platform } from "./platform/index";

/// Whether this is one of the apps, not the website.
export const inApp = platform.inApp;

/// Whether this is the Android app, whose worker is handed its files (given.ts).
export const inPhoneApp = platform.inPhoneApp;

const answerOf = (call: KeyStoreCall, bytes?: Uint8Array): Promise<KeyStoreAnswer> => platform.askKeyStore(call, bytes);

/// The person's word that what a full disk broke is to be opened though it
/// couldn't be mended: the next start does.
export const openAnyway = () => answerOf("mendAnyway").catch(() => undefined);

/// The copy the app keeps of what was stored here after a full disk or a damage:
/// when it was made, and when it goes by itself at the earliest, where that is
/// known. `healthy`: nothing in it was damaged. `going`: one was to be deleted
/// and is still there; without `made` there is no other.
export interface DamagedCopy {
  made?: number;
  until?: number;
  healthy?: boolean;
  going?: boolean;
}
/// Null where there is none, "unknown" where the app can't tell just now.
export const damagedCopy = (): Promise<DamagedCopy | "unknown" | null> =>
  answerOf("mendKept").then(
    ({ kept, made, until, healthy, going, error }) => (kept ? { made, until, healthy, going } : error && error !== "none" ? "unknown" : null),
    () => "unknown",
  );

/// Deletes it, and nothing else. Answers whether it is gone.
export const deleteCopy = () => answerOf("mendDrop").then(({ kept, error }) => !kept && !error, () => false);

/// The calls that haven't been answered for a while: the system may be asking
/// the person for a password, so no time ends them.
let slow = 0;
const listeners = new Set<() => void>();
const SLOW_MS = 1_500;

/// Asks the system. Never throws.
export async function askKeyStore(call: KeyStoreCall, bytes?: Uint8Array): Promise<KeyStoreAnswer> {
  let counted = false;
  const count = (by: number) => {
    counted = by > 0;
    slow += by;
    for (const listener of listeners) listener();
  };
  const timer = call === "freeSpace" || call.startsWith("mend") ? undefined : setTimeout(() => count(1), SLOW_MS);
  let answer: KeyStoreAnswer = { error: "later" };
  try {
    return (answer = await answerOf(call, bytes));
  } catch (error) {
    console.error("moose: the system's key store failed:", error);
    return answer;
  } finally {
    if (call === "mendStart" || call === "mendKeep" || call === "mendAgain") heardOfMending(answer.error);
    clearTimeout(timer);
    if (counted) count(-1);
  }
}

// The page writes little by itself, but that may find the disk full too.
if (typeof document !== "undefined") {
  setFree(async () => {
    const { bytes, error } = await askKeyStore("freeSpace");
    return error === "none" ? undefined : typeof bytes === "number" && bytes >= 0 ? bytes : null;
  });
}

/// Whether the app waits for the system's key store.
export function useKeyStoreSlow(): boolean {
  return useSyncExternalStore(
    (changed) => {
      listeners.add(changed);
      return () => listeners.delete(changed);
    },
    () => slow > 0,
  );
}
