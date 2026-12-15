// This device's voice settings: a key that mutes and unmutes the
// microphone during a call, and how much background noise is removed
// before anyone hears it. Kept on this device only.

import { localSettings } from "./localSettings";

/// Off: the microphone as it is. Standard: the browser's own noise
/// suppression. Strong: RNNoise, a small neural network run on this
/// device (noise.ts), in place of the browser's.
export type NoiseSuppression = "off" | "standard" | "strong";

export interface VoiceSettings {
  /// The mute key (see `parseHotkey`), or null for none.
  muteKey: string | null;
  noise: NoiseSuppression;
}

export const DEFAULT_VOICE: VoiceSettings = { muteKey: null, noise: "standard" };

export interface Hotkey {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  meta: boolean;
  /// KeyboardEvent.code of the key pressed with them: a letter, a digit
  /// or a function key.
  code: string;
}

const MODIFIERS = ["Ctrl", "Alt", "Shift", "Meta"] as const;
const KEY = /^(Key[A-Z]|Digit[0-9]|F([1-9]|1[0-9]|2[0-4]))$/;

/// A hotkey as stored: modifiers in the order Ctrl, Alt, Shift, Meta, then
/// the key's code, joined by "+" ("Ctrl+Shift+KeyM", "F13"). A letter or
/// digit needs Ctrl or Meta, and Ctrl+Alt needs Meta too (Windows reports
/// AltGr as Ctrl+Alt; Option types on macOS), so the key never takes what
/// someone types; a function key may stand alone. Anything else is null.
/// The desktop app checks again by the same rule
/// (desktop/src/permissions.js `accelerator`).
export function parseHotkey(text: string): Hotkey | null {
  const parts = text.split("+");
  const code = parts.pop() ?? "";
  if (!KEY.test(code)) return null;
  const order = parts.map((p) => MODIFIERS.indexOf(p as (typeof MODIFIERS)[number]));
  if (order.some((i, n) => i < 0 || (n > 0 && i <= order[n - 1]))) return null;
  const hotkey = {
    ctrl: parts.includes("Ctrl"),
    alt: parts.includes("Alt"),
    shift: parts.includes("Shift"),
    meta: parts.includes("Meta"),
    code,
  };
  const typing = /^(Key|Digit)/.test(code) && !hotkey.meta && (!hotkey.ctrl || hotkey.alt);
  return typing ? null : hotkey;
}

export function hotkeyText(hotkey: Hotkey): string {
  return [...MODIFIERS.filter((m) => hotkey[m.toLowerCase() as "ctrl" | "alt" | "shift" | "meta"]), hotkey.code].join("+");
}

/// The hotkey a key press makes, if it may be one (see `parseHotkey`).
export function hotkeyOf(e: Pick<KeyboardEvent, "ctrlKey" | "altKey" | "shiftKey" | "metaKey" | "code">): string | null {
  const hotkey = { ctrl: e.ctrlKey, alt: e.altKey, shift: e.shiftKey, meta: e.metaKey, code: e.code };
  return parseHotkey(hotkeyText(hotkey)) ? hotkeyText(hotkey) : null;
}

/// A hotkey as people read it: "Ctrl + Shift + M".
export function hotkeyName(text: string): string {
  return text
    .split("+")
    .map((part) => part.replace(/^Key|^Digit/, ""))
    .join(" + ");
}

const store = localSettings<VoiceSettings>("comvoip.voice", (saved) => {
  const s = (saved ?? {}) as Partial<Record<keyof VoiceSettings, unknown>>;
  return {
    muteKey: typeof s.muteKey === "string" && parseHotkey(s.muteKey) ? s.muteKey : DEFAULT_VOICE.muteKey,
    noise: s.noise === "off" || s.noise === "standard" || s.noise === "strong" ? s.noise : DEFAULT_VOICE.noise,
  };
});

export const voiceSettings = store.get;
export const setVoiceSettings = store.set;
export const useVoiceSettings = store.use;
export const onVoiceSettings = store.subscribe;
