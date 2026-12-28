// Where messages show: in their channel, or in the thread their sealed
// text names. The server keeps its own thread index to page replies, but
// what is shown goes by the sealed reference alone: a reply shows under a
// root only when the root's envelope hash is the one the reply names, so
// a server that swaps ids shows no thread rather than a wrong one.

import type { ChatMessage, ThreadHere, ThreadRef } from "./protocol";
import { byId, placeOf } from "./sorted";
import { numberOf } from "./rich";

/// The replies shown under `root`, oldest first.
export function repliesOf(root: ChatMessage, list: ChatMessage[]): ChatMessage[] {
  if (!root.hash) return [];
  return list.filter((m) => m.thread?.id === numberOf(root) && m.thread.hash === root.hash && !m.deleted);
}

/// The replies in a thread: those this device has, and whether its server
/// counts more than is here. What more is may be replies, or only edits and
/// reactions, which the server can't tell from them.
export interface Replies {
  count: number;
  more: boolean;
}

/// What the server counted of the thread of `root`, and what is known to be
/// here of it.
export const hereOf = (root: ChatMessage): ThreadHere => root.here ?? { replies: 0, all: 0, of: root.replies ?? 0, upTo: root.lastReply || (root.replies ? Infinity : 0) };

/// `root` once its reply `m` was deleted, here and at the server.
export function oneLess(root: ChatMessage, m: Pick<ChatMessage, "id">): Pick<ChatMessage, "replies" | "here"> {
  const { here } = root;
  const counted = here && m.id <= here.upTo ? 1 : 0;
  const less = (n: number, by = 1) => Math.max(0, n - by);
  return {
    replies: less(root.replies ?? 0),
    ...(here ? { here: { ...here, replies: less(here.replies), all: less(here.all, counted), of: less(here.of, counted) } } : {}),
  };
}

/// The replies to `root`, of which `replies` are in the list; `changesOf`
/// gives the edits of one and the reactions to it.
export function countReplies(root: ChatMessage, replies: readonly ChatMessage[], changesOf: (reply: ChatMessage) => readonly ChatMessage[]): Replies {
  const here = hereOf(root);
  const count = Math.max(replies.length, here.replies);
  let all = 0;
  // Most have all they need without the changes.
  for (const r of replies) if (r.id <= here.upTo) all += 1;
  if (all < here.of) for (const r of replies) for (const c of changesOf(r)) if (c.id <= here.upTo) all += 1;
  return { count, more: Math.max(all, here.all) < here.of };
}

/// `countReplies` of every message of `list` that has any, by id.
export function replyCounts(list: ChatMessage[]): Map<number, Replies> {
  const arrived = new Map<string, ChatMessage[]>();
  const changed = new Map<number, ChatMessage[]>();
  const note = <K>(to: Map<K, ChatMessage[]>, key: K, m: ChatMessage) => {
    const there = to.get(key);
    if (there) there.push(m);
    else to.set(key, [m]);
  };
  for (const m of list) {
    const target = m.edit?.target ?? m.reaction?.target;
    if (target !== undefined) note(changed, target, m);
    if (m.thread && !m.deleted) note(arrived, `${m.thread.id}:${m.thread.hash}`, m);
  }
  const out = new Map<number, Replies>();
  for (const m of list) {
    if (m.thread) continue;
    const replies = countReplies(m, (m.hash && arrived.get(`${numberOf(m)}:${m.hash}`)) || [], (r) => changed.get(numberOf(r)) ?? []);
    if (replies.count > 0 || replies.more) out.set(m.id, replies);
  }
  return out;
}

/// How many replies there are, in words; `unknown` where all this device
/// knows is that its server has some, and nothing for none.
export function repliesSaid(r: Replies | undefined, unknown: string): string {
  if (!r || (r.count === 0 && !r.more)) return "";
  if (r.count === 0) return unknown;
  if (r.more) return `${r.count}+ replies`;
  return r.count === 1 ? "1 reply" : `${r.count} replies`;
}

/// What a reply or pin names `m` by.
export function refOf(m: ChatMessage): ThreadRef | null {
  return m.hash ? { id: numberOf(m), hash: m.hash } : null;
}

/// The message a pin names: shown only when its hash matches; `changed`
/// when the message with that id isn't the one pinned.
export function pinned(pin: ThreadRef, list: ChatMessage[]): ChatMessage | "changed" | null {
  const m = list.find((x) => x.id === pin.id) ?? list.find((x) => x.was?.id === pin.id && x.was.hash === pin.hash);
  if (!m) return null;
  return (m.id === pin.id ? m.hash : m.was!.hash) === pin.hash ? m : "changed";
}

/// The messages of `loaded`, fetched by id, that aren't in a channel's
/// `pages`.
export function apart(pages: ChatMessage[], loaded: ChatMessage[]): ChatMessage[] {
  return loaded.filter((m) => !byId(pages, m.id, (x) => x.id));
}

/// Every message known for a channel, its pages (by id) and those `apart`,
/// by id.
export function known(pages: ChatMessage[], apart: ChatMessage[]): ChatMessage[] {
  if (apart.length === 0) return pages;
  const parts: ChatMessage[][] = [];
  let done = 0;
  for (const m of [...apart].sort((a, b) => a.id - b.id)) {
    const at = placeOf(pages, m.id, (x) => x.id);
    parts.push(pages.slice(done, at), [m]);
    done = at;
  }
  return ([] as ChatMessage[]).concat(...parts, pages.slice(done));
}

/// Whether `shown`, kept by an app that kept no hashes, takes the thread,
/// title and hash of `m`, which the server now gives under its id: only
/// when `m` is the message kept, so a server handing out another names no
/// reply or pin to it.
export function takesNaming(shown: ChatMessage, m: Omit<ChatMessage, "attachments">): boolean {
  return !shown.hash && !!m.hash && shown.sender === m.sender && shown.sentAt === m.sentAt && shown.text === m.text;
}
