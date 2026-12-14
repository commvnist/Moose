// The app's sound effects, drawn with Web Audio as they play: there are no
// sound files to load or license. Each is short and quiet, and the person
// can turn them off (and the ring apart from them) in Settings.

import { useSyncExternalStore } from "react";

export type Sound =
  | "messageIn"
  | "messageOut"
  | "callJoin"
  | "callLeave"
  | "peerJoin"
  | "peerLeave"
  | "mute"
  | "unmute"
  | "deafen"
  | "undeafen";

export interface SoundSettings {
  /// Messages, calls joined and left, mute and deafen.
  effects: boolean;
  /// The ring of an incoming call.
  ring: boolean;
}

const KEY = "comvoip.sounds";
const DEFAULTS: SoundSettings = { effects: true, ring: true };

function read(): SoundSettings {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "null") as Partial<SoundSettings> | null;
    return {
      effects: typeof saved?.effects === "boolean" ? saved.effects : DEFAULTS.effects,
      ring: typeof saved?.ring === "boolean" ? saved.ring : DEFAULTS.ring,
    };
  } catch {
    // Storage refused (a private window may) or a value not written here:
    // the defaults stand.
    return DEFAULTS;
  }
}

let settings = read();
const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  // Another tab of the app changed them.
  const onStorage = (e: StorageEvent) => {
    if (e.key !== KEY) return;
    settings = read();
    listener();
  };
  addEventListener("storage", onStorage);
  return () => {
    listeners.delete(listener);
    removeEventListener("storage", onStorage);
  };
}

export function soundSettings(): SoundSettings {
  return settings;
}

export function setSoundSettings(change: Partial<SoundSettings>) {
  settings = { ...settings, ...change };
  try {
    localStorage.setItem(KEY, JSON.stringify(settings));
  } catch {
    // Kept for this page only.
  }
  for (const listener of listeners) listener();
}

export function useSoundSettings(): SoundSettings {
  return useSyncExternalStore(subscribe, soundSettings);
}

let context: AudioContext | null = null;

/// One context for every sound, made at the first. A browser that hasn't yet
/// heard from the person here may keep it silent; nothing waits on it.
function audio(): AudioContext | null {
  if (typeof AudioContext === "undefined") return null;
  context ??= new AudioContext();
  if (context.state === "suspended") void context.resume().catch(() => undefined);
  return context;
}

/// One soft note: a sine with a quieter octave above it for warmth, rising
/// in 8 ms and dying away over `decay` seconds, starting `at` seconds from
/// `start`, into `out`.
function note(
  ctx: AudioContext,
  start: number,
  frequency: number,
  at: number,
  decay: number,
  peak: number,
  out: AudioNode = ctx.destination,
) {
  const t = start + at;
  const gain = ctx.createGain();
  gain.gain.setValueAtTime(0, t);
  gain.gain.linearRampToValueAtTime(peak, t + 0.008);
  gain.gain.exponentialRampToValueAtTime(0.0001, t + decay);
  gain.connect(out);
  for (const [multiple, level] of [
    [1, 1],
    [2, 0.12],
  ]) {
    const tone = ctx.createOscillator();
    tone.type = "sine";
    tone.frequency.value = frequency * multiple;
    const partial = ctx.createGain();
    partial.gain.value = level;
    tone.connect(partial).connect(gain);
    tone.start(t);
    tone.stop(t + decay + 0.05);
  }
}

// Notes, in hertz.
const C5 = 523.25;
const D5 = 587.33;
const E5 = 659.25;
const G5 = 783.99;
const A5 = 880;
const B5 = 987.77;
const C6 = 1046.5;
const E6 = 1318.51;

/// Each sound as notes: [frequency, offset in seconds, decay in seconds].
const SCORES: Record<Sound, { notes: [number, number, number][]; level: number }> = {
  messageIn: { notes: [[A5, 0, 0.35], [E6, 0.085, 0.5]], level: 0.07 },
  messageOut: { notes: [[G5, 0, 0.12], [C6, 0.045, 0.16]], level: 0.035 },
  callJoin: { notes: [[C5, 0, 0.3], [E5, 0.09, 0.3], [G5, 0.18, 0.5]], level: 0.07 },
  callLeave: { notes: [[G5, 0, 0.3], [E5, 0.09, 0.3], [C5, 0.18, 0.5]], level: 0.07 },
  peerJoin: { notes: [[D5, 0, 0.25], [A5, 0.08, 0.4]], level: 0.05 },
  peerLeave: { notes: [[A5, 0, 0.25], [D5, 0.08, 0.4]], level: 0.05 },
  mute: { notes: [[E5, 0, 0.12], [C5, 0.06, 0.16]], level: 0.05 },
  unmute: { notes: [[C5, 0, 0.12], [E5, 0.06, 0.16]], level: 0.05 },
  deafen: { notes: [[G5, 0, 0.12], [D5, 0.06, 0.2]], level: 0.05 },
  undeafen: { notes: [[D5, 0, 0.12], [G5, 0.06, 0.2]], level: 0.05 },
};

const last = new Map<Sound, number>();

/// Plays `sound` unless effects are off. A sound asked for again within
/// 400 ms is dropped, so a burst of messages chimes once.
export function play(sound: Sound) {
  if (!settings.effects) return;
  const now = performance.now();
  if (now - (last.get(sound) ?? -Infinity) < 400) return;
  last.set(sound, now);
  const ctx = audio();
  if (!ctx) return;
  const { notes, level } = SCORES[sound];
  for (const [frequency, at, decay] of notes) note(ctx, ctx.currentTime, frequency, at, decay, level);
}

/// A gentle four-note ring, every three seconds, until the returned stop is
/// called, which silences at once the notes already scheduled. It stays
/// quiet while the ring is turned off.
export function startRing(): () => void {
  const ctx = audio();
  if (!ctx) return () => undefined;
  // Every note of the ring goes through this, so cutting it cuts them all.
  const out = ctx.createGain();
  out.connect(ctx.destination);
  const ring = () => {
    if (!settings.ring) return;
    const t = ctx.currentTime;
    [E5, G5, B5, G5].forEach((f, i) => note(ctx, t, f, i * 0.16, 0.55, 0.06, out));
    [E5, G5, B5, G5].forEach((f, i) => note(ctx, t, f, 0.9 + i * 0.16, 0.55, 0.045, out));
  };
  ring();
  const timer = setInterval(ring, 3000);
  return () => {
    clearInterval(timer);
    out.disconnect();
  };
}
