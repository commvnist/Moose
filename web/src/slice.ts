// One thing the screen holds, for the many that show it: a row for each of
// thousands of members asks for the same. The screen is looked at once each
// time it changes, and they hear of it only when what they show did.

import { useSyncExternalStore } from "react";
import { client } from "./session";

/// The hook that gives what `read` finds in the newest screen. `read` gives
/// the same object for as long as it says the same.
export function sliceOf<T>(read: () => T): () => T {
  const listeners = new Set<() => void>();
  let last: T;
  let end: (() => void) | null = null;
  const subscribe = (listener: () => void) => {
    if (!end) {
      last = read();
      end = client.subscribeScreen(() => {
        const now = read();
        if (Object.is(now, last)) return;
        last = now;
        for (const each of [...listeners]) each();
      });
    }
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
      if (listeners.size > 0) return;
      end?.();
      end = null;
    };
  };
  return () => useSyncExternalStore(subscribe, read);
}
