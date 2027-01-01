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
