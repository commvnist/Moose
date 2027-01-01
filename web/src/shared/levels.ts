// What each place notifies of, as the vault item `places` every device of
// the account shares holds it: a community, a channel, a thread or a
// conversation, with the level chosen for it and how long it is muted.

import type { WakeLevel } from "./protocol";

/// One place's choice, which stands while `addedAt` is later than
/// `removedAt`. A place without one does as the place it is in.
export interface PlaceEntry {
  /// A community's host or a conversation's key, or within one
  /// `channelPlace` or `threadPlace`.
  place: string;
  /// Null: as the place it is in. In a thread "none" doesn't follow it and
  /// any other follows it.
  level?: WakeLevel | null;
  /// Muted until then (Unix milliseconds; `FOR_GOOD`: until unmuted); null
  /// or past: not muted.
  until?: number | null;
  addedAt: number;
  removedAt?: number;
}

export const FOR_GOOD = 0;

export const channelPlace = (where: string, channel: number) => `${where}#${channel}`;
export const threadPlace = (where: string, channel: number, root: number) => `${where}#${channel}:${root}`;

/// Whether `e` mutes its place at `now` (Unix milliseconds).
export function isMuted(e: Pick<PlaceEntry, "until"> | null | undefined, now: number): boolean {
  return e?.until === FOR_GOOD || (e?.until ?? 0) > now;
}

/// When the next of `list`'s mutes ends, or null.
export function nextEnd(list: PlaceEntry[], now: number): number | null {
  const ends = list.map((e) => e.until ?? 0).filter((t) => t > now);
  return ends.length > 0 ? Math.min(...ends) : null;
}

/// What notifies of a message in `channel` of `where`, whose own level is
/// `otherwise` where none was chosen: the nearest choice counts, and a
/// mute of the channel or of all of `where` silences it.
export function levelIn(
  entry: (place: string) => PlaceEntry | undefined,
  where: string,
  channel: number,
  otherwise: WakeLevel,
  now: number,
): WakeLevel {
  const whole = entry(where);
  const own = entry(channelPlace(where, channel));
  if (isMuted(whole, now) || isMuted(own, now)) return "none";
  return own?.level ?? whole?.level ?? otherwise;
}

/// What a server is told beside a device's level, so that with the app closed
/// the same notifies as with it open (`SetWake`).
export interface WakePlaces {
  channels: { channel: number; level: WakeLevel }[];
  threads: { channel: number; thread: number; follow: boolean }[];
}

export const NO_PLACES: WakePlaces = { channels: [], threads: [] };

/// The most channels, and the most threads, a server takes.
const MOST_TOLD = 200;

/// What to tell the server of `where` at `now`: the channels with a level of
/// their own (a muted one at none), and the threads somebody chose to follow or
/// turned off. Of those followed as this account wrote in them (`inThreads`, as
/// `threadPlace` with the newest last) only the ones in `libraries` are told,
/// whose server knows who publishes: anywhere else a thread told of just after
/// a sealed message came into it would say who sent that. Where there are too
/// many, those chosen last are kept. Nothing of a place muted for good.
export function wakePlaces(entries: PlaceEntry[], inThreads: string[], libraries: ReadonlySet<number>, where: string, now: number): WakePlaces {
  const standing = entries.filter((e) => e.addedAt > (e.removedAt ?? 0)).sort((a, b) => b.addedAt - a.addedAt);
  if (standing.find((e) => e.place === where)?.until === FOR_GOOD) return NO_PLACES;
  const within = `${where}#`;
  const named = (place: string) => (place.startsWith(within) ? /^(\d+)(?::(\d+))?$/.exec(place.slice(within.length)) : null);
  const channels: WakePlaces["channels"] = [];
  const threads = new Map<string, WakePlaces["threads"][number]>();
  const thread = (place: string, channel: string, root: string, follow: boolean) => {
    if (!threads.has(place)) threads.set(place, { channel: Number(channel), thread: Number(root), follow });
  };
  for (const e of standing) {
    const [, channel, root] = named(e.place) ?? [];
    if (!channel) continue;
    if (root) {
      if (e.level) thread(e.place, channel, root, e.level !== "none");
      continue;
    }
    const level = isMuted(e, now) ? "none" : e.level;
    if (level) channels.push({ channel: Number(channel), level });
  }
  for (const place of [...inThreads].reverse()) {
    const [, channel, root] = named(place) ?? [];
    if (channel && root && libraries.has(Number(channel))) thread(place, channel, root, true);
  }
  // In one order, so that the same choice reads the same.
  return {
    channels: channels.slice(0, MOST_TOLD).sort((a, b) => a.channel - b.channel),
    threads: [...threads.values()].slice(0, MOST_TOLD).sort((a, b) => a.channel - b.channel || a.thread - b.thread),
  };
}
