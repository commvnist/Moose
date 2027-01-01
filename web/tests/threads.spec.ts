// Where a thread's replies and a channel's pins show, by the sealed
// references alone: a server that hands out another message under a
// root's or a pinned message's id shows no thread and no pin.

import { test, expect } from "@playwright/test";
import type { ChatMessage } from "../src/shared/protocol";
import { pinned, repliesOf, repliesSaid, replyCounts, takesNaming } from "../src/shared/threads";
import { Listing } from "../src/log/listing";
import { watchConsole } from "./console";

watchConsole();

function message(id: number, fields: Partial<ChatMessage> = {}): ChatMessage {
  return { id, channel: 1, sender: "aa", sentAt: id, serverTime: id, text: `m${id}`, attachments: [], hash: `h${id}`, ...fields };
}

/// The messages a channel lists.
const channel = (list: ChatMessage[]) => {
  const listing = new Listing();
  return listing.listed(listing.shown(list, [], "aa", true, new Set()), null, true, null).map((s) => s.message.id);
};

test("a reply shows under its root only while the root's hash is the one the reply names", () => {
  const root = message(1);
  const reply = message(2, { thread: { id: 1, hash: "h1" } });
  const list = [root, reply, message(3)];
  expect(channel(list)).toEqual([1, 3]);
  expect(repliesOf(root, list).map((m) => m.id)).toEqual([2]);

  // The server now hands out another message under the root's id: the
  // reply names the old one, so the thread shows nothing, and the reply
  // shows nowhere.
  const swapped = message(1, { text: "another", hash: "other" });
  const after = [swapped, reply, message(3)];
  expect(repliesOf(swapped, after)).toEqual([]);
  expect(replyCounts(after).has(1)).toBe(false);
  expect(channel(after)).toEqual([1, 3]);
});

test("a thread stays under its message where another took its number", () => {
  const [other, root] = [message(3, { hash: "k3" }), message(3.5, { hash: "h3" })];
  const list = [other, root, message(4, { thread: { id: 3, hash: "h3" } })];
  expect(repliesOf(root, list).map((m) => m.id)).toEqual([4]);
  expect(replyCounts(list).has(3)).toBe(false);
});

test("a thread's replies are counted by what is here, never by reactions and edits its server counts too", () => {
  const thread = { id: 1, hash: "h1" };
  const counted = (replies: number, lastReply: number) => message(1, { replies, lastReply, lastReplyAt: 50 });
  const at = (id: number, more: object) => message(id, { serverTime: id * 10, ...more });
  const here = [at(2, { thread }), at(3, { thread }), at(4, { reaction: { target: 2, emoji: "x", custom: null, remove: false } }), at(5, { edit: { target: 3, text: "y" } } as object)];
  const said = (list: ReturnType<typeof message>[]) => repliesSaid(replyCounts(list).get(1), "Has replies");
  expect(said([message(1)])).toBe("");
  expect(said([message(1), at(2, { thread })])).toBe("1 reply");
  // Two replies, a reaction and an edit are the four it counts.
  expect(said([counted(4, 5), ...here])).toBe("2 replies");
  expect(said([counted(3, 5), at(2, { thread })])).toBe("1+ replies");
  expect(said([counted(3, 5)])).toBe("Has replies");
  // What came after it counted stands for none that it did.
  expect(said([counted(3, 2), at(2, { thread }), at(3, { thread }), at(4, { thread })])).toBe("3+ replies");
});

test("a pin shows its message only while the hash matches", () => {
  const list = [message(1), message(2)];
  expect(pinned({ id: 2, hash: "h2" }, list)).toBe(list[1]);
  expect(pinned({ id: 2, hash: "h9" }, list)).toBe("changed");
  expect(pinned({ id: 7, hash: "h7" }, list)).toBeNull();
});

test("a message kept without a hash takes the server's naming only when the server's message is the one kept", () => {
  const kept = message(5, { hash: undefined });
  expect(takesNaming(kept, message(5))).toBe(true);
  expect(takesNaming(kept, message(5, { text: "another" }))).toBe(false);
  expect(takesNaming(kept, message(5, { sender: "bb" }))).toBe(false);
  expect(takesNaming(kept, message(5, { sentAt: 9 }))).toBe(false);
});
