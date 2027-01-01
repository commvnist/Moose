// The keys that act on the call this device is in, set in Settings.

import { useEffect } from "react";
import type { Calls } from "./call";
import { platform } from "./platform";
import { hotkeyOf, parseHotkey, useVoiceSettings } from "./voice";

/// The mute key (Settings), while this device is in a call: across the
/// whole computer in the desktop app, else while the page has the focus.
export function useMuteKey(calls: Calls, inCall: boolean) {
  const { muteKey } = useVoiceSettings();
  const key = inCall ? muteKey : null;
  useEffect(() => {
    return platform.onMuteKey(() => calls.toggleMuted()) ?? undefined;
  }, []);
  useEffect(() => {
    const held = platform.setMuteKey(key);
    if (held) {
      void held.then((ok) => {
        if (!ok && key) console.error(`the system refused the mute key ${key}: another app may hold it`);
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

/// Push to talk, while this device is in a call and the setting chooses
/// it: holding the talk key sends the microphone, letting go stops it
/// (a moment later, see `Calls.setTalking`). It works while the page has
/// the focus, in the desktop app too: the system tells apps of a global
/// key's press but not of its release. Leaving the page lets go.
export function useTalkKey(calls: Calls, inCall: boolean) {
  const { mode, talkKey } = useVoiceSettings();
  const key = inCall && mode === "ptt" ? talkKey : null;
  useEffect(() => {
    const hotkey = key ? parseHotkey(key) : null;
    if (!key || !hotkey) return;
    let held = false;
    const release = () => {
      if (!held) return;
      held = false;
      calls.setTalking(false);
    };
    const onDown = (e: globalThis.KeyboardEvent) => {
      if (hotkeyOf(e) !== key) return;
      e.preventDefault();
      if (held) return;
      held = true;
      calls.setTalking(true);
    };
    // Letting go of the key or of any modifier it needs.
    const onUp = (e: globalThis.KeyboardEvent) => {
      const part =
        e.code === hotkey.code ||
        (hotkey.ctrl && e.key === "Control") ||
        (hotkey.alt && e.key === "Alt") ||
        (hotkey.shift && e.key === "Shift") ||
        (hotkey.meta && e.key === "Meta");
      if (part) release();
    };
    const onHidden = () => {
      if (document.visibilityState === "hidden") release();
    };
    addEventListener("keydown", onDown);
    addEventListener("keyup", onUp);
    addEventListener("blur", release);
    document.addEventListener("visibilitychange", onHidden);
    return () => {
      removeEventListener("keydown", onDown);
      removeEventListener("keyup", onUp);
      removeEventListener("blur", release);
      document.removeEventListener("visibilitychange", onHidden);
      release();
    };
  }, [key, calls]);
}
