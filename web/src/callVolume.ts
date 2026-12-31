// How loud each person in a call plays on this device, set from their
// menu and kept on this device by their identity, and the playing of one
// person's voice at that volume.

import { localSettings } from "./localSettings";
import { CALL_VOLUMES } from "./shared/storageNames";

export interface PersonVolume {
  /// 0 to 2: silent to twice as loud.
  volume: number;
  /// Muted on this device only; their volume is kept for unmuting.
  muted: boolean;
}

export const MAX_VOLUME = 2;
const DEFAULT: PersonVolume = { volume: 1, muted: false };
/// Older choices are dropped past this many people.
const KEPT = 500;
const IDENTITY = /^[0-9a-f]{1,256}$/;

const store = localSettings<Record<string, PersonVolume>>(CALL_VOLUMES, (saved) => {
  const kept: Record<string, PersonVolume> = {};
  if (!saved || typeof saved !== "object") return kept;
  for (const [identity, value] of Object.entries(saved as Record<string, unknown>).slice(-KEPT)) {
    const v = value as Partial<Record<keyof PersonVolume, unknown>> | null;
    if (!IDENTITY.test(identity) || !v || typeof v !== "object") continue;
    const volume = typeof v.volume === "number" && Number.isFinite(v.volume) ? Math.min(MAX_VOLUME, Math.max(0, v.volume)) : 1;
    kept[identity] = { volume, muted: v.muted === true };
  }
  return kept;
});

/// People never heard, whatever their volume: those blocked (Blocking.tsx).
let silenced: ReadonlySet<string> = new Set();
const onSilence = new Set<() => void>();

export function silence(people: ReadonlySet<string>) {
  if (people === silenced) return;
  silenced = people;
  for (const listener of onSilence) listener();
}

export const isSilenced = (identity: string | null | undefined): boolean => !!identity && silenced.has(identity);

export function personVolume(identity: string | null): PersonVolume {
  const chosen = (identity && store.get()[identity]) || DEFAULT;
  return isSilenced(identity) ? { ...chosen, muted: true } : chosen;
}

/// Changes how `identity` plays here.
export function setPersonVolume(identity: string, change: Partial<PersonVolume>) {
  if (!IDENTITY.test(identity)) return;
  const next = { ...personVolume(identity), ...change };
  next.volume = Math.min(MAX_VOLUME, Math.max(0, next.volume));
  // Moved to the end, so the people whose choices changed longest ago
  // are the ones dropped past KEPT.
  const { [identity]: _, ...others } = store.get();
  store.replace({ ...others, [identity]: next });
}

export const usePersonVolumes = store.use;
export function onPersonVolumes(listener: () => void): () => void {
  onSilence.add(listener);
  const stop = store.subscribe(listener);
  return () => {
    onSilence.delete(listener);
    stop();
  };
}

/// One person's voice, played through its media element up to full volume
/// and through a gain node above it, since an element can't play louder.
/// Muted, the element is muted (and any gain is 0), so whether it plays
/// stays as plain to see as before.
export class Playback {
  private boost: { source: MediaStreamAudioSourceNode; gain: GainNode } | null = null;

  constructor(
    readonly element: HTMLMediaElement,
    private track: MediaStreamTrack,
    /// The call's audio context, made on first use.
    private context: () => AudioContext,
  ) {}

  /// Plays at `volume` (0 to 2) while `audible`, else not at all.
  set(audible: boolean, volume: number) {
    if (volume <= 1) {
      this.unboost();
      this.element.volume = volume;
      this.element.muted = !audible || volume === 0;
      return;
    }
    // The element stays attached and muted: Chrome feeds a remote track
    // to Web Audio only while a media element plays it.
    this.element.muted = true;
    this.element.volume = 1;
    if (!this.boost) {
      const context = this.context();
      const source = context.createMediaStreamSource(new MediaStream([this.track]));
      const gain = context.createGain();
      gain.gain.value = 0;
      source.connect(gain).connect(context.destination);
      this.boost = { source, gain };
      // Raised from a slider, a click the browser lets start sound.
      if (context.state !== "running") void context.resume().catch(() => undefined);
    }
    this.boost.gain.gain.value = audible ? volume : 0;
  }

  stop() {
    this.unboost();
    this.element.remove();
  }

  private unboost() {
    if (!this.boost) return;
    this.boost.gain.gain.value = 0;
    this.boost.source.disconnect();
    this.boost.gain.disconnect();
    this.boost = null;
  }
}
