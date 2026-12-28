// How a time is written, wherever it is: the hour if it is today, the date
// before it otherwise, and the whole of it in the tooltip.

/// The furthest a `Date` reaches, in milliseconds.
const FURTHEST = 8.64e15;

/// `seconds` in milliseconds, as a time that can be written: a time comes
/// from a server or from someone's app, and past the days there are, writing
/// one throws.
export const moment = (seconds: number): number =>
  Number.isFinite(seconds) ? Math.min(FURTHEST, Math.max(-FURTHEST, seconds * 1000)) : 0;

/// For a `<time>`.
export const iso = (seconds: number): string => new Date(moment(seconds)).toISOString();

/// The day a message was sent, as its divider in a conversation names it.
export function day(seconds: number): string {
  const date = new Date(moment(seconds));
  const today = new Date();
  const yesterday = new Date(today);
  yesterday.setDate(today.getDate() - 1);
  if (date.toDateString() === today.toDateString()) return "Today";
  if (date.toDateString() === yesterday.toDateString()) return "Yesterday";
  return date.toLocaleDateString([], {
    weekday: "long",
    month: "long",
    day: "numeric",
    year: date.getFullYear() === today.getFullYear() ? undefined : "numeric",
  });
}

export function sameDay(a: number, b: number): boolean {
  return new Date(moment(a)).toDateString() === new Date(moment(b)).toDateString();
}

// Made once: a formatter costs far more to make than to use, and a long
// conversation formats two times per message.
const FULL = new Intl.DateTimeFormat(undefined, { dateStyle: "full", timeStyle: "short" });
const CLOCK = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const DATED = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
const OLDER = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const DATE = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

export function full(seconds: number): string {
  return FULL.format(moment(seconds));
}

/// The time of day alone.
export function clock(seconds: number): string {
  return CLOCK.format(moment(seconds));
}

/// The same without its "a.m.", for a column too narrow for it beside
/// messages that say it in full.
export function bare(seconds: number): string {
  const parts = CLOCK.formatToParts(moment(seconds));
  return parts
    .filter((p) => p.type !== "dayPeriod")
    .map((p) => p.value)
    .join("")
    .trim();
}

/// The time of day, with the date unless it is today, and the year unless
/// it is this one.
export function time(seconds: number): string {
  const date = new Date(moment(seconds));
  const now = new Date();
  if (date.toDateString() === now.toDateString()) return CLOCK.format(date);
  return (date.getFullYear() === now.getFullYear() ? DATED : OLDER).format(date);
}

/// The date alone, where the hour doesn't matter.
export function date(seconds: number): string {
  return DATE.format(moment(seconds));
}

const THIS_YEAR = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" });

/// The same inside a sentence, with the year only where it is another.
export function dayOf(seconds: number): string {
  const at = new Date(moment(seconds));
  return at.getFullYear() === new Date().getFullYear() ? THIS_YEAR.format(at) : date(seconds);
}

/// The day of something whose hour isn't known, inside a sentence.
export const onDay = (at: number) => (sameDay(at, Date.now() / 1000) ? "today" : dayOf(at));

/// When something was, inside a sentence.
export const when = (at: number) => (sameDay(at, Date.now() / 1000) ? `today at ${clock(at)}` : `on ${time(at)}`);

/// When something before `now` was, with the date unless it was the same day.
export const before = (at: number, now: number) => (sameDay(at, now) ? clock(at) : time(at));

/// `text` as a sentence: a time may end in a stop of its own ("7:02 a.m.").
export const sentence = (text: string) => (text.endsWith(".") ? text : `${text}.`);
