import { useEffect } from "react";
import { desktop } from "./desktop";
import type { LockState } from "./protocol";
import { client } from "./session";
import { LOCK_CHANGED } from "./Settings";

/// Tells the desktop app whether it may end and open again by itself while
/// nobody looks, to install an update: not in a `call`, nor while it `sends`
/// (messages or files on their way, also those that failed), nor where opening
/// asks for a PIN or a passkey, as no messages would come until somebody typed
/// it. What the person asks for waits for the end of a call alone.
export function useRestartable(call: boolean, sends: boolean) {
  const busy = call || sends;
  useEffect(() => {
    if (!desktop?.restartable) return;
    let left = false;
    const say = () =>
      void client.request<LockState>({ op: "lockState" }).then(
        ({ asks }) => left || desktop!.restartable!(!busy && !asks, busy, call),
        () => left || desktop!.restartable!(false, busy, call),
      );
    desktop.restartable(false, busy, call);
    say();
    addEventListener(LOCK_CHANGED, say);
    return () => {
      left = true;
      removeEventListener(LOCK_CHANGED, say);
      desktop!.restartable!(false, busy, call);
    };
  }, [busy, call]);
}
