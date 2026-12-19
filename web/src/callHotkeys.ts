// The keys that act on the call this device is in, set in Settings.

import { useEffect } from "react";
import type { Calls } from "./call";
import { desktop } from "./desktop";
import { hotkeyOf, useVoiceSettings } from "./voice";

/// The mute key (Settings), while this device is in a call: across the
/// whole computer in the desktop app, else while the page has the focus.
export function useMuteKey(calls: Calls, inCall: boolean) {
  const { muteKey } = useVoiceSettings();
  const key = inCall ? muteKey : null;
  useEffect(() => {
    return desktop?.onMuteKey(() => calls.toggleMuted());
  }, []);
  useEffect(() => {
    if (desktop) {
      void desktop.setMuteKey(key).then((held) => {
        if (!held && key) console.error(`the system refused the mute key ${key}: another app may hold it`);
      });
      return;
    }
    if (!key) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.repeat || hotkeyOf(e) !== key) return;
      e.preventDefault();
      calls.toggleMuted();
    };
    addEventListener("keydown", onKey);
    return () => removeEventListener("keydown", onKey);
  }, [key]);
}
