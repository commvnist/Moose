// What people say of themselves: Online, Away, Do not disturb or Appear
// offline, and a line of their own. What the worker (statuses.ts) and the
// page (Status.tsx) both read, and when a choice ends.

export type State = "online" | "away" | "dnd";
/// What someone chooses for themselves.
export type Choice = State | "offline";

/// What a member says in one place, as the engine gives it. Times in Unix
/// seconds, 0: until changed.
export interface MemberStatus {
  state: State;
  stateUntil: number;
  emoji: string;
  text: string;
  textUntil: number;
  /// Their words are here, none or some; else they are the status line of
  /// their profile, which apps up to 0.9 write.
  ownText: boolean;
}

/// Someone in a place, as far as it is known.
export interface Presence {
  online: boolean;
  status?: MemberStatus;
}

/// The state shown of them.
export const stateOf = (p: Presence): Choice => (p.online ? (p.status?.state ?? "online") : "offline");

export const STATE_NAMES: Record<Choice, string> = {
  online: "Online",
  away: "Away",
  dnd: "Do not disturb",
  offline: "Offline",
};

export interface Line {
  emoji: string;
  text: string;
  /// Unix seconds; 0: until changed.
  until: number;
}

/// Their line: their status', else the one in their profile. Null: none.
export function lineOf(status: MemberStatus | undefined, profile: string | undefined): Line | null {
  const { emoji, text, textUntil: until } = status?.ownText ? status : { emoji: "", text: profile ?? "", textUntil: 0 };
  return emoji || text ? { emoji, text, until } : null;
}

/// This account's own, for the page.
export interface OwnStatus {
  /// Its choice, back at "online" once the time it was chosen for is over.
  choice: Choice;
  /// Unix ms; null: until changed.
  until: number | null;
  /// Shown away as no device is in use, while "online" is chosen.
  away: boolean;
  line: Line | null;
  /// Its words are the status', not the profile's old line.
  ownText: boolean;
  /// Where it can't be shown, by name: the server is too old.
  old: string[];
  /// Where someone blocked is, so it isn't shown there, or is `anyway`.
  withheld: { place: string; name: string; anyway: boolean }[];
  /// The home is too old to hold back notifications of closed devices.
  homeOld: boolean;
}

/// Whether nothing may notify or sound now.
export const isDnd = (own: OwnStatus | null | undefined) => own?.choice === "dnd";

export const TEXT_MAX = 100;
const TEXT_BYTES = 300;
const EMOJI_BYTES = 34;
const size = (text: string) => new TextEncoder().encode(text).length;

/// `text` on one line, without control characters.
export const oneLine = (text: string) => text.replace(/\p{Cc}+/gu, " ").trim();
export const fits = (emoji: string, text: string) => text.length <= TEXT_MAX && size(text) <= TEXT_BYTES && size(emoji) <= EMOJI_BYTES;

/// One emoji and nothing else, from someone else's app.
export const isEmoji = (text: string) =>
  /^(?:\p{RI}{2}|[0-9#*]\ufe0f?\u20e3|\p{Extended_Pictographic}(?:\ufe0f|\p{Emoji_Modifier})?(?:\u200d\p{Extended_Pictographic}(?:\ufe0f|\p{Emoji_Modifier})?)*[\u{e0020}-\u{e007f}]*)$/u.test(text);

// -- The account's own choice -------------------------------------------------------

/// The vault's list `status`: at most one entry of each kind, which stands
/// while `addedAt` is later than `removedAt`. Apart, so two devices that
/// change one each keep both.
export type StatusEntry = {
  /// `anyway/<place>`: shown in that place though someone blocked is there.
  kind: "state" | "message" | `anyway/${string}`;
  state?: Choice;
  emoji?: string;
  text?: string;
  /// Unix ms; null: until changed.
  until?: number | null;
  addedAt: number;
  removedAt?: number;
};

const CHOICES: unknown[] = ["online", "away", "dnd", "offline"] satisfies Choice[];
const stands = (e: StatusEntry | undefined) => !!e && e.addedAt > (e.removedAt ?? 0);
const lasts = (e: StatusEntry, now: number) => e.until == null || e.until > now;

export interface Chosen {
  choice: Choice;
  until: number | null;
  emoji: string;
  text: string;
  textUntil: number | null;
  ownText: boolean;
  /// When either last changed (Unix ms).
  changedAt: number;
  /// When the next of them ends.
  ends: number | null;
}

/// What `list` says at `now` (Unix ms).
export function chosenIn(list: StatusEntry[], now: number): Chosen {
  const of = (kind: string) => list.find((e) => e.kind === kind);
  const [state, message] = [of("state"), of("message")];
  const chosen = stands(state) && CHOICES.includes(state!.state) && lasts(state!, now) ? state! : null;
  const said = stands(message) && lasts(message!, now) ? message! : null;
  const ends = [chosen?.until, said?.until].filter((at) => at != null);
  return {
    choice: chosen?.state ?? "online",
    until: chosen?.until ?? null,
    emoji: said?.emoji ?? "",
    text: said?.text ?? "",
    textUntil: said?.until ?? null,
    ownText: !!message,
    changedAt: Math.max(0, ...[state, message].flatMap((e) => (e ? [e.addedAt, e.removedAt ?? 0] : []))),
    ends: ends.length > 0 ? Math.min(...ends) : null,
  };
}

/// Whether `list` has it shown in `place` though someone blocked is there.
export const isAnyway = (list: StatusEntry[], place: string) => stands(list.find((e) => e.kind === `anyway/${place}`));

// -- When it ends ---------------------------------------------------------------

const MINUTE = 60_000;
/// The start of the day `days` from the one of `now`, or `hour` in it.
function dayAfter(now: number, days: number, hour = 0): number {
  const d = new Date(now);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + days, hour).getTime();
}

/// The day weeks start on here, as `Date.getDay` counts.
function weekStart(): number {
  try {
    const locale = new Intl.Locale(navigator.language) as Intl.Locale & {
      getWeekInfo?(): { firstDay: number };
      weekInfo?: { firstDay: number };
    };
    return (locale.getWeekInfo?.() ?? locale.weekInfo)!.firstDay % 7;
  } catch {
    return 1;
  }
}

export interface Ending {
  key: string;
  name: string;
  /// Null: never.
  at: (now: number) => number | null;
}

/// How long Do not disturb may last.
export const DND_ENDINGS: Ending[] = [
  { key: "never", name: "I change it", at: () => null },
  { key: "30m", name: "30 minutes from now", at: (now) => now + 30 * MINUTE },
  { key: "1h", name: "1 hour from now", at: (now) => now + 60 * MINUTE },
  { key: "2h", name: "2 hours from now", at: (now) => now + 120 * MINUTE },
  { key: "tomorrow", name: "Tomorrow, 8:00", at: (now) => dayAfter(now, 1, 8) },
];

/// When a line may clear.
export const LINE_ENDINGS: Ending[] = [
  { key: "never", name: "Don't clear", at: () => null },
  { key: "30m", name: "30 minutes", at: (now) => now + 30 * MINUTE },
  { key: "1h", name: "1 hour", at: (now) => now + 60 * MINUTE },
  { key: "4h", name: "4 hours", at: (now) => now + 240 * MINUTE },
  { key: "today", name: "Today", at: (now) => dayAfter(now, 1) },
  {
    key: "week",
    name: "This week",
    at: (now) => dayAfter(now, ((weekStart() - new Date(now).getDay() + 6) % 7) + 1),
  },
];
