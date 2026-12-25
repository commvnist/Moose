import { useEffect } from "react";
import { desktop } from "./desktop";
import type { LockState } from "./protocol";
import { client } from "./session";
import { LOCK_CHANGED } from "./Settings";

/// Tells the desktop app whether it may end and open again by itself while
/// nobody looks, to install an update: not while the page is `busy` (a call,
/// messages or files on their way), nor where opening asks for a PIN or a
/// passkey, as no messages would come until somebody typed it.
export function useRestartable(busy: boolean) {
  useEffect(() => {
    if (!desktop?.restartable) return;
    let left = false;
    const say = () =>
      void client.request<LockState>({ op: "lockState" }).then(
        ({ asks }) => left || desktop!.restartable!(!busy && !asks, busy),
        () => left || desktop!.restartable!(false, busy),
      );
    desktop.restartable(false, busy);
    say();
    addEventListener(LOCK_CHANGED, say);
    return () => {
      left = true;
      removeEventListener(LOCK_CHANGED, say);
      desktop!.restartable!(false, busy);
    };
  }, [busy]);
}
