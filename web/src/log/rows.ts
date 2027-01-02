// What the list of messages is made of: one name per row, and the same
// object for a message that shows the same, so only rows that changed are
// drawn again.

import { moment } from "../shared/dates";
import type { ChatMessage, FileInfo, PendingMessage } from "../shared/protocol";
import type { Reacted, Shown } from "../shared/rich";
import { Made } from "../shared/sorted";

/// A row's name: the message's id, or for one sent from this page the name
/// it had before the server gave it an id, so the row stays the row.
export function rowKey(m: ChatMessage): string {
  return m.sentKey ?? String(m.id);
}

function same<T>(a: T[], b: T[], equal: (x: T, y: T) => boolean): boolean {
  return a.length === b.length && a.every((x, i) => equal(x, b[i]));
}

const sameReaction = (a: Reacted, b: Reacted) => a.key === b.key && a.mine === b.mine && same(a.who, b.who, Object.is);

/// Whether two foldings of a message show the same. The messages
/// themselves are compared as objects (changes.ts); lists as what they hold.
export function sameShown(a: Shown, b: Shown): boolean {
  for (const key of Object.keys(b) as (keyof Shown)[]) {
    if (key === "reactions") {
      if (!same(a.reactions, b.reactions, sameReaction)) return false;
    } else if (key === "state") {
      // Made anew each time: what it says is what counts.
      if (JSON.stringify(a.state) !== JSON.stringify(b.state)) return false;
    } else if (key === "replied") {
      const x = a.replied;
      const y = b.replied;
      if (x === y) continue;
      if (!x || !y || typeof x !== "object" || typeof y !== "object" || x.text !== y.text || x.message !== y.message) return false;
    } else if (Array.isArray(b[key])) {
      if (!same(a[key] as unknown[], b[key] as unknown[], Object.is)) return false;
    } else if (a[key] !== b[key]) return false;
  }
  // One that has a state no more.
  return !a.state || !!b.state;
}

/// `next` with each message that shows as it did in `was` as the object it
/// was there; `was` itself where all do.
export function keepSame(was: Shown[], next: Shown[]): Shown[] {
  const before = new Map(was.map((s) => [s.message.id, s]));
  let changed = was.length !== next.length;
  const out = next.map((s, i) => {
    const old = before.get(s.message.id);
    const kept = old && sameShown(old, s) ? old : s;
    if (kept !== was[i]) changed = true;
    return kept;
  });
  return changed ? out : was;
}

const drafts = new WeakMap<PendingMessage, Shown>();

/// A message on its way, as a row shows it: like one that arrived, so
/// nothing moves when it does.
export function pendingShown(p: PendingMessage, me: string, quoted: Shown | undefined): Shown {
  const made = drafts.get(p);
  if (made) return made;
  const message: ChatMessage = {
    ...(p.poll ? { poll: p.poll } : {}),
    id: 0,
    channel: p.channel,
    sender: me,
    sentAt: p.at,
    serverTime: p.at,
    text: p.text,
    attachments: p.files.map((f): FileInfo => ({ blob: "", ...f })),
    sentKey: p.key,
  };
  const shown: Shown = {
    message,
    current: message,
    text: p.text,
    title: p.title ?? "",
    tags: p.tags ?? [],
    emoji: p.emoji ?? [],
    previews: p.previews ?? [],
    edited: false,
    held: null,
    reactions: [],
    gone: false,
    ...(p.replyTo !== undefined ? { replied: quoted?.gone ? "deleted" : quoted ? { message: quoted.message, text: quoted.held ? "(hidden)" : quoted.text } : null } : {}),
  };
  drafts.set(p, shown);
  return shown;
}

/// The rows of a list of messages (`foldBlocked`), kept from one change to
/// the next: only those around what changed are made anew.
export class Rows<E extends { shown: Shown }> {
  private made = new Made<Shown, E & { blocked?: number[] }>(
    (s) => s.message.id,
    (e) => e.shown.message.id,
  );

  /// `by`: what `entry` goes by. `rooted`: the first stands apart from the
  /// rest, as a thread's root does. Right before each of messages `breaks` some
  /// may be missing.
  take(
    list: readonly Shown[],
    by: readonly unknown[],
    entry: (shown: Shown) => E,
    hidden: (m: ChatMessage) => boolean,
    gap: { after: number; before: number } | null,
    rooted: boolean,
    breaks: readonly number[],
  ): (E & { blocked?: number[] })[] {
    return this.made.take(
      list,
      [...by, hidden, gap?.after, gap?.before, rooted, breaks.join()],
      (part, at) =>
        foldBlocked(
          part.map(entry),
          hidden,
          (above, below, i) => (rooted && at + i === 1) || (!!gap && above.id <= gap.after && below.id >= gap.before) || breaks.some((b) => above.id < b && below.id >= b),
        ),
      (at, now) => {
        // A run of hidden ones is one row, made whole; the root and the one
        // after it go by their places.
        if (rooted && at < 2) return [0, list.length];
        while (at > 0 && hidden(list[at - 1].message)) at -= 1;
        while (now < list.length && hidden(list[now].message)) now += 1;
        return [at, now];
      },
    );
  }
}

/// The day a time is in, as a number that tells two days apart. Kept by the
/// quarter hour, the smallest step a time zone has: making a date costs far
/// more than looking one up.
const days = new Map<number, number>();
export function dayOf(seconds: number): number {
  const quarter = Math.floor(seconds / 900);
  let day = days.get(quarter);
  if (day === undefined) {
    const date = new Date(moment(seconds));
    day = date.getFullYear() * 372 + date.getMonth() * 31 + date.getDate();
    if (days.size > 5000) days.clear();
    days.set(quarter, day);
  }
  return day;
}

/// Whether `m` goes on from the message above it: the same sender within
/// five minutes, on the same day. A reply shows what it answers, so it
/// starts a group of its own; the line of a call stands alone, and so does
/// the place of a deleted message.
export function groupedWith(above: ChatMessage, m: Shown): boolean {
  const now = m.message;
  return (
    m.replied === undefined &&
    !now.call &&
    !above.call &&
    !above.deleted &&
    !above.deleting &&
    !now.deleted &&
    !now.deleting &&
    above.sender === now.sender &&
    // The mark of what will go stands with the name.
    (above.disappearsAfter ?? 0) === (now.disappearsAfter ?? 0) &&
    (above.webhook ?? null) === (now.webhook ?? null) &&
    !above.webhookGone === !now.webhookGone &&
    now.serverTime - above.serverTime < 300 &&
    dayOf(above.serverTime) === dayOf(now.serverTime)
  );
}

/// `entries` with each run of messages that are `hidden`, as from people
/// blocked, as one entry at the run's first. A run ends with its day, and
/// where `parted` says something stands between two messages.
export function foldBlocked<E extends { shown: Shown }>(
  entries: E[],
  hidden: (m: ChatMessage) => boolean,
  parted: (above: ChatMessage, below: ChatMessage, at: number) => boolean,
): (E & { blocked?: number[] })[] {
  const out: (E & { blocked?: number[] })[] = [];
  let run: number[] | null = null;
  entries.forEach((e, i) => {
    const m = e.shown.message;
    const above = entries[i - 1]?.shown.message;
    if (!hidden(m)) {
      run = null;
      out.push(e);
    } else if (run && dayOf(above.serverTime) === dayOf(m.serverTime) && !parted(above, m, i)) {
      run.push(m.id);
    } else {
      out.push({ ...e, blocked: (run = [m.id]) });
    }
  });
  return out;
}
