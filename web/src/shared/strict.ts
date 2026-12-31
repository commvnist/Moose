// "Make this stricter": what an account's person chose to hold tighter than
// the app does by itself, as the vault item `strict` every device of the
// account shares holds it. Each choice stands alone. What each costs is said
// beside it on the page (Stricter.tsx).
//
// In the worker, ask `strict("anyKeyChange")` (worker.ts); on the page,
// `screen.strict.anyKeyChange`, or `useStrict("anyKeyChange")` (Stricter.tsx)
// where no screen is at hand.

/// Every choice there is, in the order the page lists them.
export const STRICT_CHOICES = [
  /// Nothing is sent while nobody in charge was seen for a week, and a
  /// warning comes after a day.
  "ownerAway",
  /// Messages wait after any friend's key change, not only a verified one's.
  "anyKeyChange",
  /// The password is asked for again every 90 days.
  "password90",
  /// Every device locks when it isn't used.
  "lockAway",
  /// A device removed from the account can't be unlocked any more.
  "remoteWipe",
  /// Notifications say only that something came.
  "hidePush",
  /// Friend requests are taken only from people met in a community or group.
  "noStrangers",
  /// Songs lose their title and cover too.
  "stripMusic",
  /// Every new direct conversation starts with disappearing messages.
  "vanishing",
] as const;

export type StrictChoice = (typeof STRICT_CHOICES)[number];
export type Strict = Record<StrictChoice, boolean>;

/// One choice, which stands while `addedAt` is later than `removedAt` (Unix
/// ms). One that a later app made is kept as it is.
export interface StrictEntry {
  choice: string;
  addedAt: number;
  removedAt?: number;
}

/// Whether `choice` stands in `list`; nothing does where there is no list.
export function isStrict(list: readonly StrictEntry[] | undefined, choice: StrictChoice): boolean {
  const entry = list?.find((e) => e.choice === choice);
  return !!entry && entry.addedAt > (entry.removedAt ?? 0);
}

/// Every choice, and whether it stands in `list`.
export const strictOf = (list: readonly StrictEntry[] | undefined) =>
  Object.fromEntries(STRICT_CHOICES.map((choice) => [choice, isStrict(list, choice)])) as Strict;
