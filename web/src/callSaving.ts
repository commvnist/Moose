// "Less data", the lowest sound quality (voice.ts). At its bitrate a sound
// packet's first byte would tell who speaks, so it is used only while
// everyone in the call has an app that opens sealed packets (callSound.ts).
// Someone's app that can't hears them as at Standard.

import type { Room } from "livekit-client";
import type { Form } from "./callSound";
import { AUDIO_BITRATE, type AudioQuality } from "./voice";

/// A packet leaves each so many milliseconds while data is saved: half as
/// many as usual, since what is sent around each weighs more than the sound.
const SAVING_PTIME = 40;
/// Data is saved again only this long after the last one who couldn't open
/// it left: the microphone is published anew for it, which others hear.
export const SAVING_AFTER_MS = 10_000;

/// Whether everyone else in `room` has an app that opens sealed packets, as
/// their servers say. One that lies makes them hear nothing, or costs data.
export const allOpen = (room: Pick<Room, "remoteParticipants">): boolean =>
  [...room.remoteParticipants.values()].every((p) => p.attributes?.["sealed"] === "1");

/// How the microphone is sent in one call.
export class Saving {
  /// Whether it is sent sealed, at the low bitrate.
  on = false;
  /// Whether it was since it was last published: the encoder may still work
  /// at the low bitrate then.
  private was = false;

  constructor(private tell: (form: Form) => void) {}

  get ptime(): number | null {
    return this.on || this.was ? SAVING_PTIME : null;
  }

  bitrate(quality: AudioQuality): number {
    return quality === "low" && !this.on ? AUDIO_BITRATE.high : AUDIO_BITRATE[quality];
  }

  /// Before the microphone is published.
  publish(on: boolean) {
    this.on = this.was = on;
    this.tell({ kind: "form", sealed: on, strict: false });
  }

  /// Someone is there who can't open it, or more data was chosen.
  stop() {
    this.on = false;
    this.tell({ kind: "form", sealed: false, strict: this.was });
  }
}
