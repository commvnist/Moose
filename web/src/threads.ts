// Where messages show: in their channel, or in the thread their sealed
// text names. The server keeps its own thread index to page replies, but
// what is shown goes by the sealed reference alone: a reply shows under a
// root only when the root's envelope hash is the one the reply names, so
// a server that swaps ids shows no thread rather than a wrong one.

import type { ChatMessage, ThreadRef } from "./protocol";

/// The messages shown in the channel itself: every one not in a thread.
export function topLevel(list: ChatMessage[]): ChatMessage[] {
  return list.filter((m) => !m.thread);
}

/// The replies shown under `root`, oldest first.
export function repliesOf(root: ChatMessage, list: ChatMessage[]): ChatMessage[] {
  if (!root.hash) return [];
  return list.filter((m) => m.thread?.id === root.id && m.thread.hash === root.hash && !m.deleted);
}

/// How many replies `root` has: as the server counted them in its page of
/// history, or as many as arrived since, whichever is more.
export function replyCount(root: ChatMessage, list: ChatMessage[]): number {
  return Math.max(root.replies ?? 0, repliesOf(root, list).length);
}

/// `replyCount` of every message of `list` that has any, by id.
export function replyCounts(list: ChatMessage[]): Map<number, number> {
  const arrived = new Map<string, number>();
  for (const m of list) {
    if (!m.thread || m.deleted) continue;
    const key = `${m.thread.id}:${m.thread.hash}`;
    arrived.set(key, (arrived.get(key) ?? 0) + 1);
  }
  const out = new Map<number, number>();
  for (const m of list) {
    if (m.thread) continue;
    const count = Math.max(m.replies ?? 0, m.hash ? (arrived.get(`${m.id}:${m.hash}`) ?? 0) : 0);
    if (count > 0) out.set(m.id, count);
  }
  return out;
}

/// When each thread of `list` last moved (server time, seconds), by the id
/// of the message it is under. In one go: a forum asks for all of its posts.
export function lastActivities(list: ChatMessage[]): Map<number, number> {
  const last = new Map<string, number>();
  for (const m of list) if (m.thread && !m.deleted) last.set(`${m.thread.id}:${m.thread.hash}`, m.serverTime);
  const out = new Map<number, number>();
  for (const m of list) {
    if (!m.thread) out.set(m.id, Math.max(m.serverTime, m.lastReplyAt ?? 0, m.hash ? (last.get(`${m.id}:${m.hash}`) ?? 0) : 0));
  }
  return out;
}

/// What a reply or pin names `m` by.
export function refOf(m: ChatMessage): ThreadRef | null {
  return m.hash ? { id: m.id, hash: m.hash } : null;
}

/// The message a pin names: shown only when its hash matches; `changed`
/// when the message with that id isn't the one pinned.
export function pinned(pin: ThreadRef, list: ChatMessage[]): ChatMessage | "changed" | null {
  const m = list.find((x) => x.id === pin.id);
  if (!m) return null;
  return m.hash === pin.hash ? m : "changed";
}

/// Every message known for a channel, its pages and those fetched by id,
/// each once, by id.
export function known(pages: ChatMessage[], loaded: ChatMessage[]): ChatMessage[] {
  const ids = new Set(pages.map((m) => m.id));
  return [...pages, ...loaded.filter((m) => !ids.has(m.id))].sort((a, b) => a.id - b.id);
}

/// Whether `shown`, kept by an app that kept no hashes, takes the thread,
/// title and hash of `m`, which the server now gives under its id: only
/// when `m` is the message kept, so a server handing out another names no
/// reply or pin to it.
export function takesNaming(shown: ChatMessage, m: Omit<ChatMessage, "attachments">): boolean {
  return !shown.hash && !!m.hash && shown.sender === m.sender && shown.sentAt === m.sentAt && shown.text === m.text;
}
