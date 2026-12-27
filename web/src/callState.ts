// What the app shows of the call this device is in, and how it reaches
// the screen: each person is one object that stays the same until
// something about that person changes, so a part of the screen that shows
// one person is drawn again only for them. Kept apart from call.ts, which
// needs WebRTC, so it can be tested and driven alone.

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
  /// Gone from LiveKit's room, but still in the call's group until the
  /// group's next keys, which shut it out. Shown until then, since the
  /// group, not the call server, says who can hear.
  leaving: boolean;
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
}

/// What a member may send in a call, by the channel's permissions.
export interface CallRights {
  canSpeak: boolean;
  canVideo: boolean;
  canShareScreen: boolean;
}

/// A call that can be joined, and joined again from what is left of it.
export interface CallPlace extends CallRights {
  /// The server's host, or the conversation's key.
  where: string;
  channel: number;
  title: string;
  /// A voice channel rings no one; a conversation's call does.
  kind: "community" | "direct" | "group";
  /// Someone else is in it already, by the server's word: joining it calls
  /// no one.
  underWay?: boolean;
  /// The owner's check that calls reach the server: no one is called, and
  /// what comes of it is said where it was started.
  test?: boolean;
}

export interface CallState {
  place: CallPlace;
  where: string;
  channel: number;
  title: string;
  /// Reconnecting: LiveKit is getting the connection back, or the app is
  /// joining again after it dropped (see `rejoin`).
  status: "connecting" | "connected" | "reconnecting";
  /// This device called and no one has answered: "calling" while it rings
  /// for them, "unanswered" once it stopped (a group's call stays open).
  calling: "calling" | "unanswered" | null;
  /// The automatic rejoin under way after a dropped call: its try and how
  /// many there are.
  rejoin: { attempt: number; of: number } | null;
  /// The call's group hasn't given its first keys since this device
  /// joined: no one is heard, and who is in the call is still being learnt.
  settling: boolean;
  /// This device joined again by itself after the call dropped.
  rejoined: boolean;
  /// A passing word on the call, such as "Reconnected."
  notice: string | null;
  /// The call server's signalling answered: a call that then fails to
  /// connect couldn't reach its media ports.
  signalled: boolean;
  /// The channel lets this member speak, show video and share a screen.
  canSpeak: boolean;
  canVideo: boolean;
  canShareScreen: boolean;
  /// This device's camera is on.
  camera: boolean;
  /// This device is sharing a screen.
  sharing: boolean;
  /// What was on when the call dropped, and is off since it was joined
  /// again: neither comes back by itself.
  cameraStopped: boolean;
  sharingStopped: boolean;
  /// Chosen at any time, before there is a connection too, and kept across
  /// every one that follows.
  muted: boolean;
  deafened: boolean;
  /// Whether the microphone was muted when deafening, to put it back.
  mutedBeforeDeafen: boolean | null;
  /// The microphone is sending now: unmuted and, with push to talk, the
  /// talk key held.
  talking: boolean;
  /// This device's microphone hears speech while it isn't sending.
  mutedSpeech: boolean;
  /// The connection has been too poor for the call for a while; it "saves" if
  /// this device can send less data than it does.
  weak: "saves" | "plain" | null;
  /// The browser refused to play the call's sound until the person clicks.
  audioBlocked: boolean;
  /// Every track in the room, this device's own included, is published
  /// end-to-end encrypted (null before any is).
  encrypted: boolean | null;
  participants: CallParticipant[];
}

/// How the last call ended, where the person should be told: shown until
/// they close it, call again or join another.
export interface CallEnd {
  place: CallPlace;
  how:
    /// The one person called declined.
    | "declined"
    /// It rang its time and no one came.
    | "noAnswer"
    /// It never connected.
    | "failed"
    /// It was connected, and dropped for good.
    | "dropped"
    /// Someone, or the server, took this member out of it.
    | "removed";
  /// What went wrong and what to do about it; empty where `how` says all.
  text: string;
}

/// What to press to go on after a call ended so; null where nothing does.
export const WAY_ON: Record<CallEnd["how"], string | null> = {
  declined: "Call again",
  noAnswer: "Call again",
  failed: "Try again",
  dropped: "Join again",
  removed: null,
};

export interface CallView {
  call: CallState | null;
  ended: CallEnd | null;
  /// What didn't work in the call that goes on (a microphone, say).
  error: string | null;
}

/// Whether two objects hold the same values, field by field.
export function same<T extends object>(a: T, b: T): boolean {
  if (Object.is(a, b)) return true;
  const keys = Object.keys(a) as (keyof T)[];
  return keys.length === Object.keys(b).length && keys.every((k) => Object.is(a[k], b[k]));
}

/// As `same`, for lists.
export function sameList<T>(a: readonly T[], b: readonly T[]): boolean {
  return a.length === b.length && a.every((x, i) => Object.is(x, b[i]));
}

/// Holds what is shown of the call. Call.ts changes its own working copy
/// in place and shows it here; each showing keeps every object that says
/// what it said before, and one that changes nothing tells no one.
export class CallStore {
  private view: CallView = { call: null, ended: null, error: null };
  private listeners = new Set<() => void>();
  private figures = new Map<string, CallStats | null>();
  private readers = new Set<() => void>();

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  snapshot = (): CallView => this.view;

  show(state: CallState | null, ended: CallEnd | null, error: string | null) {
    const was = this.view.call;
    let call: CallState | null = null;
    if (state) {
      const before = new Map(was?.participants.map((p) => [p.device, p]));
      const people = state.participants.map((p) => {
        const old = before.get(p.device);
        return old && same(old, p) ? old : { ...p };
      });
      call = { ...state, participants: was && sameList(was.participants, people) ? was.participants : people };
      if (was && same(was, call)) call = was;
    }
    const next = { call, ended, error };
    if (same(this.view, next)) return;
    this.view = next;
    for (const listener of this.listeners) listener();
  }

  /// The connections' figures change every second and are read only where
  /// someone has asked for them, so they travel apart from the rest.
  stats = (device: string): CallStats | null => this.figures.get(device) ?? null;
  watchStats = (reader: () => void): (() => void) => {
    this.readers.add(reader);
    return () => {
      this.readers.delete(reader);
    };
  };
  get watched(): boolean {
    return this.readers.size > 0;
  }
  measured(figures: Map<string, CallStats | null>) {
    this.figures = figures;
    for (const reader of this.readers) reader();
  }
}
