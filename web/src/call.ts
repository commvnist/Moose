// The page's side of a call: LiveKit's room, which needs WebRTC and so
// can't run in the worker, fed with the frame keys the worker's engine
// derives from the call's MLS group.
//
// Each member's frames are encrypted under its own key, set per device in
// LiveKit's keyring at slot `epoch mod 16`; see callKeys.ts for when.

import type {
  AudioCaptureOptions,
  LocalAudioTrack,
  RemoteTrack,
  RemoteTrackPublication,
  RemoteParticipant,
  Room,
  Track,
} from "livekit-client";
import { KeySchedule, SLOTS, type Keyring } from "./callKeys";
import { mayPlay } from "./callMedia";
import type { Client } from "./client";
import { NoiseFilter } from "./noise";
import type { CallEvent } from "./protocol";
import { onVoiceSettings, voiceSettings } from "./voice";

/// What sharing a screen captures and sends: up to 1080p at 30 frames a
/// second, and the sound it plays where the browser offers it (a tab's, or
/// the whole system's on Windows and ChromeOS), as it is, without the
/// processing meant for a voice.
const screenCapture = (lk: LiveKit) => ({
  // restrictOwnAudio leaves out the sound this app itself plays (the call),
  // where the browser can.
  audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, restrictOwnAudio: true },
  systemAudio: "include",
  selfBrowserSurface: "exclude",
  surfaceSwitching: "include",
  resolution: lk.ScreenSharePresets.h1080fps30.resolution,
}) as const;
const screenPublish = (lk: LiveKit) => ({ screenShareEncoding: lk.ScreenSharePresets.h1080fps30.encoding });

/// Whether this browser can share a screen at all: Android's and iOS's
/// cannot.
export const canShareScreens = typeof navigator !== "undefined" && !!navigator.mediaDevices?.getDisplayMedia;

/// The microphone's processing for this device's noise setting (voice.ts):
/// the browser's own noise suppression only at "standard"; at "strong",
/// RNNoise does that job instead (noise.ts).
function microphoneOptions(): AudioCaptureOptions {
  const standard = voiceSettings().noise === "standard";
  return { echoCancellation: true, autoGainControl: true, noiseSuppression: standard, voiceIsolation: standard };
}

/// What a member may send in a call, by the channel's permissions.
export interface CallRights {
  canSpeak: boolean;
  canVideo: boolean;
  canShareScreen: boolean;
}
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
  /// Its camera, while it shows one this device may play (see
  /// callMedia.ts): another device's only when sent end-to-end encrypted.
  video: MediaStreamTrack | null;
  /// Its shared screen, on the same terms.
  screen: MediaStreamTrack | null;
}

export interface CallState {
  where: string;
  channel: number;
  title: string;
  status: "connecting" | "connected";
  /// The call server's signalling answered: a call that then fails to
  /// connect couldn't reach its media ports.
  signalled: boolean;
  /// The channel lets this member speak.
  canSpeak: boolean;
  /// The channel lets this member show video.
  canVideo: boolean;
  /// The channel lets this member share a screen.
  canShareScreen: boolean;
  /// This device's camera is on.
  camera: boolean;
  /// This device is sharing a screen.
  sharing: boolean;
  muted: boolean;
  deafened: boolean;
  /// Every track in the room, this device's own included, is published
  /// end-to-end encrypted (null before any is).
  encrypted: boolean | null;
  participants: CallParticipant[];
}

type LiveKit = typeof import("livekit-client");

/// LiveKit, fetched when the first call starts rather than with the page:
/// it is most of the app's script, and most visits make no call. The
/// service worker already keeps it, so a call waits on it only on a first
/// visit.
let livekit: Promise<LiveKit> | null = null;

function loadLiveKit(): Promise<LiveKit> {
  livekit ??= import("livekit-client").catch((e: unknown) => {
    // Fetched again by the next call.
    livekit = null;
    throw e;
  });
  return livekit;
}

type FrameKeys = InstanceType<LiveKit["BaseKeyProvider"]> & Keyring;

function frameKeys(lk: LiveKit): FrameKeys {
  class Provider extends lk.BaseKeyProvider implements Keyring {
    constructor() {
      // No ratcheting: keys come only from the call's group.
      super({ sharedKey: false, ratchetWindowSize: 0, keyringSize: SLOTS });
    }

    async put(device: string, slot: number, key: Uint8Array) {
      const copy = new Uint8Array(key);
      this.onSetEncryptionKey(await lk.createKeyMaterialFromBuffer(copy.buffer), device, slot);
    }
  }
  return new Provider();
}

/// What measures one participant's decoded audio: the energy WebRTC
/// reports for what it decoded (frames this device can't decrypt are
/// dropped, and the gap they leave is near silent). It is read from the
/// receiver's statistics rather than a Web Audio graph, whose source node
/// can go silent once the page lets it be collected.
interface Meter {
  track: RemoteTrack;
  publication: RemoteTrackPublication;
  element: HTMLMediaElement;
  /// The audio may play (callMedia.ts); otherwise it is muted and never
  /// counts as speaking.
  playable: boolean;
  /// totalAudioEnergy and totalSamplesDuration at the last reading.
  energy: number | null;
  duration: number;
  loudAt: number;
}

/// The sound of a member's shared screen: played on the same terms as its
/// voice, never measured.
interface ScreenSound {
  publication: RemoteTrackPublication;
  element: HTMLMediaElement;
}

interface Live {
  lk: LiveKit;
  state: CallState;
  room: Room | null;
  provider: FrameKeys;
  keys: KeySchedule;
  meters: Map<string, Meter>;
  screenSounds: Map<string, ScreenSound>;
  /// Changes to the microphone, one at a time, in order.
  microphone: Promise<void>;
  meterTimer: ReturnType<typeof setInterval> | null;
  measuring: boolean;
}

export class Calls {
  private live: Live | null = null;
  /// Counts joins, so one that waited on LiveKit while a later one began
  /// gives way to it.
  private joins = 0;
  private listeners = new Set<() => void>();
  private error: string | null = null;

  constructor(private client: Client) {
    client.onCall((where, event) => void this.event(where, event));
    addEventListener("pagehide", () => void this.leave());
    let noise = voiceSettings().noise;
    onVoiceSettings(() => {
      const live = this.live;
      const changed = voiceSettings().noise !== noise;
      noise = voiceSettings().noise;
      if (live && changed) void this.microphone(live, () => this.denoise(live, true));
    });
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
  async join(where: string, channel: number, title: string, rights: CallRights) {
    const { canSpeak, canVideo, canShareScreen } = rights;
    const attempt = ++this.joins;
    await this.end(null);
    this.error = null;
    let lk: LiveKit;
    try {
      lk = await loadLiveKit();
    } catch (e) {
      if (attempt !== this.joins) return;
      console.error("the call library couldn't be loaded", e);
      this.error = "Calls couldn't load. Check your connection, then try again.";
      this.changed();
      return;
    }
    if (attempt !== this.joins) return;
    const provider = frameKeys(lk);
    const live: Live = {
      lk,
      state: {
        where,
        channel,
        title,
        status: "connecting",
        signalled: false,
        canSpeak,
        canVideo,
        canShareScreen,
        camera: false,
        sharing: false,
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
      screenSounds: new Map(),
      microphone: Promise.resolve(),
      meterTimer: null,
      measuring: false,
    };
    this.live = live;
    this.changed();
    try {
      await this.client.request({ op: "joinCall", where, channel });
    } catch (e) {
      // A later join, or a leave, may have replaced this call meanwhile.
      if (this.live === live) await this.end((e as Error).message);
    }
  }

  async leave() {
    // A join still waiting on LiveKit doesn't go on.
    this.joins += 1;
    await this.end(null);
  }

  async setMuted(muted: boolean) {
    const live = this.live;
    if (!live?.room || (!muted && !live.state.canSpeak)) return;
    await this.microphone(live, async (room) => {
      try {
        await room.localParticipant.setMicrophoneEnabled(!muted, microphoneOptions());
        live.state.muted = muted;
        if (!muted) await this.denoise(live, false);
      } catch (e) {
        console.error("the microphone couldn't be turned", muted ? "off" : "on", e);
        this.error = "Your microphone isn't available.";
      }
    });
    this.changed();
  }

  /// Mutes if unmuted and unmutes if muted: the mute key's press.
  toggleMuted() {
    const live = this.live;
    if (live?.state.status === "connected") void this.setMuted(!live.state.muted);
  }

  /// Runs `change` on the microphone once those before it are done, while
  /// `live` is still the call and connected.
  private microphone(live: Live, change: (room: Room) => Promise<void>): Promise<void> {
    live.microphone = live.microphone.then(() => {
      const room = live.room;
      if (this.live !== live || !room) return;
      return change(room);
    });
    return live.microphone;
  }

  /// Brings the microphone in line with the noise setting: the browser's
  /// processing, by capturing again with its options when `recapture`, and
  /// RNNoise on or off. A filter that fails to start leaves the
  /// microphone as captured, and says so.
  private async denoise(live: Live, recapture: boolean) {
    const track = live.room?.localParticipant.getTrackPublication(live.lk.Track.Source.Microphone)?.track as LocalAudioTrack | undefined;
    if (!track) return;
    const strong = voiceSettings().noise === "strong";
    try {
      if (recapture) await track.restartTrack(microphoneOptions());
      if (strong && !track.getProcessor()) await track.setProcessor(new NoiseFilter());
      if (!strong && track.getProcessor()) await track.stopProcessor();
    } catch (e) {
      console.error("the noise setting couldn't be applied to the microphone", e);
      this.error = "Noise suppression couldn't start on this device.";
      this.changed();
    }
  }

  /// Starts or stops sharing a screen. The browser asks which screen,
  /// window or tab; closing its picker shares nothing and is no error.
  async setSharing(on: boolean) {
    const live = this.live;
    if (!live?.room || (on && (!live.state.canShareScreen || !canShareScreens))) return;
    try {
      await live.room.localParticipant.setScreenShareEnabled(on, screenCapture(live.lk), screenPublish(live.lk));
    } catch (e) {
      const name = (e as Error).name;
      if (name !== "NotAllowedError" && name !== "AbortError") {
        console.error("the screen couldn't be shared", e);
        this.error = "Your screen couldn't be shared.";
      }
    }
    this.roster(live);
  }

  async setCamera(on: boolean) {
    const live = this.live;
    if (!live?.room || (on && !live.state.canVideo)) return;
    try {
      await live.room.localParticipant.setCameraEnabled(on);
    } catch (e) {
      console.error("the camera couldn't be turned", on ? "on" : "off", e);
      this.error = "Your camera isn't available.";
    }
    this.roster(live);
  }

  setDeafened(deafened: boolean) {
    const live = this.live;
    if (!live) return;
    live.state.deafened = deafened;
    this.gate(live);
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
    for (const { element } of [...live.meters.values(), ...live.screenSounds.values()]) element.remove();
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
        void live.keys.unentitledDevices(event.devices).then(() => this.roster(live));
        break;
      case "callLeft":
        await this.end(event.message, true);
        break;
    }
  }

  private async connect(live: Live, url: string, token: string) {
    const { Room, RoomEvent, Track } = live.lk;
    const room = new Room({
      audioCaptureDefaults: microphoneOptions(),
      e2ee: {
        keyProvider: live.provider,
        worker: new Worker(new URL("./callWorker.ts", import.meta.url), { type: "module" }),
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
        for (const sounds of [live.meters, live.screenSounds]) {
          sounds.get(p.identity)?.element.remove();
          sounds.delete(p.identity);
        }
        report();
      })
      .on(RoomEvent.TrackSubscribed, (track: RemoteTrack, pub: RemoteTrackPublication, p: RemoteParticipant) => {
        if (pub.source === Track.Source.ScreenShareAudio) this.screenSound(live, p.identity, track, pub);
        else if (track.kind === Track.Kind.Audio) this.listen(live, p.identity, track, pub);
        this.roster(live);
      })
      .on(RoomEvent.ParticipantEncryptionStatusChanged, () => this.roster(live))
      .on(RoomEvent.LocalTrackPublished, () => this.roster(live))
      .on(RoomEvent.LocalTrackUnpublished, () => this.roster(live))
      .on(RoomEvent.TrackUnsubscribed, (_track: RemoteTrack, pub: RemoteTrackPublication, p: RemoteParticipant) => {
        const sound = live.screenSounds.get(p.identity);
        if (pub.source === Track.Source.ScreenShareAudio && sound?.publication === pub) {
          sound.element.remove();
          live.screenSounds.delete(p.identity);
        }
        this.roster(live);
      })
      .on(RoomEvent.TrackMuted, () => this.roster(live))
      .on(RoomEvent.TrackUnmuted, () => this.roster(live))
      .on(RoomEvent.TrackPublished, () => this.roster(live))
      .on(RoomEvent.SignalConnected, () => {
        live.state.signalled = true;
        if (this.live === live) this.changed();
      })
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
      await this.microphone(live, async () => {
        try {
          await room.localParticipant.setMicrophoneEnabled(true, microphoneOptions());
          await this.denoise(live, false);
        } catch (e) {
          console.error("the microphone couldn't be turned on", e);
          live.state.muted = true;
          this.error = "Your microphone isn't available. You can still listen.";
        }
      });
    }
    live.meterTimer = setInterval(() => void this.measure(live), MEASURE_MS);
    this.changed();
  }

  /// Plays a member's decoded audio and measures it, so the screen shows
  /// who is audible: frames this device can't decrypt play as silence.
  /// It stays muted until roster finds it may play.
  private listen(live: Live, device: string, track: RemoteTrack, publication: RemoteTrackPublication) {
    live.meters.get(device)?.element.remove();
    const element = track.attach();
    element.muted = true;
    element.hidden = true;
    document.body.append(element);
    live.meters.set(device, { track, publication, element, playable: false, energy: null, duration: 0, loudAt: -Infinity });
  }

  /// Plays the sound of a member's shared screen, muted until gate finds
  /// it may play.
  private screenSound(live: Live, device: string, track: RemoteTrack, publication: RemoteTrackPublication) {
    live.screenSounds.get(device)?.element.remove();
    const element = track.attach();
    element.muted = true;
    element.hidden = true;
    document.body.append(element);
    live.screenSounds.set(device, { publication, element });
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
    // A track's encrypted mark can change without an event this page
    // hears, so who may be played is checked again on every reading.
    let changed = this.gate(live);
    const now = performance.now();
    for (const p of live.state.participants) {
      const meter = live.meters.get(p.device);
      const speaking = meter?.playable ? now - meter.loudAt < SPEAKING_HOLD_MS : false;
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
    if (room) {
      live.state.camera = room.localParticipant.isCameraEnabled;
      live.state.sharing = room.localParticipant.isScreenShareEnabled;
    }
    live.state.participants = [...devices].map((device) => ({
      device,
      identity: live.keys.current.get(device)?.identity ?? null,
      joining: !live.keys.current.has(device),
      speaking: was.get(device)?.speaking ?? false,
      me: device === me,
      video: null,
      screen: null,
    }));
    this.gate(live);
    this.changed();
  }

  /// Plays only what may play (callMedia.ts): mutes audio that may not,
  /// and shows a camera or screen only where it may. True if one came or
  /// went.
  private gate(live: Live): boolean {
    const room = live.room;
    const me = room?.localParticipant.identity ?? null;
    const keysOf = (device: string) => ({
      inGroup: live.keys.current.has(device),
      unentitled: live.keys.isUnentitled(device),
    });
    for (const [device, meter] of live.meters) {
      meter.playable = mayPlay(device, me, { encrypted: meter.publication.isEncrypted }, keysOf(device));
      meter.element.muted = live.state.deafened || !meter.playable;
    }
    for (const [device, sound] of live.screenSounds) {
      const playable = mayPlay(device, me, { encrypted: sound.publication.isEncrypted }, keysOf(device));
      sound.element.muted = live.state.deafened || !playable;
    }
    let changed = false;
    for (const p of live.state.participants) {
      const sender = p.me ? room?.localParticipant : room?.remoteParticipants.get(p.device);
      const shown = (source: Track.Source): MediaStreamTrack | null => {
        const publication = sender?.getTrackPublication(source);
        if (!publication?.track || publication.isMuted) return null;
        const sent = { encrypted: publication.isEncrypted };
        return mayPlay(p.device, me, sent, keysOf(p.device)) ? publication.track.mediaStreamTrack : null;
      };
      const video = shown(live.lk.Track.Source.Camera);
      const screen = shown(live.lk.Track.Source.ScreenShare);
      if (p.video !== video || p.screen !== screen) {
        p.video = video;
        p.screen = screen;
        changed = true;
      }
    }
    return changed;
  }
}
