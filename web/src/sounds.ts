// The app's sound effects, drawn with Web Audio as they play: there are no
// sound files to load or license. Each is short and quiet, and the person
// can turn them off (and the ring apart from them) in Settings.

import { localSettings } from "./localSettings";
import { SOUNDS } from "./shared/storageNames";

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

const DEFAULTS: SoundSettings = { effects: true, ring: true };

const store = localSettings<SoundSettings>(SOUNDS, (saved) => {
  const s = (saved ?? {}) as Partial<Record<keyof SoundSettings, unknown>>;
  return {
    effects: typeof s.effects === "boolean" ? s.effects : DEFAULTS.effects,
    ring: typeof s.ring === "boolean" ? s.ring : DEFAULTS.ring,
  };
});

export const soundSettings = store.get;
export const setSoundSettings = store.set;
export const useSoundSettings = store.use;

let context: AudioContext | null = null;

/// One context for every sound, made at the first. A browser that hasn't yet
/// heard from the person here may keep it silent, and Safari one that a phone
/// call interrupted; nothing waits on it.
function audio(): AudioContext | null {
  if (typeof AudioContext === "undefined") return null;
  context ??= new AudioContext();
  if (context.state !== "running") void context.resume().catch(() => undefined);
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
  if (!soundSettings().effects) return;
  const now = performance.now();
  if (now - (last.get(sound) ?? -Infinity) < 400) return;
  last.set(sound, now);
  afterFrame(() => {
    const ctx = audio();
    if (!ctx) return;
    const { notes, level } = SCORES[sound];
    for (const [frequency, at, decay] of notes) note(ctx, ctx.currentTime, frequency, at, decay, level);
  });
}

/// Runs `then` once what the sound belongs to is on the screen: opening
/// the sound device holds the page for some 60 ms. A hidden page draws no
/// frame to wait for.
function afterFrame(then: () => void) {
  if (document.hidden) then();
  else requestAnimationFrame(() => setTimeout(then));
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
    if (!soundSettings().ring) return;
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
