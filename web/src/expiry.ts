// Messages that disappear: when each one is due, and what goes with it.
//
// A message says itself how long it stays, inside what its sender signed.
// It goes once both this device's clock and its server's have passed that
// time, so neither a server that lies about the time nor a wrong clock here
// ends one early alone.

import type { ChatMessage, View } from "./protocol";

/// What says when a message is due.
export type Timed = Pick<ChatMessage, "sentAt" | "serverTime" | "disappearsAfter" | "received">;

/// When `m` is due (Unix seconds), or null where it stays. Its time starts
/// when it was sent, as its sender signed it, but no earlier and no later
/// than both the server's time and when this device first had it.
export function dueAt(m: Timed): number | null {
  if (!m.disappearsAfter) return null;
  const received = m.received ?? m.serverTime;
  const start = Math.min(Math.max(m.sentAt, Math.min(m.serverTime, received)), Math.max(m.serverTime, received));
  return start + m.disappearsAfter;
}

/// The time up to which messages are due where this device's clock says
/// `now`: the earlier of that and the server's. While the server's isn't
/// known, what others signed stands for it.
export function dueUntil(clock: Pick<View, "serverAhead" | "newestSent">, now: number): number {
  const server = clock.serverAhead === null ? 0 : now + clock.serverAhead;
  return Math.min(now, Math.max(server, clock.newestSent));
}

export const isDue = (m: Timed, until: number) => (dueAt(m) ?? Infinity) <= until;

/// What finding out what goes needs of a message.
export type Sweepable = Timed & Pick<ChatMessage, "id" | "ref" | "hash" | "targetRef" | "replyTo" | "edit" | "reaction" | "thread" | "disappeared">;

/// What goes of `list`, one channel's messages, when those due by `until`
/// do: their ids, and those of which the place stays, as a reply here is in
/// their thread or answers them. Edits and reactions go with their message;
/// `missing` says of one named that isn't in `list` whether this device
/// lacks it: what names it then goes as soon as a message sent after it
/// that stays as long does.
export function sweep(list: Sweepable[], until: number, missing: (id: number) => boolean = () => false): { gone: Set<number>; emptied: Set<number> } {
  const names = (m: Sweepable) => m.edit?.target ?? m.reaction?.target;
  const due = new Map(list.filter((m) => isDue(m, until)).map((m) => [m.id, m]));
  let last: Sweepable | null = null;
  for (const m of due.values()) if (names(m) === undefined && m.id > (last?.id ?? -1)) last = m;
  const goes = (m: Sweepable) => {
    if (due.has(m.id)) return true;
    const target = names(m);
    if (target === undefined) return false;
    const its = due.get(target);
    if (its) return its.ref === undefined || its.ref === m.targetRef;
    return !!last && !!m.disappearsAfter && target < last.id && m.disappearsAfter <= last.disappearsAfter! && missing(target);
  };
  const gone = new Set(list.filter(goes).map((m) => m.id));
  // Places left before go once nothing refers to them any more.
  const places = new Map(list.filter((m) => names(m) === undefined && (m.disappeared || gone.has(m.id))).map((m) => [m.id, m]));
  const needed = new Set<number>();
  for (const m of list) {
    if (gone.has(m.id) || m.disappeared) continue;
    const root = m.thread && places.get(m.thread.id);
    if (root && root.hash === m.thread!.hash) needed.add(root.id);
    const answered = m.replyTo !== undefined && places.get(m.replyTo);
    if (answered && answered.ref !== undefined && answered.ref === m.targetRef) needed.add(answered.id);
  }
  const emptied = new Set<number>();
  for (const [id, m] of places) {
    if (!needed.has(id)) gone.add(id);
    else if (!m.disappeared) {
      gone.delete(id);
      emptied.add(id);
    }
  }
  return { gone, emptied };
}
