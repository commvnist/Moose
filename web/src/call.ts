// The page's side of a call: LiveKit's room, which needs WebRTC and so
// can't run in the worker, fed with the frame keys the worker's engine
// derives from the call's MLS group.
//
// Each member's frames are encrypted under its own key, set per device in
// LiveKit's keyring at slot `epoch mod 16`; see callKeys.ts for when.

import type {
  AudioCaptureOptions,
  DisconnectReason,
  LocalAudioTrack,
  Participant,
  RemoteTrack,
  RemoteTrackPublication,
  RemoteParticipant,
  Room,
  Track,
  VideoPreset,
} from "livekit-client";
import { KeySchedule, SLOTS, type Keyring } from "./callKeys";
import { mayPlay } from "./callMedia";
import { OFFLINE_LIMIT_MS, REJOIN_DELAYS_MS, rejoins, STEADY_MS, waitToRejoin } from "./callReconnect";
import { onPersonVolumes, personVolume, Playback } from "./callVolume";
import type { Client } from "./client";
import { LevelMeter } from "./micLevel";
import { NoiseFilter } from "./noise";
import type { CallEvent } from "./protocol";
import { AUDIO_BITRATE, onVoiceSettings, TALK_RELEASE_MS, voiceSettings, type ScreenQuality, type VoiceSettings } from "./voice";

/// Each screen sharing choice (voice.ts): its size and frame rate, the
/// bitrate it is sent at, and whether the encoder keeps detail (text
/// stays sharp, motion may stutter) or motion (smooth, softer).
function screenPreset(lk: LiveKit, quality: ScreenQuality): { preset: VideoPreset; hint: "detail" | "motion" } {
  switch (quality) {
    case "720p60":
      return { preset: new lk.VideoPreset(1280, 720, 4_000_000, 60), hint: "motion" };
    case "1080p60":
      return { preset: new lk.VideoPreset(1920, 1080, 8_000_000, 60), hint: "motion" };
    case "source":
      return { preset: lk.ScreenSharePresets.original, hint: "detail" };
    default:
      return { preset: lk.ScreenSharePresets.h1080fps30, hint: "detail" };
  }
}

/// What sharing a screen captures and sends: as the setting chooses, and
/// the sound it plays where the browser offers it (a tab's, or the whole
/// system's on Windows and ChromeOS), as it is, without the processing
/// meant for a voice.
const screenCapture = (lk: LiveKit) => {
  const { preset, hint } = screenPreset(lk, voiceSettings().screen);
  return {
    // restrictOwnAudio leaves out the sound this app itself plays (the
    // call), where the browser can.
    audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, restrictOwnAudio: true },
    systemAudio: "include",
    selfBrowserSurface: "exclude",
    surfaceSwitching: "include",
    resolution: preset.resolution,
    contentHint: hint,
  } as const;
};
const screenPublish = (lk: LiveKit) => ({ screenShareEncoding: screenPreset(lk, voiceSettings().screen).preset.encoding });

/// Whether this browser can share a screen at all: Android's and iOS's
/// cannot.
export const canShareScreens = typeof navigator !== "undefined" && !!navigator.mediaDevices?.getDisplayMedia;

/// The microphone's processing for this device's noise setting (voice.ts):
/// the browser's own noise suppression only at "standard"; at "strong",
/// RNNoise does that job instead (noise.ts).
function microphoneOptions(): AudioCaptureOptions {
  const { noise, microphone } = voiceSettings();
  const standard = noise === "standard";
  return {
    echoCancellation: true,
    autoGainControl: true,
    noiseSuppression: standard,
    voiceIsolation: standard,
    // A device id alone is a preference: a microphone since unplugged
    // falls back to the system's default.
    ...(microphone ? { deviceId: microphone } : {}),
  };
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
/// This device's own microphone, louder than this for this long while
/// muted, shows the "you're muted" hint, for this long.
const MUTED_SPEECH_LEVEL = 0.02;
const MUTED_SPEECH_AFTER_MS = 400;
const MUTED_SPEECH_SHOWN_MS = 2_000;
/// How often the connection figures are worked out from the readings.
const STATS_MS = 1_000;
/// How long "Reconnected" shows.
const NOTICE_MS = 4_000;

/// LiveKit's word for how well a participant's connection carries the call.
export type Quality = "excellent" | "good" | "poor" | "lost" | "unknown";

/// A participant's connection, from WebRTC's statistics: for another
/// device, what this one receives from it; for this device, what it sends
/// as the call server reports it back. Null where not known yet.
export interface CallStats {
  /// Round trip to the call server, this device only.
  rttMs: number | null;
  jitterMs: number | null;
  /// Packets lost over the last second, in percent.
  lossPercent: number | null;
  /// The voice's bitrate over the last second.
  kbps: number | null;
}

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
  /// Sends no sound: muted, or not sending its microphone at all.
  muted: boolean;
  quality: Quality;
  stats: CallStats | null;
}

export interface CallState {
  where: string;
  channel: number;
  title: string;
  /// Reconnecting: LiveKit is getting the connection back, or the app is
  /// joining again after it dropped (see `rejoin`).
  status: "connecting" | "connected" | "reconnecting";
  /// The automatic rejoin under way after a dropped call: its try and how
  /// many there are.
  rejoin: { attempt: number; of: number } | null;
  /// An automatic rejoin's roster is still filling: from the rejoin's
  /// start until the new call's group gives its first keys, the people
  /// shown left and came back only to this device.
  settling: boolean;
  /// A passing word on the call, such as "Reconnected."
  notice: string | null;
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
  /// The microphone is sending now: unmuted and, with push to talk, the
  /// talk key held.
  talking: boolean;
  /// This device's microphone hears speech while it isn't sending.
  mutedSpeech: boolean;
  /// The browser refused to play the call's sound until the person clicks.
  audioBlocked: boolean;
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
  playback: Playback;
  /// The audio may play (callMedia.ts); otherwise it is muted and never
  /// counts as speaking.
  playable: boolean;
  /// totalAudioEnergy and totalSamplesDuration at the last reading.
  energy: number | null;
  duration: number;
  loudAt: number;
  /// Counters at the last time the connection figures were worked out.
  counted: { at: number; lost: number; received: number; bytes: number } | null;
  stats: CallStats | null;
}

/// This device's own microphone, measured from its capture before any
/// filter, so speech shows while muted too.
interface OwnLevel {
  /// The captured track this meter's clone came from.
  source: MediaStreamTrack;
  clone: MediaStreamTrack;
  meter: LevelMeter;
  loudSince: number | null;
  mutedSpeechUntil: number;
}

/// A call joined again by itself after it dropped.
interface Rejoin {
  attempt: number;
  muted: boolean;
  deafened: boolean;
  mutedBeforeDeafen: boolean | null;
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
  /// Made on first use: boosted voices and this device's level meter.
  context: AudioContext | null;
  own: OwnLevel | null;
  ownLoudAt: number;
  /// Counters of what this device sent at the last working out.
  sent: { at: number; bytes: number } | null;
  ownStats: CallStats | null;
  statsAt: number;
  /// Push to talk: the talk key is held (or was let go under 200 ms ago).
  talkHeld: boolean;
  releaseTimer: ReturnType<typeof setTimeout> | null;
  /// Whether the microphone was muted when deafening, to put it back.
  mutedBeforeDeafen: boolean | null;
  /// Set while this call is an automatic rejoin not yet connected.
  rejoin: Rejoin | null;
  /// Automatic rejoins since the call last stayed connected for
  /// STEADY_MS, so one that connects and drops again and again still
  /// runs out of tries.
  tries: number;
  steadyTimer: ReturnType<typeof setTimeout> | null;
  noticeTimer: ReturnType<typeof setTimeout> | null;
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
    let before = voiceSettings();
    onVoiceSettings(() => {
      const now = voiceSettings();
      const was = before;
      before = now;
      const live = this.live;
      if (live) void this.settingsChanged(live, was, now);
    });
    onPersonVolumes(() => {
      if (this.live) this.gate(this.live);
    });
  }

  /// Applies a change to the voice settings to the call under way.
  private async settingsChanged(live: Live, was: VoiceSettings, now: VoiceSettings) {
    if (now.noise !== was.noise) void this.microphone(live, () => this.denoise(live, true));
    if (now.mode !== was.mode) {
      live.talkHeld = false;
      void this.syncMicrophone(live);
    }
    const room = live.room;
    if (!room) return;
    const switches: [MediaDeviceKind, string | null, string | null][] = [
      ["audioinput", was.microphone, now.microphone],
      ["audiooutput", was.speaker, now.speaker],
      ["videoinput", was.camera, now.camera],
    ];
    for (const [kind, from, to] of switches) {
      if (from === to) continue;
      try {
        await room.switchActiveDevice(kind, to ?? "default", false);
        if (kind === "audiooutput") await this.speakerFor(live.context, to);
        if (kind === "audioinput") void this.microphone(live, () => this.denoise(live, false));
      } catch (e) {
        console.error(`the call couldn't switch to the chosen ${kind}`, e);
        this.error =
          kind === "audiooutput" ? "This browser can't choose where call sound plays." : "That device isn't available.";
        this.changed();
      }
    }
    if (now.quality !== was.quality) await this.bitrate(live);
  }

  /// Sends the microphone at the chosen bitrate from now on.
  private async bitrate(live: Live) {
    const track = live.room?.localParticipant.getTrackPublication(live.lk.Track.Source.Microphone)?.track;
    const sender = track?.sender;
    if (!sender) return;
    const parameters = sender.getParameters();
    const encoding = parameters.encodings?.[0];
    if (!encoding) return;
    encoding.maxBitrate = AUDIO_BITRATE[voiceSettings().quality];
    await sender.setParameters(parameters).catch((e: unknown) => console.error("the voice bitrate couldn't be changed", e));
  }

  /// Plays `context` (boosted voices) on the chosen speaker, where the
  /// browser can.
  private async speakerFor(context: AudioContext | null, speaker: string | null) {
    const settable = context as (AudioContext & { setSinkId?: (id: string) => Promise<void> }) | null;
    if (!settable?.setSinkId) return;
    await settable.setSinkId(speaker ?? "").catch((e: unknown) => console.error("boosted voices couldn't move to the speaker", e));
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
  async join(where: string, channel: number, title: string, rights: CallRights, rejoin: Rejoin | null = null) {
    const { canSpeak, canVideo, canShareScreen } = rights;
    const attempt = ++this.joins;
    // A rejoin keeps showing the dropped call until the new one is made,
    // so the call bar stays and no leave or join sound plays.
    await this.end(null, false, !rejoin);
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
        status: rejoin ? "reconnecting" : "connecting",
        rejoin: rejoin ? { attempt: rejoin.attempt, of: REJOIN_DELAYS_MS.length } : null,
        settling: rejoin !== null,
        notice: null,
        signalled: false,
        canSpeak,
        canVideo,
        canShareScreen,
        camera: false,
        sharing: false,
        muted: !canSpeak || (rejoin?.muted ?? false),
        deafened: rejoin?.deafened ?? false,
        talking: false,
        mutedSpeech: false,
        audioBlocked: false,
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
      context: null,
      own: null,
      ownLoudAt: -Infinity,
      sent: null,
      ownStats: null,
      statsAt: 0,
      talkHeld: false,
      releaseTimer: null,
      mutedBeforeDeafen: rejoin?.mutedBeforeDeafen ?? null,
      rejoin,
      tries: rejoin?.attempt ?? 0,
      steadyTimer: null,
      noticeTimer: null,
    };
    this.live = live;
    this.changed();
    if (rejoin) {
      const online = await waitToRejoin(REJOIN_DELAYS_MS[rejoin.attempt - 1]);
      if (this.live !== live) return;
      if (!online) {
        const minutes = OFFLINE_LIMIT_MS / 60_000;
        await this.end(`The call ended: this device was offline for ${minutes} minutes. Join again when you're back online.`);
        return;
      }
    }
    try {
      await this.client.request({ op: "joinCall", where, channel });
    } catch (e) {
      // A later join, or a leave, may have replaced this call meanwhile.
      if (this.live === live) await this.failed(live, (e as Error).message);
    }
  }

  /// The call `live` couldn't go on: an automatic rejoin tries again while
  /// it has tries left; anything else ends with `message`.
  private async failed(live: Live, message: string) {
    if (live.rejoin) await this.dropped(live, message);
    else await this.end(message);
  }

  /// The connection under `live` dropped without anyone meaning it to:
  /// join again, keeping mute and deafen as they were, after a wait that
  /// grows with each try; after the last, end and say so.
  private async dropped(live: Live, message: string) {
    // LiveKit's Disconnected and a failed connect can both report one drop.
    if (this.live !== live) return;
    const attempt = live.tries + 1;
    if (attempt > REJOIN_DELAYS_MS.length) {
      await this.end(`${message} Rejoining didn't work; join again when you're back online.`);
      return;
    }
    const { where, channel, title, canSpeak, canVideo, canShareScreen, muted, deafened } = live.state;
    await this.join(
      where,
      channel,
      title,
      { canSpeak, canVideo, canShareScreen },
      { attempt, muted, deafened, mutedBeforeDeafen: live.mutedBeforeDeafen },
    );
  }

  /// Shows `notice` on the call for a few seconds.
  private notice(live: Live, notice: string) {
    if (live.noticeTimer) clearTimeout(live.noticeTimer);
    live.state.notice = notice;
    live.noticeTimer = setTimeout(() => {
      live.state.notice = null;
      if (this.live === live) this.changed();
    }, NOTICE_MS);
  }

  async leave() {
    // A join still waiting on LiveKit doesn't go on.
    this.joins += 1;
    // Between a rejoin ending the dropped call and making the new one,
    // nothing is live, but the dropped call is still shown.
    if (this.live) await this.end(null);
    else this.changed();
  }

  async setMuted(muted: boolean) {
    const live = this.live;
    if (!live?.room || (!muted && !live.state.canSpeak)) return;
    live.state.muted = muted;
    // Unmuting while deafened undeafens too: someone speaking wants to
    // hear the answer.
    if (!muted && live.state.deafened) {
      live.state.deafened = false;
      live.mutedBeforeDeafen = null;
      this.gate(live);
    }
    this.changed();
    await this.syncMicrophone(live, "Your microphone isn't available.");
    this.changed();
  }

  /// Push to talk: the talk key went down (`held`) or up. Letting go keeps
  /// the microphone open a moment longer, for the end of the last word.
  setTalking(held: boolean) {
    const live = this.live;
    if (!live) return;
    if (live.releaseTimer) {
      clearTimeout(live.releaseTimer);
      live.releaseTimer = null;
    }
    if (held) {
      if (live.talkHeld) return;
      live.talkHeld = true;
      void this.syncMicrophone(live).then(() => this.changed());
      return;
    }
    if (!live.talkHeld) return;
    live.releaseTimer = setTimeout(() => {
      live.releaseTimer = null;
      live.talkHeld = false;
      void this.syncMicrophone(live).then(() => this.changed());
    }, TALK_RELEASE_MS);
  }

  /// Brings the microphone in line with mute and push to talk: captured
  /// whenever unmuted, and sent only while voice activity is chosen or the
  /// talk key is held. With push to talk the microphone is published
  /// already muted, so nothing is sent before the key is first held.
  private syncMicrophone(live: Live, failure = "Your microphone isn't available."): Promise<void> {
    return this.microphone(live, async (room) => {
      const state = live.state;
      const capture = state.canSpeak && !state.muted;
      const send = capture && (voiceSettings().mode === "voice" || live.talkHeld);
      const participant = room.localParticipant;
      const source = live.lk.Track.Source.Microphone;
      try {
        if (send) {
          await participant.setMicrophoneEnabled(true, microphoneOptions());
        } else if (capture && !participant.getTrackPublication(source)?.track) {
          const track = await live.lk.createLocalAudioTrack(microphoneOptions());
          await track.mute();
          await participant.publishTrack(track, { source });
        } else {
          await participant.setMicrophoneEnabled(false);
        }
        if (capture) await this.denoise(live, false);
        state.talking = send;
      } catch (e) {
        console.error("the microphone couldn't be turned", send ? "on" : "off", e);
        state.muted = true;
        state.talking = false;
        this.error = failure;
      }
    });
  }

  /// Mutes if unmuted and unmutes if muted: the mute key's press.
  toggleMuted() {
    const live = this.live;
    if (live?.state.status === "connected") void this.setMuted(!live.state.muted);
  }

  /// Plays the call's sound after the browser refused to without a click:
  /// call from one. LiveKit's own startAudio isn't used, since it unmutes
  /// every element it attached (livekit-client CoreRoom startAudio), the
  /// ones `gate` keeps muted included.
  async startAudio() {
    const live = this.live;
    if (!live) return;
    let blocked = false;
    const elements = [...[...live.meters.values()].map((m) => m.playback.element), ...[...live.screenSounds.values()].map((s) => s.element)];
    await Promise.all([
      live.context?.resume(),
      ...elements.map((element) =>
        element.play().catch((e: unknown) => {
          console.error("the call's sound still couldn't play", e);
          blocked = true;
        }),
      ),
    ]);
    live.state.audioBlocked = blocked;
    this.changed();
  }

  /// Notes that the browser refused to play `element` without a click.
  /// Muted elements may always play, so this shows only once `gate`
  /// unmutes one and the browser pauses it.
  private refused(live: Live, element: HTMLMediaElement) {
    if (element.muted || !element.paused || live.state.audioBlocked) return;
    void element.play().catch((e: unknown) => {
      if ((e as Error).name !== "NotAllowedError" || this.live !== live) return;
      live.state.audioBlocked = true;
      this.changed();
    });
  }

  /// The call's audio context, made on first use, on the chosen speaker.
  private audioContext(live: Live): AudioContext {
    if (!live.context) {
      live.context = new AudioContext({ latencyHint: "interactive" });
      void this.speakerFor(live.context, voiceSettings().speaker);
    }
    return live.context;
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

  /// Deafening mutes the microphone too; undeafening puts it back as it
  /// was before.
  setDeafened(deafened: boolean) {
    const live = this.live;
    if (!live || live.state.deafened === deafened) return;
    live.state.deafened = deafened;
    this.gate(live);
    this.changed();
    if (deafened) {
      live.mutedBeforeDeafen = live.state.muted;
      if (!live.state.muted) void this.setMuted(true);
      return;
    }
    const restore = live.mutedBeforeDeafen === false;
    live.mutedBeforeDeafen = null;
    if (restore) void this.setMuted(false);
  }

  /// Ends the call here. The engine leaves its call too, unless it was the
  /// engine that left (`byEngine`). Unless `shown` is false, the app is
  /// told that no call is under way.
  private async end(message: string | null, byEngine = false, shown = true) {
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
    if (live.releaseTimer) clearTimeout(live.releaseTimer);
    if (live.noticeTimer) clearTimeout(live.noticeTimer);
    if (live.steadyTimer) clearTimeout(live.steadyTimer);
    for (const { playback } of live.meters.values()) playback.stop();
    for (const { element } of live.screenSounds.values()) element.remove();
    this.stopOwnLevel(live);
    await live.room?.disconnect().catch(() => {});
    await live.context?.close().catch(() => {});
    if (shown) this.changed();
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
    const { Room, RoomEvent, Track, DisconnectReason } = live.lk;
    const { camera, speaker, quality } = voiceSettings();
    const room = new Room({
      audioCaptureDefaults: microphoneOptions(),
      ...(camera ? { videoCaptureDefaults: { deviceId: camera } } : {}),
      ...(speaker ? { audioOutput: { deviceId: speaker } } : {}),
      // Simulcast layers no one watches aren't sent. adaptiveStream stays
      // off: it pauses video not shown in an element LiveKit attached, and
      // the app shows video from the track itself.
      dynacast: true,
      publishDefaults: {
        // Opus at the chosen bitrate, mono, with DTX for voice. RED is off
        // under end-to-end encryption, so Opus's in-band FEC (on in
        // browsers' default offer) covers lost packets.
        audioPreset: { maxBitrate: AUDIO_BITRATE[quality] },
        dtx: true,
        forceStereo: false,
      },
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
        live.meters.get(p.identity)?.playback.stop();
        live.meters.delete(p.identity);
        live.screenSounds.get(p.identity)?.element.remove();
        live.screenSounds.delete(p.identity);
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
      .on(RoomEvent.ConnectionQualityChanged, () => this.roster(live))
      .on(RoomEvent.AudioPlaybackStatusChanged, () => {
        if (this.live !== live || room.canPlaybackAudio) return;
        live.state.audioBlocked = true;
        this.changed();
      })
      .on(RoomEvent.SignalConnected, () => {
        live.state.signalled = true;
        if (this.live === live) this.changed();
      })
      .on(RoomEvent.Reconnecting, () => this.reconnecting(live))
      .on(RoomEvent.SignalReconnecting, () => this.reconnecting(live))
      .on(RoomEvent.Reconnected, () => {
        if (this.live !== live) return;
        live.state.status = "connected";
        this.notice(live, "Reconnected.");
        this.changed();
      })
      .on(RoomEvent.Disconnected, (reason?: DisconnectReason) => {
        if (this.live !== live) return;
        const message = "The call ended: the connection to the call server was lost.";
        // A call that never connected didn't drop: it failed to start, and
        // connect's own error says why. An automatic rejoin goes on trying.
        const established = live.state.status !== "connecting";
        if (established && rejoins(reason, DisconnectReason)) void this.dropped(live, message);
        else if (reason === DisconnectReason.PARTICIPANT_REMOVED) void this.end("You were removed from the call.");
        else void this.end(message);
      });
    try {
      await room.setE2EEEnabled(true);
      await room.connect(url, token);
    } catch (e) {
      if (this.live === live) await this.failed(live, `Can't reach the call server: ${(e as Error).message}`);
      return;
    }
    if (this.live !== live) {
      await room.disconnect();
      return;
    }
    live.state.status = "connected";
    if (live.rejoin) {
      live.rejoin = null;
      live.state.rejoin = null;
      this.notice(live, "Reconnected.");
      live.steadyTimer = setTimeout(() => (live.tries = 0), STEADY_MS);
    }
    await live.keys.connected();
    report();
    if (!live.state.muted) await this.syncMicrophone(live, "Your microphone isn't available. You can still listen.");
    live.meterTimer = setInterval(() => void this.measure(live), MEASURE_MS);
    this.changed();
  }

  /// LiveKit is getting the connection back by itself.
  private reconnecting(live: Live) {
    if (this.live !== live || live.state.status !== "connected") return;
    live.state.status = "reconnecting";
    this.changed();
  }

  /// Plays a member's decoded audio and measures it, so the screen shows
  /// who is audible: frames this device can't decrypt play as silence.
  /// It stays muted until roster finds it may play.
  private listen(live: Live, device: string, track: RemoteTrack, publication: RemoteTrackPublication) {
    live.meters.get(device)?.playback.stop();
    const element = track.attach();
    element.muted = true;
    element.hidden = true;
    document.body.append(element);
    const playback = new Playback(element, track.mediaStreamTrack, () => this.audioContext(live));
    live.meters.set(device, {
      track,
      publication,
      playback,
      playable: false,
      energy: null,
      duration: 0,
      loudAt: -Infinity,
      counted: null,
      stats: null,
    });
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
    const now = performance.now();
    const count = now - live.statsAt >= STATS_MS;
    if (count) live.statsAt = now;
    try {
      for (const meter of live.meters.values()) await this.read(meter, count);
      if (count) await this.readSent(live);
    } finally {
      live.measuring = false;
    }
    if (this.live !== live) return;
    // A track's encrypted mark can change without an event this page
    // hears, so who may be played is checked again on every reading.
    let changed = this.gate(live);
    changed = this.measureOwn(live, now) || changed;
    for (const p of live.state.participants) {
      const meter = live.meters.get(p.device);
      const speaking = p.me
        ? live.state.talking && now - live.ownLoudAt < SPEAKING_HOLD_MS
        : meter?.playable
          ? now - meter.loudAt < SPEAKING_HOLD_MS
          : false;
      if (p.speaking !== speaking) {
        p.speaking = speaking;
        changed = true;
      }
      if (p.me && p.muted !== !live.state.talking) {
        p.muted = !live.state.talking;
        changed = true;
      }
      const stats = p.me ? live.ownStats : (meter?.stats ?? null);
      if (count && p.stats !== stats) {
        p.stats = stats;
        changed = true;
      }
    }
    if (changed) this.changed();
  }

  /// Reads this device's own microphone: whether it is speaking, and
  /// whether it is speaking while muted. True if what shows changed.
  private measureOwn(live: Live, now: number): boolean {
    const track = live.room?.localParticipant.getTrackPublication(live.lk.Track.Source.Microphone)?.track as
      | LocalAudioTrack
      | undefined;
    const processor = track?.getProcessor();
    const source = processor instanceof NoiseFilter ? processor.input : track?.mediaStreamTrack;
    if (live.own?.source !== source) {
      this.stopOwnLevel(live);
      if (source && source.readyState === "live") {
        // A clone keeps hearing the microphone while LiveKit's mute
        // disables the track it sends.
        const clone = source.clone();
        clone.enabled = true;
        live.own = { source, clone, meter: new LevelMeter(this.audioContext(live), clone), loudSince: null, mutedSpeechUntil: 0 };
      }
    }
    const own = live.own;
    if (!own) return false;
    const level = own.meter.level();
    if (level > SPEAKING_LEVEL) live.ownLoudAt = now;
    own.loudSince = level > MUTED_SPEECH_LEVEL ? (own.loudSince ?? now) : null;
    if (!live.state.talking && own.loudSince !== null && now - own.loudSince >= MUTED_SPEECH_AFTER_MS) {
      own.mutedSpeechUntil = now + MUTED_SPEECH_SHOWN_MS;
    }
    const mutedSpeech = !live.state.talking && now < own.mutedSpeechUntil;
    if (mutedSpeech === live.state.mutedSpeech) return false;
    live.state.mutedSpeech = mutedSpeech;
    return true;
  }

  private stopOwnLevel(live: Live) {
    live.own?.meter.stop();
    live.own?.clone.stop();
    live.own = null;
  }

  /// This device's sending, as the call server reports it back.
  private async readSent(live: Live) {
    const track = live.room?.localParticipant.getTrackPublication(live.lk.Track.Source.Microphone)?.track as
      | LocalAudioTrack
      | undefined;
    const sent = await track?.getSenderStats().catch(() => undefined);
    if (!sent) {
      live.ownStats = null;
      live.sent = null;
      return;
    }
    const bytes = sent.bytesSent ?? 0;
    const kbps = live.sent && sent.timestamp > live.sent.at ? ((bytes - live.sent.bytes) * 8) / (sent.timestamp - live.sent.at) : null;
    live.sent = { at: sent.timestamp, bytes };
    live.ownStats = {
      rttMs: sent.roundTripTime !== undefined ? Math.round(sent.roundTripTime * 1000) : null,
      jitterMs: sent.jitter !== undefined ? Math.round(sent.jitter * 1000) : null,
      lossPercent: null,
      kbps: kbps !== null ? Math.round(kbps) : null,
    };
  }

  /// Takes the energy decoded since the last reading and, when `count`,
  /// works out the connection's figures since the last time.
  private async read(meter: Meter, count: boolean) {
    const report = await meter.track.getRTCStatsReport().catch(() => undefined);
    let inbound:
      | {
          timestamp: number;
          totalAudioEnergy?: number;
          totalSamplesDuration?: number;
          jitter?: number;
          packetsLost?: number;
          packetsReceived?: number;
          bytesReceived?: number;
        }
      | undefined;
    report?.forEach((entry: { type: string; timestamp: number }) => {
      if (entry.type === "inbound-rtp") inbound = entry as typeof inbound;
    });
    if (inbound && count) {
      const now = {
        at: inbound.timestamp,
        lost: inbound.packetsLost ?? 0,
        received: inbound.packetsReceived ?? 0,
        bytes: inbound.bytesReceived ?? 0,
      };
      const was = meter.counted;
      const packets = was ? now.lost - was.lost + (now.received - was.received) : 0;
      meter.stats = {
        rttMs: null,
        jitterMs: inbound.jitter !== undefined ? Math.round(inbound.jitter * 1000) : null,
        lossPercent: was && packets > 0 ? Math.round((Math.max(0, now.lost - was.lost) / packets) * 1000) / 10 : null,
        kbps: was && now.at > was.at ? Math.round(((now.bytes - was.bytes) * 8) / (now.at - was.at)) : null,
      };
      meter.counted = now;
    }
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
    if (live.keys.current.size > 0) live.state.settling = false;
    const microphone = live.lk.Track.Source.Microphone;
    live.state.participants = [...devices].map((device) => {
      const sender: Participant | undefined = device === me ? room?.localParticipant : room?.remoteParticipants.get(device);
      const voice = sender?.getTrackPublication(microphone);
      return {
        device,
        identity: live.keys.current.get(device)?.identity ?? null,
        joining: !live.keys.current.has(device),
        speaking: was.get(device)?.speaking ?? false,
        me: device === me,
        video: null,
        screen: null,
        muted: device === me ? !live.state.talking : !voice || voice.isMuted,
        quality: (sender?.connectionQuality ?? "unknown") as Quality,
        stats: was.get(device)?.stats ?? null,
      };
    });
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
      const chosen = personVolume(live.keys.current.get(device)?.identity ?? null);
      meter.playback.set(!live.state.deafened && meter.playable && !chosen.muted, chosen.volume);
      this.refused(live, meter.playback.element);
    }
    for (const [device, sound] of live.screenSounds) {
      const playable = mayPlay(device, me, { encrypted: sound.publication.isEncrypted }, keysOf(device));
      sound.element.muted = live.state.deafened || !playable;
      this.refused(live, sound.element);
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
