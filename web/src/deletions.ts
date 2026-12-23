// Deleted messages on this device: what is left of one, and the names it
// is remembered by so it isn't shown again. A deletion names its message
// by ref, which holds the sender's identity, and counts only from that
// sender: nobody's deletion matches another's message.

import type { ChatMessage } from "./protocol";

/// What a message is remembered by. The sender is in it whole enough that
/// nobody can make a key that stands for another's.
export function deletionKey(sender: string, ref: string): string {
  return `${sender.slice(0, 32)}:${ref}`;
}

/// What stays of a deleted message: its place, so the thread it roots and
/// the replies quoting it still have one, and nothing it said. `hidden`:
/// removed from this device only. Its place goes when its time comes.
export function emptied<M extends ChatMessage>(m: M, hidden = false): M {
  return {
    id: m.id,
    channel: m.channel,
    sender: m.sender,
    sentAt: m.sentAt,
    serverTime: m.serverTime,
    text: "",
    attachments: [],
    ...(m.sentKey ? { sentKey: m.sentKey } : {}),
    ...(m.ref ? { ref: m.ref } : {}),
    ...(m.hash ? { hash: m.hash } : {}),
    ...(m.thread ? { thread: m.thread } : {}),
    ...(m.replies !== undefined ? { replies: m.replies, lastReplyAt: m.lastReplyAt } : {}),
    deleted: true,
    ...(hidden ? { hidden } : {}),
    ...(m.disappearsAfter ? { disappearsAfter: m.disappearsAfter } : {}),
    ...(m.received !== undefined ? { received: m.received } : {}),
  } as unknown as M;
}

/// What stays of a message that disappeared while replies need its place.
export function disappeared<M extends ChatMessage>(m: M): M {
  const { disappearsAfter: _, hidden: _h, ...left } = emptied(m);
  return { ...left, disappeared: true } as unknown as M;
}
