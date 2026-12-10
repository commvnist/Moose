// The page's side of a call: LiveKit's room, which needs WebRTC and so
// can't run in the worker, fed with the frame keys the worker's engine
// derives from the call's MLS group.
//
// Each member's frames are encrypted under its own key, set per device in
// LiveKit's keyring at slot `epoch mod 16`. LiveKit can't delete a key, so
// keys this device should no longer hold are overwritten with random ones.

import {
  BaseKeyProvider,
  Room,
  RoomEvent,
  Track,
  createKeyMaterialFromBuffer,
  type RemoteTrack,
  type RemoteParticipant,
} from "livekit-client";
import type { Client } from "./client";
import type { CallEvent } from "./protocol";

const SLOTS = 16;
/// A sender moves to a new epoch's key this long after a commit that
/// removes no one, so receivers that apply it a moment later still hear it.
const OWN_KEY_DELAY_MS = 1_000;
/// Receivers keep the previous epoch's keys this long after a commit.
const OLD_KEYS_KEPT_MS = 5_000;
/// Decoded audio louder than this (RMS of samples in -1..1) shows a
/// participant as speaking.
const SPEAKING_LEVEL = 0.01;

export interface CallParticipant {
  device: string;
  /// The member's hex identity, once the call's group names the device.
  identity: string | null;
  /// In LiveKit's room but not yet in the call's group: hears and is
  /// heard by no one until added.
  joining: boolean;
  /// Audio decoded from it is audible now.
  speaking: boolean;
  me: boolean;
}

export interface CallState {
  where: string;
  channel: number;
  title: string;
  status: "connecting" | "connected";
  muted: boolean;
  deafened: boolean;
  /// Every track in the room, this device's own included, is published
  /// end-to-end encrypted (null before any is).
  encrypted: boolean | null;
  participants: CallParticipant[];
}

class FrameKeys extends BaseKeyProvider {
  constructor() {
    // No ratcheting: keys come only from the call's group.
    super({ sharedKey: false, ratchetWindowSize: 0, keyringSize: SLOTS });
  }

  async put(device: string, slot: number, key: Uint8Array) {
    const copy = new Uint8Array(key);
    this.onSetEncryptionKey(await createKeyMaterialFromBuffer(copy.buffer), device, slot);
  }

  /// Overwrites `device`'s slots, all but `keep`, with random keys.
  async scrub(device: string, keep: number | null = null) {
    for (let slot = 0; slot < SLOTS; slot++) {
      if (slot !== keep) await this.put(device, slot, crypto.getRandomValues(new Uint8Array(16)));
    }
  }
}

function unb64(text: string): Uint8Array {
  const plain = text.replace(/-/g, "+").replace(/_/g, "/");
  return Uint8Array.from(atob(plain + "=".repeat((4 - (plain.length % 4)) % 4)), (c) => c.charCodeAt(0));
}

interface Live {
  state: CallState;
  room: Room | null;
  keys: FrameKeys;
  /// The latest epoch's keys by device, and its number.
  current: Map<string, { slot: number; key: Uint8Array; identity: string }>;
  epoch: number;
  audio: AudioContext;
  meters: Map<string, { analyser: AnalyserNode; element: HTMLMediaElement }>;
  meterTimer: ReturnType<typeof setInterval> | null;
  timers: ReturnType<typeof setTimeout>[];
}

export class Calls {
  private live: Live | null = null;
  private listeners = new Set<() => void>();
  private error: string | null = null;

  constructor(private client: Client) {
    client.onCall((where, event) => void this.event(where, event));
    addEventListener("pagehide", () => void this.leave());
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  snapshot = (): { call: CallState | null; error: string | null } => this.view;
  private view: { call: CallState | null; error: string | null } = { call: null, error: null };

  private changed() {
    this.view = { call: this.live ? { ...this.live.state } : null, error: this.error };
    for (const listener of this.listeners) listener();
  }

  /// Joins `channel`'s call at `where` (a server's host or a
  /// conversation's key), leaving any other call first. Call from a click:
  /// audio playback needs the person's gesture.
  async join(where: string, channel: number, title: string, canSpeak: boolean) {
    await this.leave();
    this.error = null;
    this.live = {
      state: { where, channel, title, status: "connecting", muted: !canSpeak, deafened: false, encrypted: null, participants: [] },
      room: null,
      keys: new FrameKeys(),
      current: new Map(),
      epoch: 0,
      audio: new AudioContext(),
      meters: new Map(),
      meterTimer: null,
      timers: [],
    };
    this.changed();
    try {
      await this.client.request({ op: "joinCall", where, channel });
    } catch (e) {
      await this.end((e as Error).message);
    }
  }

  async leave() {
    const live = this.live;
    if (!live) return;
    await this.end(null);
    await this.client.request({ op: "leaveCall", where: live.state.where, channel: live.state.channel }).catch(() => {});
  }

  async setMuted(muted: boolean) {
    const live = this.live;
    if (!live?.room) return;
    await live.room.localParticipant.setMicrophoneEnabled(!muted);
    live.state.muted = muted;
    this.changed();
  }

  setDeafened(deafened: boolean) {
    const live = this.live;
    if (!live) return;
    live.state.deafened = deafened;
    for (const { element } of live.meters.values()) element.muted = deafened;
    this.changed();
    if (deafened && !live.state.muted) void this.setMuted(true);
  }

  private async end(message: string | null) {
    const live = this.live;
    if (!live) return;
    this.live = null;
    this.error = message;
    for (const t of live.timers) clearTimeout(t);
    if (live.meterTimer) clearInterval(live.meterTimer);
    for (const { element } of live.meters.values()) element.remove();
    await live.room?.disconnect().catch(() => {});
    await live.audio.close().catch(() => {});
    this.changed();
  }

  private async event(where: string, event: CallEvent) {
    const live = this.live;
    if (!live || live.state.where !== where || live.state.channel !== event.channel) return;
    switch (event.type) {
      case "callToken":
        await this.connect(live, event.url, event.token);
        break;
      case "callKeys":
        await this.keysChanged(live, event);
        break;
      case "callUnentitled":
        // Hear nothing more from them, and send nothing anyone can read
        // under the current key, until the group drops them.
        for (const device of event.devices) await live.keys.scrub(device);
        if (live.room) await live.keys.scrub(live.room.localParticipant.identity);
        break;
      case "callLeft":
        await this.end(event.message);
        break;
    }
  }

  private async connect(live: Live, url: string, token: string) {
    const room = new Room({
      e2ee: {
        keyProvider: live.keys,
        worker: new Worker(new URL("livekit-client/e2ee-worker", import.meta.url), { type: "module" }),
      },
    });
    live.room = room;
    const report = () => {
      if (this.live !== live) return;
      const devices = [room.localParticipant.identity, ...room.remoteParticipants.keys()];
      void this.client.request({ op: "callRoom", where: live.state.where, channel: live.state.channel, devices });
      this.roster(live);
    };
    room
      .on(RoomEvent.ParticipantConnected, report)
      .on(RoomEvent.ParticipantDisconnected, (p: RemoteParticipant) => {
        live.meters.get(p.identity)?.element.remove();
        live.meters.delete(p.identity);
        report();
      })
      .on(RoomEvent.TrackSubscribed, (track: RemoteTrack, _pub, p: RemoteParticipant) => {
        if (track.kind === Track.Kind.Audio) this.listen(live, p.identity, track);
        this.roster(live);
      })
      .on(RoomEvent.ParticipantEncryptionStatusChanged, () => this.roster(live))
      .on(RoomEvent.LocalTrackPublished, () => this.roster(live))
      .on(RoomEvent.TrackPublished, () => this.roster(live))
      .on(RoomEvent.Disconnected, () => {
        if (this.live === live) void this.end("The call ended: the connection to the call server was lost.");
      });
    try {
      await room.setE2EEEnabled(true);
      await room.connect(url, token);
    } catch (e) {
      if (this.live === live) await this.end(`Can't reach the call server: ${(e as Error).message}`);
      return;
    }
    if (this.live !== live) {
      await room.disconnect();
      return;
    }
    live.state.status = "connected";
    // Keys that came before the room: this device's own among them.
    for (const [device, k] of live.current) await live.keys.put(device, k.slot, k.key);
    report();
    if (!live.state.muted) {
      await room.localParticipant.setMicrophoneEnabled(true).catch(() => {
        live.state.muted = true;
        this.error = "Your microphone isn't available. You can still listen.";
      });
    }
    live.meterTimer = setInterval(() => this.measure(live), 200);
    this.changed();
  }

  /// Plays a member's decoded audio and measures it, so the screen shows
  /// who is audible: frames this device can't decrypt play as silence.
  private listen(live: Live, device: string, track: RemoteTrack) {
    live.meters.get(device)?.element.remove();
    const element = track.attach();
    element.muted = live.state.deafened;
    element.hidden = true;
    document.body.append(element);
    const source = live.audio.createMediaStreamSource(new MediaStream([track.mediaStreamTrack]));
    const analyser = live.audio.createAnalyser();
    analyser.fftSize = 512;
    source.connect(analyser);
    live.meters.set(device, { analyser, element });
    void live.audio.resume();
  }

  private measure(live: Live) {
    if (this.live !== live) return;
    const samples = new Float32Array(512);
    let changed = false;
    for (const p of live.state.participants) {
      const meter = live.meters.get(p.device);
      let speaking = false;
      if (meter) {
        meter.analyser.getFloatTimeDomainData(samples);
        const rms = Math.sqrt(samples.reduce((sum, x) => sum + x * x, 0) / samples.length);
        speaking = rms > SPEAKING_LEVEL;
      }
      if (p.speaking !== speaking && !p.me) {
        p.speaking = speaking;
        changed = true;
      }
    }
    if (changed) this.changed();
  }

  private async keysChanged(live: Live, event: Extract<CallEvent, { type: "callKeys" }>) {
    const me = live.room?.localParticipant.identity ?? null;
    const epoch = ++live.epoch;
    const previous = live.current;
    live.current = new Map(event.keys.map((k) => [k.device, { slot: k.keyIndex, key: unb64(k.key), identity: k.identity }]));
    for (const device of event.removed) await live.keys.scrub(device);
    if (event.keys.length === 0) {
      // No group here now: hold no one's key, own included.
      for (const device of previous.keys()) await live.keys.scrub(device);
    }
    for (const [device, k] of live.current) {
      if (device !== me) await live.keys.put(device, k.slot, k.key);
    }
    const own = me ? live.current.get(me) : undefined;
    if (me && own) {
      const now = event.removed.length > 0 || !previous.has(me);
      const setOwn = () => {
        if (this.live === live && live.epoch === epoch) void live.keys.put(me, own.slot, own.key);
      };
      if (now) setOwn();
      else live.timers.push(setTimeout(setOwn, OWN_KEY_DELAY_MS));
    }
    live.timers.push(
      setTimeout(() => {
        if (this.live !== live || live.epoch !== epoch) return;
        void (async () => {
          for (const [device, k] of live.current) {
            if (device === me) continue;
            await live.keys.scrub(device, k.slot);
            await live.keys.put(device, k.slot, k.key);
          }
        })();
      }, OLD_KEYS_KEPT_MS),
    );
    this.roster(live);
  }

  /// The call's group says who is in the call; LiveKit's room adds who
  /// is still joining.
  private roster(live: Live) {
    const room = live.room;
    const me = room?.localParticipant.identity ?? null;
    const inRoom = new Set(room ? [room.localParticipant.identity, ...room.remoteParticipants.keys()] : []);
    const was = new Map(live.state.participants.map((p) => [p.device, p]));
    const devices = new Set([...live.current.keys(), ...inRoom]);
    const publishing = room
      ? [room.localParticipant, ...room.remoteParticipants.values()].filter((p) => p.trackPublications.size > 0)
      : [];
    live.state.encrypted = publishing.length === 0 ? null : publishing.every((p) => p.isEncrypted);
    live.state.participants = [...devices].map((device) => ({
      device,
      identity: live.current.get(device)?.identity ?? null,
      joining: !live.current.has(device),
      speaking: was.get(device)?.speaking ?? false,
      me: device === me,
    }));
    this.changed();
  }
}
