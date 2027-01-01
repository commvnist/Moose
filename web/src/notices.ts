// Every standing notice, in one queue: one shows over the app (NoticeBar.tsx),
// the most serious first, and all of them stand on the Privacy and security
// page until what they tell of is over.
//
//     useNotice(home.passwordChanged && {
//       id: "password-changed",
//       level: "ask",
//       name: "Your password was changed",
//       text: "Your password was changed today. Was this you?",
//       actions: [
//         { label: "Yes", run: () => seen(ids) },
//         { label: "No", dialog: (close) => <NotMe onClose={close} /> },
//       ],
//     });

import { useEffect, useSyncExternalStore, type ReactNode } from "react";
import { localSettings, type LocalSettings } from "./localSettings";
import { NOTICES } from "./shared/storageNames";

/// In the order they go: something is stopped or lost now; a question that
/// only the person can answer; something good to know, told once.
export const LEVELS = ["act", "ask", "tip"] as const;
export type Level = (typeof LEVELS)[number];

export type NoticeAction = { label: string } & (
  | { run: () => unknown }
  /// Opens a dialog, which stays though the notice goes meanwhile.
  | { dialog: (close: () => void) => ReactNode }
);

export interface NoticeItem {
  /// What it is about, the same each time it is put: "password-changed", or
  /// "low-room". What follows a colon says which of several it is.
  id: string;
  level: Level;
  /// What it is called on the page, and to a screen reader.
  name: string;
  text: ReactNode;
  /// Said above the message field while somebody writes over a phone's open
  /// keyboard, where there is no room for the notice: one line on the narrowest
  /// phone. Only for what they have to know before they write on.
  short?: string;
  /// The first stands first. A tip without any gets "OK", which ends it for
  /// good on this device.
  actions: NoticeAction[];
  /// When it goes by itself (Unix ms).
  until?: number;
  /// Puts it off for so long (ms), by a button "Later": it then stands on the
  /// page only. `times` counts how often that was pressed before.
  later?: (times: number) => number;
  /// Another place in `ORDER` than its id's own.
  place?: string;
  /// Called once it is in sight over the app.
  onShown?: () => void;
}

/// Which goes first within a level. Those not named come after, as they came.
export const ORDER = [
  "storage",
  // Someone else may be taking the account, and there is only so long.
  "friends-given",
  "friends-asked",
  "password-reset",
  "friends-finish",
  "keys-heard",
  "moved",
  "signed-out",
  "friends-lapsed",
  "warning",
  "change-lost",
  "edit-left",
  "password-changed",
  "key-taken",
  "passkey-added",
  "passkey-removed",
  "new-sign-in",
  // Another device, or someone with one, changed who can get back in.
  "friends-changed",
  "friends-were-asked",
  // Where nobody saw it on their first day (RecoveryNotices.tsx).
  "forgets-unseen",
  // What to type to sign in, which a phone shows before the card.
  "renamed",
  // Someone's account may be given away for want of an answer.
  "friends-wrote",
  "friends-helping",
  "key-doubt",
  "lists-from",
  "battery",
  "recovery-key",
  "recovery-key-gone",
  "friends-ended",
  "friends-few",
  "lock-left",
  "strict-lock",
  "low-room",
  "server-trouble",
  "server-needs-owner",
  "no-password",
  // It never ends in a browser's tab, so all that does goes before it: what
  // gets someone back in once their data is deleted most of all. But it goes
  // before tips.
  "forgets-unvisited",
  "notifications",
];

/// Those that lose nothing by waiting, on a phone, while something else stands
/// open in the conversation. One about someone else in the account never waits.
const WAIT = ["forgets-unvisited", "battery", "low-room", "server-trouble", "server-needs-owner", "no-password", "notifications"];
export const canWait = ({ id }: NoticeItem) => WAIT.includes(id.split(":")[0]);

const placeOf = ({ id, place }: NoticeItem) => (ORDER.indexOf(place ?? id.split(":")[0]) + 1 || ORDER.length + 1);

/// What was put off, and which tips were read, on this device.
interface PutOff {
  [id: string]: { until: number; times: number };
}
/// A tip that was read never shows again.
const FOR_GOOD = Number.MAX_SAFE_INTEGER;
/// Those put off longest ago make room, once there are more.
const MOST_KEPT = 200;

const readPutOff = (saved: unknown): PutOff =>
  Object.fromEntries(
    Object.entries((saved ?? {}) as Record<string, unknown>).flatMap(([id, held]) => {
      const { until, times } = (held ?? {}) as { until?: unknown; times?: unknown };
      return typeof until === "number" ? [[id, { until, times: typeof times === "number" ? times : 0 }]] : [];
    }),
  );

export class NoticeQueue {
  private readonly items = new Map<string, NoticeItem>();
  private readonly listeners = new Set<() => void>();
  private readonly putOff: Pick<LocalSettings<PutOff>, "get" | "replace" | "subscribe">;
  private readonly now: () => number;
  private leave = () => {};
  private timer: ReturnType<typeof setTimeout> | undefined;
  private all: NoticeItem[] = [];
  private first: NoticeItem | null = null;

  constructor(putOff: Pick<LocalSettings<PutOff>, "get" | "replace" | "subscribe">, now = () => Date.now()) {
    this.putOff = putOff;
    this.now = now;
  }

  /// Puts `item`, or what it says now, where one with its id is there. It
  /// keeps its place among the others.
  put(item: NoticeItem) {
    this.items.set(item.id, item);
    this.changed();
  }

  /// Takes away the one called `id`: what it told of is over.
  take(id: string) {
    if (this.items.delete(id)) this.changed();
  }

  /// "Later", or "OK" on a tip: not over the app until its time is up.
  hide(id: string) {
    const item = this.items.get(id);
    if (!item) return;
    const before = this.putOff.get();
    const times = before[id]?.times ?? 0;
    const until = item.later ? this.now() + item.later(times) : FOR_GOOD;
    const others = Object.entries(before).filter(([other]) => other !== id);
    this.putOff.replace(Object.fromEntries([...others, [id, { until, times: times + 1 }]].slice(-MOST_KEPT)) as PutOff);
    this.changed();
  }

  /// What was put off under `id` counts no more: it was done, and may be asked
  /// for again one day as for the first time.
  forget(id: string) {
    const { [id]: gone, ...rest } = this.putOff.get();
    if (!gone) return;
    this.putOff.replace(rest);
    this.changed();
  }

  /// The one to show over the app, or null.
  readonly shown = () => this.first;
  /// All of them, the first to go first, but tips that were read.
  readonly standing = () => this.all;

  readonly subscribe = (listener: () => void) => {
    // Another tab may put one off, which matters while one is shown.
    if (this.listeners.size === 0) this.leave = this.putOff.subscribe(() => this.changed());
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0) this.leave();
    };
  };

  private changed() {
    clearTimeout(this.timer);
    const now = this.now();
    for (const [id, { until }] of this.items) if (until !== undefined && until <= now) this.items.delete(id);
    const putOff = this.putOff.get();
    const hiddenUntil = ({ id }: NoticeItem) => putOff[id]?.until ?? 0;
    const sorted = [...this.items.values()].sort((a, b) => LEVELS.indexOf(a.level) - LEVELS.indexOf(b.level) || placeOf(a) - placeOf(b));
    this.all = sorted.filter((item) => item.level !== "tip" || hiddenUntil(item) <= now);
    this.first = this.all.find((item) => hiddenUntil(item) <= now) ?? null;
    const next = Math.min(...sorted.flatMap((item) => [item.until ?? 0, hiddenUntil(item)]).filter((at) => at > now && at !== FOR_GOOD));
    if (next !== Infinity) this.timer = setTimeout(() => this.changed(), Math.min(next - now + 50, 2 ** 31 - 1));
    for (const listener of this.listeners) listener();
  }
}

export const notices = new NoticeQueue(localSettings(NOTICES, readPutOff));

/// Has `item` stand while the component that calls this is shown and gives
/// one: null or false for none.
export function useNotice(item: NoticeItem | null | undefined | false) {
  const id = item ? item.id : null;
  // Its words may change with any render, and those who show it aren't above.
  useEffect(() => {
    if (item) notices.put(item);
  });
  useEffect(() => {
    if (id !== null) return () => notices.take(id);
  }, [id]);
}

/// The one to show over the app, and all of them.
export const useShownNotice = () => useSyncExternalStore(notices.subscribe, notices.shown);
export const useStandingNotices = () => useSyncExternalStore(notices.subscribe, notices.standing);
