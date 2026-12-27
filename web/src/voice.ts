// This device's voice settings: keys that mute the microphone or hold it
// open, how much background noise is removed before anyone hears it,
// which microphone, speaker and camera calls use, and how good the sound
// and shared screens it sends are. Kept on this device only.

import { localSettings } from "./localSettings";

/// Off: the microphone as it is. Standard: the browser's own noise
/// suppression. Strong: RNNoise, a small neural network run on this
/// device (noise.ts), in place of the browser's.
export type NoiseSuppression = "off" | "standard" | "strong";

/// Voice activity: the microphone sends whenever unmuted. Push to talk:
/// only while the talk key is held.
export type VoiceMode = "voice" | "ptt";

/// The Opus bitrate the microphone is sent at, all the time (callSound.ts).
/// Below some 80 kbps Opus codes speech and other sounds in two ways, which
/// can be told apart from outside; 96 leaves room for a phone's slower
/// encoder and for lost packets, both of which move that point up. So "low"
/// is sent only where all can open it sealed (callSaving.ts).
/// Named as they are stored: up to 0.13 there was "standard" too, at 64.
export type AudioQuality = "low" | "high" | "max";
export const AUDIO_BITRATE: Record<AudioQuality, number> = { low: 24_000, high: 96_000, max: 128_000 };

/// What a shared screen is captured and sent as. "source" keeps the
/// screen's own size.
export type ScreenQuality = "720p60" | "1080p30" | "1080p60" | "source";

export interface VoiceSettings {
  /// The mute key (see `parseHotkey`), or null for none.
  muteKey: string | null;
  noise: NoiseSuppression;
  mode: VoiceMode;
  /// The push-to-talk key (see `parseHotkey`), or null for none.
  talkKey: string | null;
  /// Device ids from `enumerateDevices`, or null for the system's default.
  microphone: string | null;
  speaker: string | null;
  camera: string | null;
  quality: AudioQuality;
  screen: ScreenQuality;
}

export const DEFAULT_VOICE: VoiceSettings = {
  muteKey: null,
  noise: "standard",
  mode: "voice",
  talkKey: null,
  microphone: null,
  speaker: null,
  camera: null,
  quality: "high",
  screen: "1080p30",
};

/// After the talk key is let go, the microphone stays open this long, so
/// the end of the last word is still sent.
export const TALK_RELEASE_MS = 200;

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

function oneOf<T extends string>(value: unknown, allowed: readonly T[], fallback: T): T {
  return allowed.includes(value as T) ? (value as T) : fallback;
}

/// A device id as browsers give them: an opaque string, kept short.
function deviceId(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 && value.length <= 256 ? value : null;
}

function hotkey(value: unknown): string | null {
  return typeof value === "string" && parseHotkey(value) ? value : null;
}

const store = localSettings<VoiceSettings>("moose.voice", (saved) => {
  const s = (saved ?? {}) as Partial<Record<keyof VoiceSettings, unknown>>;
  return {
    muteKey: hotkey(s.muteKey),
    noise: oneOf(s.noise, ["off", "standard", "strong"], DEFAULT_VOICE.noise),
    mode: oneOf(s.mode, ["voice", "ptt"], DEFAULT_VOICE.mode),
    talkKey: hotkey(s.talkKey),
    microphone: deviceId(s.microphone),
    speaker: deviceId(s.speaker),
    camera: deviceId(s.camera),
    quality: oneOf(s.quality, ["low", "high", "max"], DEFAULT_VOICE.quality),
    screen: oneOf(s.screen, ["720p60", "1080p30", "1080p60", "source"], DEFAULT_VOICE.screen),
  };
});

/// Captures by `ask` on the device chosen, or on the system's default while
/// that isn't connected. It is asked for as the only one that will do: one
/// merely preferred Chromium passes over for the default.
export async function onDevice<T>(chosen: string | null, ask: (deviceId?: { exact: string }) => Promise<T>): Promise<T> {
  if (!chosen) return ask();
  try {
    return await ask({ exact: chosen });
  } catch (e) {
    if (!["OverconstrainedError", "NotFoundError"].includes((e as Error).name)) throw e;
    return ask();
  }
}

export const voiceSettings = store.get;
export const setVoiceSettings = store.set;
export const useVoiceSettings = store.use;
export const onVoiceSettings = store.subscribe;
