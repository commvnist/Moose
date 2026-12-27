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
  LocalTrack,
  Participant,
  TrackPublication,
  RemoteTrack,
  RemoteTrackPublication,
  RemoteParticipant,
  Room,
  Track,
  VideoPreset,
} from "livekit-client";
import { KeySchedule, SLOTS, type Keyring } from "./callKeys";
import { mayPlay } from "./callMedia";
import { OFFLINE_LIMIT_MS, REJOIN_DELAYS_MS, RejoinTries, rejoins, waitToRejoin } from "./callReconnect";
import { isSilenced, onPersonVolumes, personVolume, Playback } from "./callVolume";
import { askNoOthers } from "./callAddresses";
import { alsoByWeb, webPort } from "./callWeb";
import { allOpen, Saving, SAVING_AFTER_MS } from "./callSaving";
import { type Hush, sendEvenly } from "./callSound";
import { CallStore, type CallEnd, type CallPlace, type CallState, type CallStats, type Quality } from "./callState";
import type { Client } from "./client";
import { LevelMeter } from "./micLevel";
import { NoiseFilter } from "./noise";
import { loadFailed, replaced } from "./offline";
import type { CallEvent } from "./protocol";
import { quietly } from "./ui/Notice";
import { AUDIO_BITRATE, onDevice, onVoiceSettings, TALK_RELEASE_MS, voiceSettings, type ScreenQuality, type VoiceSettings } from "./voice";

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
/// Its sound may be in stereo, which below this shows in each packet how what
/// it plays is coded (callSound.ts).
const screenPublish = (lk: LiveKit) => ({
  screenShareEncoding: screenPreset(lk, voiceSettings().screen).preset.encoding,
  audioPreset: { maxBitrate: AUDIO_BITRATE.max },
});

/// Whether this browser can share a screen at all: Android's and iOS's
/// cannot.
export const canShareScreens = typeof navigator !== "undefined" && !!navigator.mediaDevices?.getDisplayMedia;

/// The microphone's processing for this device's noise setting (voice.ts):
/// the browser's own noise suppression only at "standard"; at "strong",
/// RNNoise does that job instead (noise.ts).
function microphoneOptions(deviceId?: AudioCaptureOptions["deviceId"]): AudioCaptureOptions {
  const { noise } = voiceSettings();
  const standard = noise === "standard";
  return {
    echoCancellation: true,
    autoGainControl: true,
    noiseSuppression: standard,
    voiceIsolation: standard,
    // An audio interface with a microphone on one of its two inputs is a
    // stereo device silent on one side, and Firefox captures it so. Of a
    // track with two channels LiveKit makes a stereo one, whatever
    // forceStereo says, and others would hear the voice in one ear.
    channelCount: 1,
    ...(deviceId ? { deviceId } : {}),
  };
}

/// Decoded audio louder than this (RMS of samples in -1..1, over one
/// measuring interval) shows a participant as speaking.
const SPEAKING_LEVEL = 0.01;
const MEASURE_MS = 200;
/// How often what came over the call's connection is counted, and after how
/// long without a single packet it counts as gone. One that works brings some
/// every second even with everyone muted, since the browser and the server
/// ask each other whether they are there.
const COUNT_MS = 500;
const NOTHING_MS = 2_500;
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
/// How long a conversation's call rings for those not in it.
export const RING_MS = 60_000;
/// How much longer the caller waits: someone who answers at the last moment
/// still has to connect.
const ANSWER_MS = 15_000;
/// How long the caller waits once they declined on one device, for another of
/// theirs on which they answered at the same moment.
const DECLINE_MS = 2_000;
/// How often the caller looks again whether someone on their way in is in.
const ARRIVE_MS = 1_000;
/// How long the server has to answer a join with a way into the call:
/// longer than choosing a call server and asking a second one take. From
/// there LiveKit keeps limits of its own.
const JOIN_ANSWER_MS = 30_000;

/// From when `token` is valid (Unix ms): a minute before the server made
/// it, by the server's clock, which this device's may not agree with.
function validFrom(token: string): number {
  try {
    const { nbf } = JSON.parse(atob(token.split(".")[1].replaceAll("-", "+").replaceAll("_", "/"))) as { nbf?: number };
    return (nbf ?? 0) * 1000;
  } catch {
    return 0;
  }
}

/// How long the call server has to find this device's connection poor, or fine
/// again, before that is said or no longer said.
const WEAK_MS = 6_000;

/// How long after connecting a call may still be setting up its group.
const JOINING_MS = 5_000;

const NO_MICROPHONE = "Your microphone isn't available.";
const TAKEN = "Your device has turned your microphone off, perhaps for another app. Others can't hear you.";
/// How long the microphone may be taken before the person is told: as it
/// starts or changes, it is for a moment.
const TAKEN_AFTER_MS = 5_000;
const NO_CAMERA = "Your camera isn't available.";

/// Why a call ended that the app couldn't keep or get back.
const LOST = "The connection to the call server was lost.";
const UNANSWERED = "The server didn't answer. Check your connection, then try again.";
const UNREACHED = "The call server can't be reached. Check your connection, then try again.";
/// The same address carries messages and the call server's first answer, so
/// one that let those through and not the call is most likely the network.
const BLOCKED = "Your network seems to block calls. Try another one, such as mobile data.";

/// Why `state`'s call never connected. The owner's own test of the call
/// server says elsewhere what to do.
const unreached = ({ signalled, place }: CallState) => (signalled && !place.test ? BLOCKED : UNREACHED);

type LiveKit = typeof import("livekit-client");

/// LiveKit, fetched when the first call starts rather than with the page:
/// it is most of the app's script, and most visits make no call. The
/// service worker keeps it once the app has been quiet for a while, so a
/// call waits on it only on a first visit.
let livekit: Promise<LiveKit> | null = null;
/// How the microphone is sent in the call under way.
let saving: Saving | null = null;
/// The web's port, by which it goes where nothing else gets through.
let byWeb: number | null = null;

function loadLiveKit(): Promise<LiveKit> {
  livekit ??= import("livekit-client").then(
    (lk) => {
      // Below this it writes the call server's whole address to the console.
      lk.setLogLevel("warn");
      sendEvenly(() => saving?.ptime ?? null);
      alsoByWeb(() => byWeb);
      askNoOthers();
      return lk;
    },
    (e: unknown) => {
      // Fetched again by the next call.
      livekit = null;
      throw e;
    },
  );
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
  /// No one had answered yet, and when the ringing stops.
  calling: CallState["calling"];
  ringsUntil: number;
  since: number | null;
  showing: Showing;
}

/// What this person chose to show, whether or not the connection carries
/// it now.
interface Showing {
  camera: boolean;
  sharing: boolean;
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
  /// Encrypts and decrypts the call's packets (callWorker.ts).
  worker: Worker | null;
  provider: FrameKeys;
  keys: KeySchedule;
  meters: Map<string, Meter>;
  screenSounds: Map<string, ScreenSound>;
  /// Connected, so there is something to publish the microphone to.
  joined: boolean;
  /// When it first connected, in ms.
  joinedAt: number;
  /// Since when the connection has been other than what `state.weak` says.
  weakSince: number | null;
  /// Since when the system has kept the microphone silent.
  takenSince: number | null;
  /// The person was told so.
  taken: boolean;
  /// How often its connection dropped (see `drops`).
  drops: number;
  /// Changes to the microphone, one at a time, in order.
  microphone: Promise<void>;
  /// Changes of device, one at a time, in order.
  devices: Promise<void>;
  /// The speaker last gone over to in this call, null for the system's
  /// default. What LiveKit has as the active one may never have been there,
  /// and then sound plays on the default.
  speaker: string | null | undefined;
  /// The microphone as captured, held here so it can be silenced while
  /// LiveKit is still publishing it, or publishing it again.
  captured: LocalAudioTrack | null;
  /// How the microphone is sent, once there is a room.
  saving: Saving | null;
  /// Waits to save data again.
  savingTimer: ReturnType<typeof setTimeout> | null;
  /// The noise filter failed here: the microphone goes without it until
  /// the setting changes or the call is joined again.
  unfiltered: boolean;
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
  showing: Showing;
  /// The person is picking a screen, or it is on its way to the others.
  startsSharing: Promise<unknown> | null;
  asksCamera: Promise<void> | null;
  /// The camera, from when the browser gave it until it is published.
  startsCamera: LocalTrack | null;
  /// Nothing comes through, though LiveKit hasn't said so yet.
  quiet: boolean;
  /// How many packets had come over its connection when that was last seen,
  /// and since when none has; null where the browser doesn't count them.
  came: { packets: number; since: number; seen: number } | null;
  /// Joined again by itself, and not yet said to be back.
  returning: boolean;
  /// Set while this call is an automatic rejoin not yet connected.
  rejoin: Rejoin | null;
  /// Automatic rejoins since the call last stayed connected, so one that
  /// connects and drops again and again still runs out of tries.
  tries: RejoinTries;
  noticeTimer: ReturnType<typeof setTimeout> | null;
  /// When the ringing this device started stops (Date.now), and the wait
  /// for it.
  ringsUntil: number;
  ringTimer: ReturnType<typeof setTimeout> | null;
  /// Ends a join the server hasn't answered in time.
  answerTimer: ReturnType<typeof setTimeout> | null;
  /// About when this device first joined, by the server's clock (Unix ms):
  /// a decline sent before is another call's.
  since: number | null;
  /// The one person called declined, or this account did, on another device
  /// as this one was joining.
  declined: boolean;
  /// Each other device's session in LiveKit's room, as the engine was last
  /// told: one that joins again has another.
  sessions: Map<string, string>;
  /// Who was in it then.
  told: string | null;
  /// Every device that has been in LiveKit's room since this one joined.
  met: Set<string>;
}

/// How large a picture is shown, in pixels of the screen; null while it
/// isn't.
export type ShownSize = { width: number; height: number } | null;

export class Calls {
  /// What is shown of the call.
  readonly store = new CallStore();
  subscribe = this.store.subscribe;
  snapshot = this.store.snapshot;
  private live: Live | null = null;
  /// Counts joins, so one that waited on LiveKit while a later one began
  /// gives way to it.
  private joins = 0;
  private error: string | null = null;
  private ended: CallEnd | null = null;
  /// A join, shown from the press that asked for it, before there is a
  /// call to show.
  private starting: CallState | null = null;
  /// How large each picture is shown: `device camera` or `device screen`.
  private sizes = new Map<string, ShownSize>();
  private hidden = false;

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
      if (this.live && this.gate(this.live)) this.changed();
    });
  }

  /// Applies a change to the voice settings to the call under way.
  private async settingsChanged(live: Live, was: VoiceSettings, now: VoiceSettings) {
    if (now.noise !== was.noise) {
      live.unfiltered = false;
      void this.microphone(live, () => this.denoise(live, true));
    }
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
      if (from !== to) await this.inTurn(live, () => this.use(live, room, kind, to));
    }
    if (now.quality !== was.quality) await this.suit(live, 0);
    if (now.screen !== was.screen) await this.reshare(live);
  }

  /// Runs `change` once the changes of device before it are done.
  private inTurn(live: Live, change: () => Promise<void>): Promise<void> {
    live.devices = live.devices.then(() => (this.live === live ? change() : undefined));
    return live.devices;
  }

  /// Goes over to `device`, or to the system's default for null.
  private async use(live: Live, room: Room, kind: MediaDeviceKind, device: string | null) {
    if (this.live !== live) return;
    if (kind === "audiooutput") live.speaker = undefined;
    // Firefox has no output by the name of "default".
    const standard = kind === "audiooutput" ? "" : "default";
    try {
      await room.switchActiveDevice(kind, device ?? standard, device !== null);
      if (kind === "audiooutput") {
        live.speaker = device;
        await this.speakerFor(live.context, device);
      }
      if (kind === "audioinput") void this.microphone(live, () => this.denoise(live, false));
    } catch (e) {
      console.error(`the call couldn't switch to the chosen ${kind}`, e);
      if (this.live !== live) return;
      this.error = kind === "audiooutput" ? "This browser can't choose where call sound plays." : "That device isn't available.";
      // LiveKit let go of the one before it asked for this one.
      if (kind !== "audiooutput") {
        await room.switchActiveDevice(kind, "default", false).catch((e: unknown) => this.none(live, room, kind, e));
      }
      this.changed();
    }
  }

  /// No microphone or camera can be had, though one was on.
  private none(live: Live, room: Room, kind: MediaDeviceKind, e: unknown) {
    console.error(`the call has no ${kind} left`, e);
    if (this.live !== live) return;
    if (kind === "audioinput") {
      live.state.muted = true;
      this.silence(live);
      this.error = NO_MICROPHONE;
    } else {
      live.showing.camera = false;
      this.error = NO_CAMERA;
      void room.localParticipant.setCameraEnabled(false);
    }
  }

  /// A device was plugged in or taken out. LiveKit goes over to another when
  /// the one in use is gone, and never back: what the settings choose is used
  /// again as soon as it is there.
  private async plugged(live: Live, room: Room) {
    const there = await navigator.mediaDevices.enumerateDevices();
    const { microphone, speaker, camera } = voiceSettings();
    const { Microphone, Camera } = live.lk.Track.Source;
    const isThere = (kind: MediaDeviceKind, id: string) => there.some((d) => d.kind === kind && d.deviceId === id);
    for (const [kind, chosen, source] of [["audioinput", microphone, Microphone], ["videoinput", camera, Camera]] as const) {
      const track = chosen && (room.localParticipant.getTrackPublication(source)?.track as LocalTrack | undefined);
      if (!track) continue;
      const to = isThere(kind, chosen) ? chosen : null;
      const captured = this.capturedBy(track).readyState === "live";
      // One that is on and has lost its device LiveKit sees to. One that is
      // off is captured anew as it comes on, from what is there now.
      if (captured ? !to || (await track.getDeviceId(false)) === to : !track.isMuted) continue;
      await this.use(live, room, kind, to);
    }
    if (!speaker) return;
    const to = isThere("audiooutput", speaker) ? speaker : null;
    // LiveKit may have gone over to another since, where this one was gone
    // for a moment only.
    const active = room.getActiveDevice("audiooutput");
    const moved = to ? active !== to : !["", "default"].includes(active ?? "");
    if (to !== live.speaker || moved) await this.use(live, room, "audiooutput", to);
  }

  /// Sends the screen being shared as the setting now chooses.
  private async reshare(live: Live) {
    const track = live.room?.localParticipant.getTrackPublication(live.lk.Track.Source.ScreenShare)?.track;
    if (!track) return;
    const { preset, hint } = screenPreset(live.lk, voiceSettings().screen);
    const { width, height, frameRate } = preset.resolution;
    track.mediaStreamTrack.contentHint = hint;
    try {
      await track.mediaStreamTrack.applyConstraints({ ...(width ? { width, height } : {}), frameRate });
      const parameters = track.sender?.getParameters();
      // The last is the full picture; any before it are smaller copies.
      const encoding = parameters?.encodings?.at(-1);
      if (!parameters || !encoding) return;
      encoding.maxBitrate = preset.encoding.maxBitrate;
      encoding.maxFramerate = preset.encoding.maxFramerate;
      await track.sender?.setParameters(parameters);
    } catch (e) {
      console.error("the shared screen's quality couldn't be changed", e);
    }
  }

  /// Whether data is to be saved on the microphone now (callSaving.ts).
  private saves(live: Live): boolean {
    return !!live.room && voiceSettings().quality === "low" && allOpen(live.room);
  }

  /// Sends the microphone as the setting and the others' apps now have it:
  /// with more data at once, with less after `wait` ms.
  private async suit(live: Live, wait: number) {
    const { saving } = live;
    if (!saving) return;
    const saves = this.saves(live);
    if (live.savingTimer && !saves) clearTimeout(live.savingTimer);
    if (!saves) {
      live.savingTimer = null;
      if (saving.on) saving.stop();
      return this.bitrate(live);
    }
    if (saving.on || live.savingTimer) return;
    live.savingTimer = setTimeout(() => {
      live.savingTimer = null;
      // Published anew, as how often packets leave is settled there.
      void this.microphone(live, async (room) => {
        const { captured } = live;
        const published = room.localParticipant.getTrackPublication(live.lk.Track.Source.Microphone)?.track;
        if (!captured || published !== captured || saving.on || !this.saves(live)) return;
        try {
          await room.localParticipant.unpublishTrack(captured, false);
          await this.publish(live, room, captured);
        } catch (e) {
          console.error("the microphone couldn't be published anew", e);
        }
      }).then(() => this.syncMicrophone(live));
    }, wait);
  }

  /// Publishes `track`, the microphone.
  private async publish(live: Live, room: Room, track: LocalAudioTrack) {
    const bitrate = () => live.saving!.bitrate(voiceSettings().quality);
    live.saving!.publish(this.saves(live));
    const asked = bitrate();
    await room.localParticipant.publishTrack(track, { source: live.lk.Track.Source.Microphone, audioPreset: { maxBitrate: asked } });
    // Someone came, or the setting changed, meanwhile.
    if (bitrate() !== asked) await this.bitrate(live);
  }

  /// Sends the microphone at the bitrate it is to have from now on.
  private async bitrate(live: Live) {
    const publication = live.room?.localParticipant.getTrackPublication(live.lk.Track.Source.Microphone);
    const sender = publication?.track?.sender;
    if (!publication || !sender || !live.saving) return;
    const maxBitrate = live.saving.bitrate(voiceSettings().quality);
    // For when LiveKit publishes it again by itself.
    publication.options = { ...publication.options, audioPreset: { maxBitrate } };
    const parameters = sender.getParameters();
    const encoding = parameters.encodings?.[0];
    if (!encoding) return;
    encoding.maxBitrate = maxBitrate;
    await sender.setParameters(parameters).catch((e: unknown) => console.error("the voice bitrate couldn't be changed", e));
  }

  /// Plays `context` (boosted voices) on the chosen speaker, where the
  /// browser can.
  private async speakerFor(context: AudioContext | null, speaker: string | null) {
    const settable = context as (AudioContext & { setSinkId?: (id: string) => Promise<void> }) | null;
    if (!settable?.setSinkId) return;
    await settable.setSinkId(speaker ?? "").catch((e: unknown) => console.error("boosted voices couldn't move to the speaker", e));
  }

  /// Shows the call as it now stands.
  private changed() {
    this.store.show(this.live?.state ?? this.starting, this.ended, this.error);
  }

  /// Fetches the call library ahead of a likely join: a call that rings,
  /// or a pointer on its button.
  warm = () => void loadLiveKit().catch(() => undefined);

  /// Closes the word on how the last call ended.
  dismiss = () => {
    this.ended = null;
    this.error = null;
    this.changed();
  };

  /// Joins the call at `place`, leaving any other first. What is pressed
  /// shows at once; the rest follows. Call from a click: audio playback
  /// needs the person's gesture. `first` is done before the server is
  /// asked; if it fails, what the last call ended with stands again.
  async join(place: CallPlace, rejoin: Rejoin | null = null, first?: () => Promise<unknown>) {
    const { where, channel, title, canSpeak, canVideo, canShareScreen } = place;
    const attempt = ++this.joins;
    const calls = place.kind !== "community" && !place.underWay && !place.test;
    const state: CallState = {
      place,
      where,
      channel,
      title,
      status: rejoin ? "reconnecting" : "connecting",
      calling: rejoin ? rejoin.calling : calls ? "calling" : null,
      rejoin: rejoin ? { attempt: rejoin.attempt, of: REJOIN_DELAYS_MS.length } : null,
      settling: true,
      rejoined: rejoin !== null,
      notice: null,
      signalled: false,
      canSpeak,
      canVideo,
      canShareScreen,
      camera: false,
      sharing: false,
      cameraStopped: false,
      sharingStopped: false,
      muted: !canSpeak || (rejoin?.muted ?? false),
      deafened: rejoin?.deafened ?? false,
      mutedBeforeDeafen: rejoin?.mutedBeforeDeafen ?? null,
      talking: false,
      mutedSpeech: false,
      weak: null,
      audioBlocked: false,
      encrypted: null,
      participants: [],
    };
    this.starting = state;
    const before = rejoin ? null : this.missed();
    const { ended } = this;
    const left = this.end(null);
    this.ended = null;
    this.error = null;
    this.changed();
    before?.();
    await left;
    try {
      await first?.();
    } catch (e) {
      if (attempt === this.joins) {
        this.starting = null;
        this.ended = ended;
        this.changed();
      }
      throw e;
    }
    if (attempt !== this.joins) return;
    let lk: LiveKit;
    try {
      lk = await loadLiveKit();
    } catch (e) {
      // Gone with this tab's release before the service worker had kept it
      // (sw/sw.js, `LATE`): the release there now has its own.
      const gone = await replaced();
      if (attempt !== this.joins) return;
      if (gone) return location.reload();
      loadFailed();
      console.error("the call library couldn't be loaded", e);
      this.starting = null;
      this.ended = { place, how: "failed", text: "Calls couldn't load. Check your connection, then try again." };
      this.changed();
      return;
    }
    if (attempt !== this.joins) return;
    const provider = frameKeys(lk);
    const live: Live = {
      lk,
      state,
      room: null,
      worker: null,
      provider,
      keys: new KeySchedule(
        provider,
        () => live.room?.localParticipant.identity ?? null,
        (error) => {
          console.error("a call key couldn't be set or overwritten; leaving the call", error);
          if (this.live === live) void this.end({ how: "dropped", text: "This device couldn't update the call's encryption keys." });
        },
      ),
      meters: new Map(),
      screenSounds: new Map(),
      joined: false,
      joinedAt: 0,
      weakSince: null,
      takenSince: null,
      taken: false,
      drops: 0,
      microphone: Promise.resolve(),
      devices: Promise.resolve(),
      captured: null,
      saving: null,
      savingTimer: null,
      unfiltered: false,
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
      showing: { camera: false, sharing: false },
      startsSharing: null,
      asksCamera: null,
      startsCamera: null,
      quiet: false,
      came: null,
      returning: rejoin !== null,
      rejoin,
      tries: new RejoinTries(rejoin?.attempt ?? 0),
      noticeTimer: null,
      ringsUntil: rejoin?.ringsUntil ?? Infinity,
      ringTimer: null,
      answerTimer: null,
      since: rejoin?.since ?? null,
      declined: false,
      sessions: new Map(),
      told: null,
      speaker: undefined,
      met: new Set(),
    };
    this.live = live;
    this.starting = null;
    this.changed();
    if (rejoin) {
      const online = await waitToRejoin(REJOIN_DELAYS_MS[rejoin.attempt - 1]);
      if (this.live !== live) return;
      if (!online) {
        const minutes = OFFLINE_LIMIT_MS / 60_000;
        await this.end({ how: "dropped", text: `This device was offline for ${minutes} minutes.` });
        return;
      }
    }
    live.answerTimer = setTimeout(() => {
      if (this.live === live) void this.failed(live, UNANSWERED);
    }, JOIN_ANSWER_MS);
    try {
      await this.client.request({ op: "joinCall", where, channel });
    } catch (e) {
      // A later join, or a leave, may have replaced this call meanwhile.
      if (this.live === live) await this.failed(live, (e as Error).message);
    }
  }

  // -- Calling people ---------------------------------------------------------

  /// The call this device made is on, and rings for `RING_MS`.
  private ring(live: Live) {
    if (live.state.calling !== "calling") return;
    if (live.ringsUntil === Infinity) live.ringsUntil = Date.now() + RING_MS + ANSWER_MS;
    const over = () => {
      if (this.live !== live || live.state.calling !== "calling") return;
      if (this.arriving(live)) {
        live.ringTimer = setTimeout(over, ARRIVE_MS);
      } else if (live.state.place.kind === "direct") {
        // As when the caller hangs up: nobody is left listening to an
        // empty call, and nobody's microphone stays open for it.
        this.missed()?.();
        void this.end({ how: "noAnswer", text: "" });
      } else {
        live.state.calling = "unanswered";
        this.changed();
      }
    };
    live.ringTimer = setTimeout(over, Math.max(0, live.ringsUntil - Date.now()));
  }

  /// Someone else is in LiveKit's room, if not yet in the call's group:
  /// they have answered. LiveKit names each by their identity.
  private arriving(live: Live): boolean {
    const me = live.room?.localParticipant.name;
    return [...(live.room?.remoteParticipants.values() ?? [])].some((p) => !p.name || p.name !== me);
  }

  /// Someone this device called is in the call.
  private answered(live: Live) {
    if (!live.state.calling) return;
    const mine = live.state.participants.find((p) => p.me)?.identity;
    if (!mine || !live.state.participants.some((p) => p.identity && p.identity !== mine)) return;
    live.state.calling = null;
    if (live.ringTimer) clearTimeout(live.ringTimer);
  }

  /// What leaves a line in the conversation for those who didn't answer,
  /// if this device's call rang for them and no one came.
  private missed(): (() => void) | null {
    const live = this.live;
    if (!live?.state.calling || live.declined || live.ringsUntil === Infinity || this.arriving(live)) return null;
    const { where, channel } = live.state;
    return () =>
      void this.client
        .request({ op: "callNote", where, channel, note: "missed" })
        .catch((e: unknown) => console.error("the missed call couldn't be noted in the conversation", e));
  }

  /// The other person in a direct conversation declined its call, at `at`.
  private declined(live: Live, at: number) {
    if (live.state.calling !== "calling" || live.state.place.kind !== "direct") return;
    if (at < (live.since ?? 0)) return;
    live.declined = true;
    setTimeout(() => {
      // Answered on another of their devices, on its way in by now.
      if (this.live !== live || live.state.calling !== "calling" || this.arriving(live)) return;
      void this.end({ how: "declined", text: "" });
    }, DECLINE_MS);
  }

  // -- Staying in it ------------------------------------------------------------

  /// The call `live` couldn't go on: an automatic rejoin tries again while
  /// it has tries left; anything else ends with `message`.
  private async failed(live: Live, message: string) {
    if (live.rejoin) await this.dropped(live);
    else await this.end({ how: "failed", text: message });
  }

  /// The connection under `live` dropped without anyone meaning it to:
  /// join again, keeping mute and deafen as they were, after a wait that
  /// grows with each try; after the last, end and say so.
  private async dropped(live: Live) {
    // LiveKit's Disconnected and a failed connect can both report one drop.
    if (this.live !== live) return;
    const attempt = live.tries.next();
    if (attempt === null) {
      await this.end({ how: "dropped", text: live.rejoin && live.state.signalled ? BLOCKED : "We tried to reconnect, but couldn't." });
      return;
    }
    const { place, muted, deafened, mutedBeforeDeafen, calling, cameraStopped, sharingStopped } = live.state;
    const { ringsUntil, since } = live;
    // A try that never connected still has what the drop before it took.
    const showing = live.rejoin?.showing ?? {
      camera: live.showing.camera || cameraStopped,
      sharing: live.showing.sharing || sharingStopped,
    };
    await this.join(place, { attempt, muted, deafened, mutedBeforeDeafen, calling, ringsUntil, since, showing });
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
    this.starting = null;
    this.ended = null;
    const note = this.missed();
    const left = this.end(null);
    this.changed();
    note?.();
    await left;
  }

  /// The call as it stands, from the press that asked for it on: mute and
  /// deafen hold from then, whatever the connection does.
  private get state(): CallState | null {
    return this.live?.state ?? this.starting;
  }

  async setMuted(muted: boolean) {
    const { live, state } = this;
    if (!state || (!muted && !state.canSpeak)) return;
    state.muted = muted;
    // Unmuting while deafened undeafens too: someone speaking wants to
    // hear the answer.
    if (!muted && state.deafened) {
      state.deafened = false;
      state.mutedBeforeDeafen = null;
      if (live) this.gate(live);
    }
    const done = live && this.syncMicrophone(live, NO_MICROPHONE);
    this.changed();
    await done;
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

  /// Whether the microphone is to be heard now: unmuted and, with push to
  /// talk, the talk key held.
  private sends(live: Live): boolean {
    const { canSpeak, muted } = live.state;
    return canSpeak && !muted && (voiceSettings().mode === "voice" || live.talkHeld);
  }

  /// Stops the microphone at once. LiveKit's own way waits while it
  /// reconnects or publishes, when what is said may still be heard; a track
  /// it has muted stays so when it is published or captured again. With push
  /// to talk it goes on as silence instead, so that nobody but the others in
  /// the call can tell when the key is held.
  private silence(live: Live) {
    live.state.talking = false;
    const track = live.captured;
    if (!track) return;
    this.open(track, false);
    this.hush(live, track, true);
    if (live.state.muted || !live.state.canSpeak) void track.mute();
  }

  /// Lets the microphone through, or nothing, on both sides of the noise
  /// filter: whichever was there when it was last closed.
  private open(track: LocalAudioTrack, on: boolean) {
    this.capturedBy(track).enabled = on;
    track.mediaStreamTrack.enabled = on;
  }

  /// Has the worker send silence for `track`, or what it hears: LiveKit
  /// turns the microphone on by itself as it captures it again.
  private hush(live: Live, track: LocalAudioTrack, on: boolean) {
    live.worker?.postMessage({ kind: "hush", track: track.mediaStreamID, on } satisfies Hush);
  }

  /// Tells later whether the connection was away at any time from now on:
  /// what LiveKit was to publish then fails with nothing wrong with the device.
  private drops(live: Live): () => boolean {
    const { drops } = live;
    const { status } = live.state;
    return () => status !== "connected" || live.drops !== drops;
  }

  /// As `onDevice` for `live`: once that is over, nothing is opened any more.
  private capture<T>(live: Live, chosen: string | null, ask: (deviceId?: { exact: string }) => Promise<T>): Promise<T> {
    return onDevice(chosen, (deviceId) => {
      if (this.live !== live) throw new Error("the call ended");
      return ask(deviceId);
    });
  }

  /// Brings the microphone in line with mute and push to talk: captured
  /// whenever unmuted, and heard only while it `sends`. With push to talk
  /// the microphone is published as silence, so nothing is heard before
  /// the key is first held. What is chosen meanwhile counts, not what was
  /// when this began.
  private syncMicrophone(live: Live, failure = NO_MICROPHONE): Promise<void> {
    if (!this.sends(live)) this.silence(live);
    return this.microphone(live, async (room) => {
      const state = live.state;
      const participant = room.localParticipant;
      const source = live.lk.Track.Source.Microphone;
      const published = () => participant.getTrackPublication(source)?.track;
      const dropped = this.drops(live);
      try {
        // Waits while LiveKit publishes it again after a new connection.
        if (!published() && live.captured) await participant.setMicrophoneEnabled(false);
        if (state.canSpeak && !state.muted && !published()) {
          live.captured?.stop();
          live.captured = null;
          const track = await this.capture(live, voiceSettings().microphone, (id) => live.lk.createLocalAudioTrack(microphoneOptions(id)));
          live.captured = track;
          try {
            if (!this.sends(live)) this.silence(live);
            // Ended while the browser asked for the microphone.
            if (this.live !== live) throw new Error("the call ended");
            await this.publish(live, room, track);
          } catch (e) {
            track.stop();
            live.captured = null;
            if (this.live !== live) return;
            throw e;
          }
        }
        if (state.canSpeak && !state.muted) {
          await participant.setMicrophoneEnabled(true);
          const track = published() as LocalAudioTrack | undefined;
          // The talk key may have been let go meanwhile.
          if (!this.sends(live)) this.silence(live);
          else if (track) {
            this.hush(live, track, false);
            this.open(track, true);
          }
        }
        if (state.canSpeak && !state.muted) await this.denoise(live, false);
        if (this.sends(live)) {
          state.talking = true;
          this.works(NO_MICROPHONE);
        } else this.silence(live);
      } catch (e) {
        // What becomes of it is no fault of the call that may be on by now.
        if (this.live !== live) return;
        console.error("the microphone couldn't be turned on or off", e);
        if (dropped()) {
          this.silence(live);
          // Once the connection is back it is tried again; it may be already.
          if (state.status === "connected") void this.syncMicrophone(live, failure).then(() => this.changed());
          return;
        }
        state.muted = true;
        this.silence(live);
        this.error = failure;
      }
    });
  }

  /// Mutes if unmuted and unmutes if muted: the mute key's press.
  toggleMuted() {
    if (this.state) void this.setMuted(!this.state.muted);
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
      if (this.live !== live || !room || !live.joined) return;
      return change(room);
    });
    return live.microphone;
  }

  /// Brings the microphone in line with the noise setting: the browser's
  /// processing, by capturing again with its options when `recapture`, and
  /// RNNoise on or off. A filter that fails leaves the microphone as
  /// captured, and says so; a microphone that can't be captured again is
  /// muted.
  private async denoise(live: Live, recapture: boolean) {
    const track = live.room?.localParticipant.getTrackPublication(live.lk.Track.Source.Microphone)?.track as LocalAudioTrack | undefined;
    if (!track) return;
    try {
      if (recapture) await this.capture(live, voiceSettings().microphone, (id) => track.restartTrack(microphoneOptions(id)));
    } catch (e) {
      if (this.live !== live) return;
      console.error("the microphone couldn't be captured again", e);
      live.state.muted = true;
      this.silence(live);
      this.error = NO_MICROPHONE;
      this.changed();
      return;
    }
    if (this.live !== live) return;
    const strong = voiceSettings().noise === "strong" && !live.unfiltered;
    const filter = new NoiseFilter((e) => {
      this.unfilter(live, e);
      void this.microphone(live, () => this.denoise(live, false));
    });
    try {
      if (strong && !track.getProcessor()) await track.setProcessor(filter);
      if (!strong && track.getProcessor()) await track.stopProcessor();
    } catch (e) {
      this.unfilter(live, e);
    }
  }

  /// Goes on without the noise filter, which failed with `e`.
  private unfilter(live: Live, e: unknown) {
    console.error("the noise filter failed; the microphone goes without it", e);
    live.unfiltered = true;
    if (this.live !== live) return;
    this.error = "Noise suppression isn't working. Others hear you without it.";
    this.changed();
  }

  /// Starts or stops sharing a screen. The browser asks which screen,
  /// window or tab; closing its picker shares nothing and is no error.
  async setSharing(on: boolean) {
    const live = this.live;
    if (!live?.room || (on && (!live.state.canShareScreen || !canShareScreens || live.startsSharing))) return;
    if (!on) live.showing.sharing = false;
    const dropped = this.drops(live);
    try {
      if (on) {
        const starts = this.shareScreen(live, live.room);
        live.startsSharing = starts;
        const screen = await starts.finally(() => (live.startsSharing = null));
        live.showing.sharing = true;
        live.state.sharingStopped = false;
        // Stopped from the browser's own bar, or its window closed; a
        // connection that drops doesn't end the capture so.
        screen.addEventListener("ended", () => (live.showing.sharing = false), { once: true });
      } else {
        // Its sound may still be on its way.
        await live.startsSharing?.catch(() => {});
        await live.room.localParticipant.setScreenShareEnabled(false);
      }
    } catch (e) {
      if (this.live !== live) return;
      const name = (e as Error).name;
      if (name !== "NotAllowedError" && name !== "AbortError") {
        console.error("the screen couldn't be shared", e);
        // Only a press may bring the browser's picker again.
        if (on && dropped()) live.state.sharingStopped = true;
        else this.error = "Your screen couldn't be shared.";
      }
    }
    this.roster(live);
  }

  /// Shares the screen the person picks, and its sound where there is one:
  /// both or neither. LiveKit's own `setScreenShareEnabled` fails with the
  /// first of the two, and still publishes the other, captured no more, once
  /// a dropped connection is back: nobody sees it, and it passes for a screen
  /// being shared.
  private async shareScreen(live: Live, room: Room): Promise<MediaStreamTrack> {
    const capture = screenCapture(live.lk);
    const tracks = await live.lk.createLocalScreenTracks(capture);
    const screen = tracks[0].mediaStreamTrack;
    screen.contentHint = capture.contentHint;
    const me = room.localParticipant;
    // Ended while the person was choosing.
    if (this.live !== live) {
      for (const track of tracks) track.stop();
      throw new Error("the call ended");
    }
    const publishing = tracks.map((track) => me.publishTrack(track, screenPublish(live.lk)));
    try {
      await Promise.all(publishing);
    } catch (e) {
      for (const track of tracks) track.stop();
      await Promise.allSettled(publishing);
      await Promise.allSettled(tracks.map((track) => me.unpublishTrack(track)));
      throw e;
    }
    return screen;
  }

  async setCamera(on: boolean) {
    const live = this.live;
    if (!live?.room || (on && !live.state.canVideo)) return;
    if (!on) live.showing.camera = false;
    const dropped = this.drops(live);
    try {
      if (on) await this.startCamera(live, live.room);
      else await live.room.localParticipant.setCameraEnabled(false);
      if (this.live !== live) return;
      if (on) {
        live.showing.camera = true;
        live.state.cameraStopped = false;
        this.works(NO_CAMERA);
      }
    } catch (e) {
      if (this.live !== live) return;
      console.error("the camera couldn't be turned", on ? "on" : "off", e);
      if (on && dropped()) live.state.cameraStopped = true;
      else this.error = NO_CAMERA;
    }
    this.roster(live);
  }

  /// LiveKit's own `setCameraEnabled` goes on with a call that ended while
  /// the browser asked for the camera, whose light then stays on until the
  /// publishing gives up, a quarter of a minute later.
  private async startCamera(live: Live, room: Room) {
    const me = room.localParticipant;
    if (me.getTrackPublication(live.lk.Track.Source.Camera)) return void (await me.setCameraEnabled(true));
    if (live.asksCamera) return live.asksCamera;
    live.asksCamera = (async () => {
      const [track] = await this.capture(live, voiceSettings().camera, (deviceId) => me.createTracks({ video: deviceId ? { deviceId } : true }));
      live.startsCamera = track;
      try {
        if (this.live !== live) throw new Error("the call ended");
        await me.publishTrack(track);
      } catch (e) {
        track.stop();
        throw e;
      } finally {
        live.startsCamera = null;
      }
    })();
    await live.asksCamera.finally(() => (live.asksCamera = null));
  }

  /// Leaves off what stopped when the call dropped, and stops saying so.
  leaveOff() {
    if (!this.live) return;
    this.live.state.cameraStopped = false;
    this.live.state.sharingStopped = false;
    this.changed();
  }

  /// Deafening mutes the microphone too; undeafening puts it back as it
  /// was before.
  setDeafened(deafened: boolean) {
    const { live, state } = this;
    if (!state || state.deafened === deafened) return;
    state.deafened = deafened;
    if (live) this.gate(live);
    if (deafened) {
      state.mutedBeforeDeafen = state.muted;
      if (!state.muted) void this.setMuted(true);
    } else {
      const restore = state.mutedBeforeDeafen === false;
      state.mutedBeforeDeafen = null;
      if (restore) void this.setMuted(false);
    }
    this.changed();
  }

  /// Ends the call here, at once on the screen; `end` is what to tell the
  /// person of it. The engine leaves its call too, unless it was the
  /// engine that left (`byEngine`).
  private async end(end: Omit<CallEnd, "place"> | null, byEngine = false) {
    const live = this.live;
    if (!live) return;
    this.live = null;
    this.error = null;
    this.ended = end && { place: live.state.place, ...end };
    this.changed();
    live.keys.stop();
    live.captured?.stop();
    live.startsCamera?.stop();
    if (!byEngine) {
      void this.client
        .request({ op: "leaveCall", where: live.state.where, channel: live.state.channel })
        .catch(() => undefined);
    }
    if (live.meterTimer) clearInterval(live.meterTimer);
    if (live.releaseTimer) clearTimeout(live.releaseTimer);
    if (live.noticeTimer) clearTimeout(live.noticeTimer);
    if (live.ringTimer) clearTimeout(live.ringTimer);
    if (live.answerTimer) clearTimeout(live.answerTimer);
    if (live.savingTimer) clearTimeout(live.savingTimer);
    for (const { playback } of live.meters.values()) playback.stop();
    for (const { element } of live.screenSounds.values()) element.remove();
    this.stopOwnLevel(live);
    await live.room?.disconnect().catch(() => {});
    // LiveKit leaves it running, one for each call.
    live.worker?.terminate();
    await live.context?.close().catch(() => {});
  }

  private async event(where: string, event: CallEvent) {
    const live = this.live;
    if (!live || live.state.where !== where || live.state.channel !== event.channel) return;
    switch (event.type) {
      case "callToken":
        if (live.answerTimer) clearTimeout(live.answerTimer);
        await this.connect(live, event.url, event.token);
        break;
      case "callKeys":
        void live.keys.keys(event).then(() => this.roster(live));
        break;
      case "callUnentitled":
        void live.keys.unentitledDevices(event.devices).then(() => this.roster(live));
        break;
      case "callLeft":
        await this.end({ how: live.state.status === "connecting" ? "failed" : "removed", text: event.message }, true);
        break;
      case "callDeclined":
        if (!event.mine) this.declined(live, event.at);
        else if (live.state.status === "connecting" && !live.state.calling) live.declined = true;
        break;
    }
  }

  private async connect(live: Live, url: string, token: string) {
    live.since ??= validFrom(token);
    const { Room, RoomEvent, Track, DisconnectReason } = live.lk;
    const { microphone, camera, speaker } = voiceSettings();
    const worker = new Worker(new URL("./callWorker.ts", import.meta.url), { type: "module" });
    live.worker = worker;
    // The owner's test is to find the call server's own ports shut.
    byWeb = live.state.place.test ? null : webPort(url);
    live.saving = saving = new Saving((form) => worker.postMessage(form));
    const room = new Room({
      audioCaptureDefaults: microphoneOptions(microphone ?? undefined),
      ...(camera ? { videoCaptureDefaults: { deviceId: camera } } : {}),
      ...(speaker ? { audioOutput: { deviceId: speaker } } : {}),
      // Simulcast layers no one watches aren't sent. adaptiveStream stays
      // off: it pauses video not shown in an element LiveKit attached, and
      // the app shows video from the track itself.
      dynacast: true,
      publishDefaults: {
        // Opus in mono, sent alike whether anyone speaks or not
        // (callSound.ts). RED is off under end-to-end encryption.
        dtx: false,
        forceStereo: false,
      },
      e2ee: {
        keyProvider: live.provider,
        worker: live.worker,
      },
    });
    live.room = room;
    const report = () => {
      if (this.live !== live) return;
      this.tellSoon(live);
      void this.suit(live, SAVING_AFTER_MS);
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
      .on(RoomEvent.TrackMuted, (pub: TrackPublication, p: Participant) => {
        if (p === room.localParticipant) this.lost(live, pub);
        this.roster(live);
      })
      .on(RoomEvent.TrackUnmuted, () => this.roster(live))
      .on(RoomEvent.TrackPublished, () => this.roster(live))
      .on(RoomEvent.ConnectionQualityChanged, () => this.roster(live))
      .on(RoomEvent.MediaDevicesChanged, () => {
        const failed = (e: unknown) => console.error("the call couldn't see to a changed device", e);
        void this.inTurn(live, () => this.plugged(live, room).catch(failed));
      })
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
        this.tellRoom(live, true);
        // LiveKit says nothing if it couldn't publish the microphone again.
        void this.syncMicrophone(live).then(() => this.changed());
      })
      .on(RoomEvent.Disconnected, (reason?: DisconnectReason) => {
        if (this.live !== live) return;
        // A call that never connected didn't drop: it failed to start, and
        // connect's own error says why. An automatic rejoin goes on trying.
        const established = live.state.status !== "connecting";
        if (established && rejoins(reason, DisconnectReason)) void this.dropped(live);
        else if (reason === DisconnectReason.PARTICIPANT_REMOVED) void this.end({ how: "removed", text: "You were taken out of it." });
        else void this.end({ ...(established ? { how: "dropped", text: LOST } : { how: "failed", text: unreached(live.state) }) });
      });
    try {
      await room.setE2EEEnabled(true);
      await room.connect(url, token);
    } catch (e) {
      console.error("the call couldn't connect", e);
      if (this.live === live) await this.failed(live, unreached(live.state));
      return;
    }
    if (this.live !== live) {
      await room.disconnect().catch(() => {});
      return;
    }
    live.state.status = "connected";
    live.joined = true;
    live.joinedAt = Date.now();
    live.tries.connected();
    if (live.rejoin) {
      live.state.cameraStopped = live.rejoin.showing.camera && live.state.canVideo;
      live.state.sharingStopped = live.rejoin.showing.sharing && live.state.canShareScreen;
      live.rejoin = null;
      live.state.rejoin = null;
      this.returned(live);
    } else if (live.state.place.kind !== "community" && !live.state.place.test && room.remoteParticipants.size === 0) {
      // Answered here, but declined on another device before this one was in:
      // the caller has gone, and isn't rung for it.
      if (live.declined) return void this.end({ how: "removed", text: "It was declined on one of your devices." });
      // Whoever was in it has left: being the first there rings the others.
      live.state.calling = "calling";
    }
    this.ring(live);
    this.changed();
    await live.keys.connected();
    report();
    await this.syncMicrophone(live, `${NO_MICROPHONE} You can still listen.`);
    // Left while the browser asked for the microphone.
    if (this.live !== live) return;
    live.meterTimer = setInterval(() => void this.measure(live), MEASURE_MS);
    this.changed();
  }

  /// Tells the engine who is in the room. LiveKit takes everyone out of it as
  /// it connects anew, and says only then that it does: nobody left, so the
  /// engine hears who is in it once the connection is `back`.
  private tellRoom(live: Live, back = false) {
    const { room } = live;
    if (this.live !== live || !room || live.state.status === "reconnecting") return;
    const me = room.localParticipant.identity;
    const tell = (others: string[], back: boolean) => {
      const devices = [me, ...others];
      if (!back && live.told === devices.join()) return;
      live.told = devices.join();
      const asked = this.client.request({ op: "callRoom", where: live.state.where, channel: live.state.channel, devices, back });
      // Not heard: the same list is worth telling again.
      asked.catch(() => (live.told = null));
      quietly(asked);
    };
    const others = [...room.remoteParticipants.keys()];
    const stayed = others.filter((device) => !this.anew(live, device));
    live.sessions = new Map([...room.remoteParticipants].map(([device, { sid }]) => [device, sid]));
    // Whoever left and came back unseen has lost the call's group with it.
    if (stayed.length < others.length) tell(stayed, false);
    tell(others, back);
  }

  /// Tells it once LiveKit has said all it has to say now.
  private tellSoon(live: Live) {
    queueMicrotask(() => this.tellRoom(live));
  }

  /// Whether `device` joined LiveKit's room again since the engine was last
  /// told who is in it.
  private anew(live: Live, device: string): boolean {
    const was = live.sessions.get(device);
    return was !== undefined && was !== live.room?.remoteParticipants.get(device)?.sid;
  }

  /// The call is back once it has both its connection and its keys:
  /// until then no one in it can hear anyone.
  private returned(live: Live) {
    if (!live.returning || live.state.status !== "connected" || live.state.settling) return;
    live.returning = false;
    this.notice(live, "Reconnected.");
  }

  /// What `fault` said was missing is there again.
  private works(fault: string) {
    if (this.error?.startsWith(fault)) this.error = null;
  }

  /// LiveKit mutes the microphone or camera when its device is gone and no
  /// other takes its place: whoever goes on speaking has to know.
  private lost(live: Live, { source, track }: TrackPublication) {
    if (this.live !== live || !track || this.capturedBy(track as LocalTrack).readyState !== "ended") return;
    const { Microphone, Camera } = live.lk.Track.Source;
    if (source === Microphone && !live.state.muted) {
      live.state.muted = true;
      live.state.talking = false;
      this.error = NO_MICROPHONE;
    } else if (source === Camera && live.showing.camera) {
      live.showing.camera = false;
      this.error = NO_CAMERA;
    }
  }

  /// LiveKit is getting the connection back by itself.
  private reconnecting(live: Live) {
    if (this.live !== live || live.state.status !== "connected") return;
    live.drops++;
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
    // The figures are worked out only while someone reads them.
    const count = this.store.watched && now - live.statsAt >= STATS_MS;
    if (count) live.statsAt = now;
    try {
      // Together, so the browser answers them from one look at the
      // connection; someone muted is silent without asking.
      await Promise.all([...live.meters.values()].map((m) => (count || !m.publication.isMuted) && this.read(m, count)));
      if (count) await this.readSent(live);
      await this.countCome(live, now);
    } finally {
      live.measuring = false;
    }
    if (this.live !== live) return;
    // A track's encrypted mark can change without an event this page
    // hears, so who may be played is checked again on every reading.
    let changed = this.gate(live);
    if (changed) this.resize(live);
    this.listenForQuiet(live, now);
    changed = this.weigh(live, now) || changed;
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
    }
    if (count) {
      this.store.measured(new Map(live.state.participants.map((p) => [p.device, p.me ? live.ownStats : (live.meters.get(p.device)?.stats ?? null)])));
    }
    if (changed) this.changed();
  }

  /// What this device sends over, and what it hears over: a connection each.
  private media(live: Live) {
    const heard = [...live.meters.values()].find((m) => m.publication.track);
    return [live.captured?.sender, heard?.publication.track?.receiver].filter((m) => !!m);
  }

  private async countCome(live: Live, now: number) {
    const was = live.came;
    if (was && now - was.seen < COUNT_MS) return;
    let packets: number | null = null;
    for (const media of this.media(live)) {
      const report = await media.getStats?.().catch(() => undefined);
      report?.forEach((entry: { type: string; packetsReceived?: number }) => {
        if (entry.type === "transport" && entry.packetsReceived !== undefined) packets = (packets ?? 0) + entry.packetsReceived;
      });
    }
    // A page that slept counted nothing meanwhile.
    const goesOn = was !== null && packets === was.packets && now - was.seen < NOTHING_MS;
    live.came = packets === null ? null : { packets, since: goesOn ? was.since : now, seen: now };
  }

  /// The browser misses the other side after some seconds, six or seven where
  /// everything hangs; LiveKit says so only when its own connection to the
  /// server gives up, which may be ten seconds later. Until then it would look
  /// as if nobody spoke.
  private listenForQuiet(live: Live, now: number) {
    const { room } = live;
    const ice = this.media(live)[0]?.transport?.iceTransport?.state;
    const nothing = live.came !== null && now - live.came.since >= NOTHING_MS;
    const gone = nothing || ice === "disconnected" || ice === "failed";
    if (gone && live.state.status === "connected") {
      live.quiet = true;
      this.reconnecting(live);
    } else if (live.quiet && !gone) {
      live.quiet = false;
      // Else LiveKit is at it by now, and says when it is done.
      if (room?.state !== "connected" || live.state.status !== "reconnecting") return;
      live.state.status = "connected";
      this.changed();
      this.tellRoom(live, true);
      void this.syncMicrophone(live).then(() => this.changed());
    }
  }

  /// Notes a connection too poor for the call, which goes on all the same,
  /// and whether less data can be had from here. True if what shows changed.
  private weigh(live: Live, now: number): boolean {
    const { room, state } = live;
    const quality = room?.localParticipant.connectionQuality;
    const poor = quality === "poor" || quality === "lost";
    if (poor === (state.weak !== null)) live.weakSince = null;
    else live.weakSince ??= now;
    const over = live.weakSince !== null && now - live.weakSince >= WEAK_MS;
    const saves = !!room && state.canSpeak && !state.muted && voiceSettings().quality !== "low" && allOpen(room);
    const weak = (state.weak !== null) !== over ? (saves ? "saves" : "plain") : null;
    if (weak === state.weak) return false;
    state.weak = weak;
    return true;
  }

  /// Reads this device's own microphone: whether it is speaking, and
  /// whether it is speaking while muted. True if what shows changed.
  private measureOwn(live: Live, now: number): boolean {
    const track = live.room?.localParticipant.getTrackPublication(live.lk.Track.Source.Microphone)?.track as
      | LocalAudioTrack
      | undefined;
    const source = track && this.capturedBy(track);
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
    // Taken by the system, for a phone call say: it isn't over, but silent,
    // and LiveKit stops sending it.
    if (!own?.source.muted || !live.state.talking) live.takenSince = null;
    else live.takenSince ??= now;
    const taken = live.takenSince !== null && now - live.takenSince >= TAKEN_AFTER_MS;
    const was = this.error;
    if (!taken) this.works(TAKEN);
    // Once, so that what else goes wrong meanwhile is said too.
    else if (!live.taken) this.error = TAKEN;
    live.taken = taken;
    const told = this.error !== was;
    if (!own) return told;
    const level = own.meter.level();
    if (level > SPEAKING_LEVEL) live.ownLoudAt = now;
    own.loudSince = level > MUTED_SPEECH_LEVEL ? (own.loudSince ?? now) : null;
    if (!live.state.talking && own.loudSince !== null && now - own.loudSince >= MUTED_SPEECH_AFTER_MS) {
      own.mutedSpeechUntil = now + MUTED_SPEECH_SHOWN_MS;
    }
    const mutedSpeech = !live.state.talking && now < own.mutedSpeechUntil;
    if (mutedSpeech === live.state.mutedSpeech) return told;
    live.state.mutedSpeech = mutedSpeech;
    return true;
  }

  /// What `track` captures, before the noise filter: its
  /// `mediaStreamTrack` is what comes out of that, which goes on as silence
  /// when the microphone is gone.
  private capturedBy(track: LocalTrack): MediaStreamTrack {
    const processor = track.getProcessor();
    return (processor instanceof NoiseFilter && processor.input) || track.mediaStreamTrack;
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
    for (const device of inRoom) live.met.add(device);
    // LiveKit may take one session for another without a word.
    if ([...inRoom].some((device) => device !== me && this.anew(live, device))) this.tellSoon(live);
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
    if (live.keys.current.size > 0) {
      live.state.settling = false;
      this.returned(live);
    } else if (live.joined && !live.state.settling) {
      // Out of the call's group, as after a long sleep: until it is let in
      // again nobody hears it, nor it them.
      live.state.settling = true;
      // As people join at once, their groups may replace one another first.
      if (Date.now() - live.joinedAt > JOINING_MS) live.state.rejoined = live.returning = true;
    }
    const microphone = live.lk.Track.Source.Microphone;
    live.state.participants = [...devices].map((device) => {
      const sender: Participant | undefined = device === me ? room?.localParticipant : room?.remoteParticipants.get(device);
      const voice = sender?.getTrackPublication(microphone);
      return {
        device,
        identity: live.keys.current.get(device)?.identity ?? null,
        joining: !live.keys.current.has(device),
        leaving: live.state.status === "connected" && live.met.has(device) && !inRoom.has(device),
        speaking: was.get(device)?.speaking ?? false,
        me: device === me,
        video: null,
        screen: null,
        muted: device === me ? !live.state.talking : !voice || voice.isMuted,
        quality: (sender?.connectionQuality ?? "unknown") as Quality,
      };
    });
    this.answered(live);
    this.gate(live);
    this.resize(live);
    this.changed();
  }

  /// How large a picture is shown, so the call server sends it no larger,
  /// and not at all while it isn't shown.
  show(device: string, source: "camera" | "screen", size: ShownSize) {
    const key = `${device} ${source}`;
    const was = this.sizes.get(key);
    if (was === size || (was && size && was.width === size.width && was.height === size.height)) return;
    const there = this.live?.state.participants.find((p) => p.device === device)?.[source === "camera" ? "video" : "screen"];
    // One that ended starts afresh when it comes again.
    if (there || size) this.sizes.set(key, size);
    else this.sizes.delete(key);
    if (this.live) this.resize(this.live);
  }

  /// Whether the person has put all pictures away: none is sent then, one
  /// that starts later included.
  hide(hidden: boolean) {
    this.hidden = hidden;
    if (this.live) this.resize(this.live);
  }

  private resize(live: Live) {
    for (const p of live.state.participants) {
      const sender = live.room?.remoteParticipants.get(p.device);
      for (const [source, of] of [["camera", live.lk.Track.Source.Camera], ["screen", live.lk.Track.Source.ScreenShare]] as const) {
        const key = `${p.device} ${source}`;
        const size = this.hidden ? null : this.sizes.get(key);
        const publication = sender?.getTrackPublication(of) as RemoteTrackPublication | undefined;
        // One that may not be shown (callMedia.ts) has no place to go by.
        const playable = source === "camera" ? p.video : p.screen;
        if (size === undefined || !playable || !publication?.isSubscribed) continue;
        // Each does nothing when asked again for what it has.
        publication.setEnabled(size !== null);
        if (size) publication.setVideoDimensions(size);
      }
    }
  }

  /// Plays only what may play (callMedia.ts): mutes audio that may not,
  /// and shows a camera or screen only where it may, and of no one blocked.
  /// True if one came or went.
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
      sound.element.muted = live.state.deafened || !playable || isSilenced(live.keys.current.get(device)?.identity);
      this.refused(live, sound.element);
    }
    let changed = false;
    for (const p of live.state.participants) {
      const sender = p.me ? room?.localParticipant : room?.remoteParticipants.get(p.device);
      const shown = (source: Track.Source): MediaStreamTrack | null => {
        if (!p.me && isSilenced(p.identity)) return null;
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
