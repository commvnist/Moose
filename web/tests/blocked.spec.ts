import { expect, test } from "@playwright/test";
import { blockedKeys, blockedPeople, entriesOf, learnKeys } from "../src/blocked";
import { fold } from "../src/shared/rich";
import type { ChatMessage } from "../src/shared/protocol";
import { watchConsole } from "./console";

watchConsole();

test("whoever is blocked stays so as they change their keys, once and again, and is unblocked whole", () => {
  const before = { identity: "e1", name: "Eve", addedAt: 2 };
  const others = { id: "b2", earlier: ["b1"] };
  const [once] = learnKeys([before], [others, { id: "e2", earlier: ["e1"] }]);
  expect(once.also).toEqual(["e2"]);
  // This device missed one change.
  const now = [others, { id: "e3", earlier: ["e1", "e2"] }];
  const [again] = learnKeys([before], now);
  expect([...blockedKeys([again])].sort()).toEqual(["e1", "e2", "e3"]);
  expect(learnKeys([again], now)).toEqual([]);
  // Blocked by the new key, what they wrote under the old one is hidden too.
  const [late] = learnKeys([{ ...before, identity: "e2" }], [{ id: "e2", earlier: ["e1"] }]);
  expect(late.also).toEqual(["e1"]);
  // Two entries that name them are one person, unblocked at once.
  const list = [late, before];
  expect(blockedPeople(list)).toHaveLength(1);
  expect(entriesOf(list, ["e1"])).toEqual(expect.arrayContaining(list));
});

test("reactions and quotes of someone blocked stay out of others' messages", () => {
  const message = (id: number, sender: string, more: Partial<ChatMessage> = {}): ChatMessage => ({
    id,
    channel: 1,
    sender,
    sentAt: 0,
    serverTime: 0,
    text: `text ${id}`,
    attachments: [],
    ref: `r${id}`,
    ...more,
  });
  const list = [
    message(1, "e1"),
    message(2, "b0", { replyTo: 1, targetRef: "r1" }),
    message(3, "e1", { targetRef: "r2", reaction: { target: 2, emoji: "👍", remove: false } }),
    message(4, "b0", { targetRef: "r2", reaction: { target: 2, emoji: "👍", remove: false } }),
  ];
  const reply = fold(list, "a0", true, new Set(["e1"])).find((s) => s.message.id === 2)!;
  expect(reply.reactions.map((r) => r.who)).toEqual([["b0"]]);
  expect((reply.replied as { text: string }).text).not.toContain("text 1");
});
