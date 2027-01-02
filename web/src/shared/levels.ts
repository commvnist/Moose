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

/// What was chosen for a place on this device, as the engine takes it to work
/// out which tags wake it while the app is closed (`wake_tags`): what then
/// notifies is what does with it open.
export interface WakeChoice {
  level: WakeLevel;
  /// Quiet until then: it is woken, and shows that without a sound.
  until: number | null;
  /// Those with a choice of their own; null: as the whole place.
  channels: { channel: number; level: WakeLevel | null; until: number | null }[];
  threads: { channel: number; thread: number; follow: boolean }[];
}

/// The most threads of one place that are heard of by themselves.
const MOST_THREADS = 200;

/// What was chosen for `where`, whose level as a whole is `level`, at `now`: the
/// channels with a level or a mute of their own (one muted for good at none),
/// and the threads somebody chose to follow or turned off. Of those followed as
/// this account wrote in them (`inThreads`, as `threadPlace` with the newest
/// last) only the ones in `libraries` count, whose server knows who publishes:
/// anywhere else a tag left just after a sealed message would say who sent
/// that, as the message names the same. Where there are too many threads, those
/// chosen last are kept.
export function wakeChoice(entries: PlaceEntry[], inThreads: string[], libraries: ReadonlySet<number>, where: string, level: WakeLevel, now: number): WakeChoice {
  const standing = entries.filter((e) => e.addedAt > (e.removedAt ?? 0)).sort((a, b) => b.addedAt - a.addedAt);
  const quiet = (e: PlaceEntry | undefined) => (e?.until && e.until > now ? e.until : null);
  const whole = standing.find((e) => e.place === where);
  if (whole?.until === FOR_GOOD) return { level: "none", until: null, channels: [], threads: [] };
  const within = `${where}#`;
  const named = (place: string) => (place.startsWith(within) ? /^(\d+)(?::(\d+))?$/.exec(place.slice(within.length)) : null);
  const channels: WakeChoice["channels"] = [];
  const threads = new Map<string, WakeChoice["threads"][number]>();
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
    const own = e.until === FOR_GOOD ? "none" : (e.level ?? null);
    const until = quiet(e);
    if (own || until) channels.push({ channel: Number(channel), level: own, until });
  }
  for (const place of [...inThreads].reverse()) {
    const [, channel, root] = named(place) ?? [];
    if (channel && root && libraries.has(Number(channel))) thread(place, channel, root, true);
  }
  return { level, until: quiet(whole), channels, threads: [...threads.values()].slice(0, MOST_THREADS) };
}
