// The page's side of a call: LiveKit's room, which needs WebRTC and so
// can't run in the worker, fed with the frame keys the worker's engine
// derives from the call's MLS group.
//
// Each member's frames are encrypted under its own key, set per device in
// LiveKit's keyring at slot `epoch mod 16`; see callKeys.ts for when.

import {
  BaseKeyProvider,
  Room,
  RoomEvent,
  Track,
  createKeyMaterialFromBuffer,
  type RemoteTrack,
  type RemoteParticipant,
} from "livekit-client";
import { KeySchedule, SLOTS, type Keyring } from "./callKeys";
import type { Client } from "./client";
import type { CallEvent } from "./protocol";
/// Decoded audio louder than this (RMS of samples in -1..1, over one
/// measuring interval) shows a participant as speaking.
const SPEAKING_LEVEL = 0.01;
const MEASURE_MS = 200;
/// A participant shows as speaking this long after the last loud sample,
/// so the sign doesn't flicker between words.
export const SPEAKING_HOLD_MS = 800;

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
  /// Its camera, while it shows one this device can play: for another
  /// device, decrypted with the call's keys.
  video: MediaStreamTrack | null;
}

export interface CallState {
  where: string;
  channel: number;
  title: string;
  status: "connecting" | "connected";
  /// The channel lets this member speak.
  canSpeak: boolean;
  /// The channel lets this member show video.
  canVideo: boolean;
  /// This device's camera is on.
  camera: boolean;
  muted: boolean;
  deafened: boolean;
  /// Every track in the room, this device's own included, is published
  /// end-to-end encrypted (null before any is).
  encrypted: boolean | null;
  participants: CallParticipant[];
}

class FrameKeys extends BaseKeyProvider implements Keyring {
  constructor() {
    // No ratcheting: keys come only from the call's group.
    super({ sharedKey: false, ratchetWindowSize: 0, keyringSize: SLOTS });
  }

  async put(device: string, slot: number, key: Uint8Array) {
    const copy = new Uint8Array(key);
    this.onSetEncryptionKey(await createKeyMaterialFromBuffer(copy.buffer), device, slot);
  }
}

/// What measures one participant's decoded audio: the energy WebRTC
/// reports for what it decoded (frames this device can't decrypt are
/// dropped, and the gap they leave is near silent). It is read from the
/// receiver's statistics rather than a Web Audio graph, whose source node
/// can go silent once the page lets it be collected.
interface Meter {
  track: RemoteTrack;
  element: HTMLMediaElement;
  /// totalAudioEnergy and totalSamplesDuration at the last reading.
  energy: number | null;
  duration: number;
  loudAt: number;
}

interface Live {
  state: CallState;
  room: Room | null;
  provider: FrameKeys;
  keys: KeySchedule;
  meters: Map<string, Meter>;
  meterTimer: ReturnType<typeof setInterval> | null;
  measuring: boolean;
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
  async join(where: string, channel: number, title: string, canSpeak: boolean, canVideo: boolean) {
    await this.leave();
    this.error = null;
    const provider = new FrameKeys();
    const live: Live = {
      state: {
        where,
        channel,
        title,
        status: "connecting",
        canSpeak,
        canVideo,
        camera: false,
        muted: !canSpeak,
        deafened: false,
        encrypted: null,
        participants: [],
      },
      room: null,
      provider,
      keys: new KeySchedule(
        provider,
        () => live.room?.localParticipant.identity ?? null,
        (error) => {
          console.error("a call key couldn't be set or overwritten; leaving the call", error);
          if (this.live === live) void this.end("The call ended: this device couldn't update the call's encryption keys.");
        },
      ),
      meters: new Map(),
      meterTimer: null,
      measuring: false,
    };
    this.live = live;
    this.changed();
    try {
      await this.client.request({ op: "joinCall", where, channel });
    } catch (e) {
      await this.end((e as Error).message);
    }
  }

  async leave() {
    await this.end(null);
  }

  async setMuted(muted: boolean) {
    const live = this.live;
    if (!live?.room || (!muted && !live.state.canSpeak)) return;
    try {
      await live.room.localParticipant.setMicrophoneEnabled(!muted);
      live.state.muted = muted;
    } catch {
      this.error = "Your microphone isn't available.";
    }
    this.changed();
  }

  async setCamera(on: boolean) {
    const live = this.live;
    if (!live?.room || (on && !live.state.canVideo)) return;
    try {
      await live.room.localParticipant.setCameraEnabled(on);
      live.state.camera = on;
    } catch {
      this.error = "Your camera isn't available.";
    }
    this.roster(live);
  }

  setDeafened(deafened: boolean) {
    const live = this.live;
    if (!live) return;
    live.state.deafened = deafened;
    for (const { element } of live.meters.values()) element.muted = deafened;
    this.changed();
    if (deafened && !live.state.muted) void this.setMuted(true);
  }

  /// Ends the call here. The engine leaves its call too, unless it was the
  /// engine that left (`byEngine`).
  private async end(message: string | null, byEngine = false) {
    const live = this.live;
    if (!live) return;
    this.live = null;
    this.error = message;
    live.keys.stop();
    if (!byEngine) {
      void this.client
        .request({ op: "leaveCall", where: live.state.where, channel: live.state.channel })
        .catch(() => undefined);
    }
    if (live.meterTimer) clearInterval(live.meterTimer);
    for (const { element } of live.meters.values()) element.remove();
    await live.room?.disconnect().catch(() => {});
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
        void live.keys.keys(event).then(() => this.roster(live));
        break;
      case "callUnentitled":
        void live.keys.unentitledDevices(event.devices);
        break;
      case "callLeft":
        await this.end(event.message, true);
        break;
    }
  }

  private async connect(live: Live, url: string, token: string) {
    const room = new Room({
      e2ee: {
        keyProvider: live.provider,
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
      .on(RoomEvent.LocalTrackUnpublished, () => this.roster(live))
      .on(RoomEvent.TrackUnsubscribed, () => this.roster(live))
      .on(RoomEvent.TrackMuted, () => this.roster(live))
      .on(RoomEvent.TrackUnmuted, () => this.roster(live))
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
    await live.keys.connected();
    report();
    if (!live.state.muted) {
      await room.localParticipant.setMicrophoneEnabled(true).catch(() => {
        live.state.muted = true;
        this.error = "Your microphone isn't available. You can still listen.";
      });
    }
    live.meterTimer = setInterval(() => void this.measure(live), MEASURE_MS);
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
    live.meters.set(device, { track, element, energy: null, duration: 0, loudAt: -Infinity });
  }

  private async measure(live: Live) {
    if (this.live !== live || live.measuring) return;
    live.measuring = true;
    try {
      for (const meter of live.meters.values()) await this.read(meter);
    } finally {
      live.measuring = false;
    }
    if (this.live !== live) return;
    let changed = false;
    const now = performance.now();
    for (const p of live.state.participants) {
      const meter = live.meters.get(p.device);
      const speaking = meter ? now - meter.loudAt < SPEAKING_HOLD_MS : false;
      if (p.speaking !== speaking && !p.me) {
        p.speaking = speaking;
        changed = true;
      }
    }
    if (changed) this.changed();
  }

  /// Takes the energy decoded since the last reading.
  private async read(meter: Meter) {
    const report = await meter.track.getRTCStatsReport().catch(() => undefined);
    let inbound: { totalAudioEnergy?: number; totalSamplesDuration?: number } | undefined;
    report?.forEach((entry: { type: string }) => {
      if (entry.type === "inbound-rtp") inbound = entry as typeof inbound;
    });
    const energy = inbound?.totalAudioEnergy;
    const duration = inbound?.totalSamplesDuration;
    if (energy === undefined || duration === undefined) return;
    if (meter.energy !== null && duration > meter.duration) {
      const rms = Math.sqrt(Math.max(0, energy - meter.energy) / (duration - meter.duration));
      if (rms > SPEAKING_LEVEL) meter.loudAt = performance.now();
    }
    meter.energy = energy;
    meter.duration = duration;
  }

  /// The call's group says who is in the call; LiveKit's room adds who
  /// is still joining.
  private roster(live: Live) {
    const room = live.room;
    const me = room?.localParticipant.identity ?? null;
    const inRoom = new Set(room ? [room.localParticipant.identity, ...room.remoteParticipants.keys()] : []);
    const was = new Map(live.state.participants.map((p) => [p.device, p]));
    const devices = new Set([...live.keys.current.keys(), ...inRoom]);
    const publishing = room
      ? [room.localParticipant, ...room.remoteParticipants.values()].filter((p) => p.trackPublications.size > 0)
      : [];
    live.state.encrypted = publishing.length === 0 ? null : publishing.every((p) => p.isEncrypted);
    const camera = (device: string): MediaStreamTrack | null => {
      const p = device === me ? room?.localParticipant : room?.remoteParticipants.get(device);
      const publication = p?.getTrackPublication(Track.Source.Camera);
      if (!publication || publication.isMuted || !publication.track) return null;
      return publication.track.mediaStreamTrack;
    };
    live.state.participants = [...devices].map((device) => ({
      device,
      identity: live.keys.current.get(device)?.identity ?? null,
      joining: !live.keys.current.has(device),
      speaking: was.get(device)?.speaking ?? false,
      me: device === me,
      // Until the call's group holds a device, nothing it sends is shown.
      video: live.keys.current.has(device) ? camera(device) : null,
    }));
    this.changed();
  }
}
