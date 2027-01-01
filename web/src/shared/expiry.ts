// Messages that disappear: when each one is due, and what goes with it.
//
// A message says itself how long it stays, inside what its sender signed.
// Up to three clocks say what time it is: this device's, its server's, and
// what others signed last. A message is deleted here once this device's and
// one of the others say that it is over, so neither a server that lies about
// the time nor a wrong clock here ends one early alone. Where only the other
// two say so, this device's clock is behind: the message is kept and not
// shown until that one agrees.

import type { ChatMessage, View } from "./protocol";

/// What says when a message is due.
export type Timed = Pick<ChatMessage, "sentAt" | "serverTime" | "disappearsAfter" | "received">;
type Clocks = Pick<View, "serverAhead" | "newestSent">;

/// When `m` is due (Unix seconds), or null where it stays. Its time starts
/// when it was sent, as its sender signed it, but no earlier and no later
/// than both the server's time and when this device first had it.
export function dueAt(m: Timed): number | null {
  if (!m.disappearsAfter) return null;
  const received = m.received ?? m.serverTime;
  const start = Math.min(Math.max(m.sentAt, Math.min(m.serverTime, received)), Math.max(m.serverTime, received));
  return start + m.disappearsAfter;
}

/// When this device had a message that comes now, for `dueAt`: by its own
/// clock, or by the other two where they agree that it is behind. For one of
/// this account's `own`, no earlier than its server says: its sender's clock
/// may be this very one, which would then outvote the server by itself, and
/// end the message early once the clock is put right. A clock that was ahead
/// so keeps one's own messages for that much longer.
export function hadAt(clock: Clocks, now: number, serverTime: number, own: boolean): number {
  return Math.floor(Math.max(now, hiddenUntil(clock, now), own ? serverTime : 0));
}

/// The time up to which messages are deleted where this device's clock says
/// `now`: the earlier of that and the server's. While the server's isn't
/// known, what others signed stands for it.
export function dueUntil(clock: Clocks, now: number): number {
  const server = clock.serverAhead === null ? 0 : now + clock.serverAhead;
  return Math.min(now, Math.max(server, clock.newestSent));
}

/// The time up to which messages aren't shown, never earlier than
/// `dueUntil`: the middle of the three clocks. While the server's isn't
/// known, this device's own, as they may be over.
export function hiddenUntil(clock: Clocks, now: number): number {
  if (clock.serverAhead === null) return now;
  const server = now + clock.serverAhead;
  return Math.max(Math.min(server, clock.newestSent), Math.min(now, Math.max(server, clock.newestSent)));
}

/// What is said where this device's clock is `seconds` or more behind and
/// keeps messages from being deleted.
export function clockBehind(seconds: number): string {
  const hours = Math.floor(seconds / 3600);
  const said = hours < 48 ? `${hours} hour${hours === 1 ? "" : "s"}` : `${Math.floor(hours / 24)} days`;
  return `This device's clock is at least ${said} behind: set the right time in its settings, so that messages that have disappeared are deleted from it too.`;
}

export const isDue = (m: Timed, until: number) => (dueAt(m) ?? Infinity) <= until;

/// What finding out what goes needs of a message.
export type Sweepable = Timed &
  Pick<ChatMessage, "id" | "ref" | "hash" | "targetRef" | "replyTo" | "edit" | "reaction" | "vote" | "postState" | "thread" | "deleted" | "disappeared" | "replies" | "lastReplyAt">;

/// The message `m` edits, reacts to, votes on, or says the state of: such a one is no
/// message of its own.
export const changes = (m: Pick<ChatMessage, "edit" | "reaction" | "vote" | "postState">) =>
  m.edit?.target ?? m.reaction?.target ?? m.vote?.target ?? m.postState?.target;

/// What goes of `list`, messages of one channel, when those due by `until`
/// do: their ids, and those of which the place stays. Edits and reactions go
/// with their message. A place stays while a reply in `list` is in its
/// thread or answers it, or its server counted more replies in its thread
/// than went from here: replies this device never had can be read only from
/// there. So one whose other replies went from the server alone stays, empty.
/// `fewer`: how many of the replies counted at a message go. `own` says of
/// which messages `list` holds all that names them: only these go or change
/// now, with their edits and reactions.
export function sweep(
  list: Sweepable[],
  until: number,
  own: (id: number) => boolean = () => true,
): { gone: Set<number>; emptied: Set<number>; fewer: Map<number, number> } {
  const byId = new Map(list.filter((m) => changes(m) === undefined).map((m) => [m.id, m]));
  const due = new Set(list.filter((m) => isDue(m, until)).map((m) => m.id));
  const target = (m: Sweepable) => {
    const its = byId.get(changes(m) ?? -1);
    return its && (its.ref === undefined || its.ref === m.targetRef) ? its : undefined;
  };
  const goes = (m: Sweepable) => due.has(m.id) || due.has(target(m)?.id ?? -1);
  const needed = new Set<number>();
  const went = new Map<number, number>();
  const fewer = new Map<number, number>();
  for (const m of list) {
    if (m.disappeared) continue;
    const root = byId.get(m.thread?.id ?? -1);
    const its = root && root.hash === m.thread!.hash ? root : undefined;
    if (!goes(m)) {
      if (its) needed.add(its.id);
      const answered = byId.get(m.replyTo ?? -1);
      if (answered?.ref !== undefined && answered.ref === m.targetRef) needed.add(answered.id);
    } else if (its?.replies && !m.deleted && m.serverTime <= (its.lastReplyAt ?? 0)) {
      went.set(its.id, (went.get(its.id) ?? 0) + 1);
      if (own(m.id)) fewer.set(its.id, (fewer.get(its.id) ?? 0) + 1);
    }
  }
  const gone = new Set<number>();
  const emptied = new Set<number>();
  for (const m of list) {
    if (changes(m) !== undefined) {
      if (goes(m) && (own(m.id) || own(changes(m)!))) gone.add(m.id);
    } else if (own(m.id) && (due.has(m.id) || m.disappeared)) {
      if (!needed.has(m.id) && (m.replies ?? 0) <= (went.get(m.id) ?? 0)) gone.add(m.id);
      else if (!m.disappeared) emptied.add(m.id);
    }
  }
  return { gone, emptied, fewer };
}

/// Which of `list`, edits and reactions of messages this device lacks, are
/// over with `last`, a message that is: what they name was sent before it,
/// and stays no longer.
export function strays(list: Sweepable[], last: Sweepable): Sweepable[] {
  return list.filter((m) => m.disappearsAfter && changes(m)! < last.id && m.disappearsAfter <= last.disappearsAfter!);
}
