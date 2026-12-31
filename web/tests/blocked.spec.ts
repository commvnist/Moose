import { expect, test } from "@playwright/test";
import { blockedKeys, blockedPeople, entriesOf, learnKeys } from "../src/blocked";
import { fold } from "../src/shared/rich";
import type { ChatMessage } from "../src/shared/protocol";
import { watchConsole } from "./console";

watchConsole();

const eve = { identity: "e1", name: "Eve", addedAt: 1 };

test("someone blocked stays blocked under every key they are known by, and is unblocked whole", () => {
  // Blocked by the key of one community, then seen to be the identity
  // behind it, which another community and a second entry name.
  const inClub = { identity: "c1", name: "Eve at the club", addedAt: 2 };
  const [learnt] = learnKeys([inClub], [{ id: "c1", identity: "e1" }, { id: "b1", identity: "b0" }]);
  expect(learnt.also).toEqual(["e1"]);
  expect(learnKeys([learnt], [{ id: "c1", identity: "e1" }])).toEqual([]);
  // A key under which somebody else signed something links nobody to it: a
  // member blocked by that key stays blocked by it alone.
  const doubt = { held: { key: "h" }, seen: { key: "s" } };
  const doubted = { id: "d1", identity: "d1", keysChanged: "doubted", doubt };
  expect(learnKeys([eve, { ...eve, identity: "d1" }], [doubted])).toEqual([]);
  const list = [learnt, eve];
  expect([...blockedKeys(list)].sort()).toEqual(["c1", "e1"]);
  expect(blockedPeople(list)).toHaveLength(1);
  expect(entriesOf(list, ["e1"])).toEqual(expect.arrayContaining(list));
});

test("whoever is blocked by a member key stays so as they change it, once and again, also where nobody knows who they are", () => {
  const byKey = { identity: "m1", name: "Eve", addedAt: 2 };
  const others = { id: "b2", identity: "b2", earlier: ["b1"] };
  const [once] = learnKeys([byKey], [others, { id: "m2", identity: "m2", earlier: ["m1"] }]);
  expect(once.also).toEqual(["m2"]);
  // This device missed one change, and by now it is certain who they are.
  const [again] = learnKeys([byKey], [{ id: "m3", identity: "e1", earlier: ["m1", "m2"] }]);
  expect([...blockedKeys([again])].sort()).toEqual(["e1", "m1", "m2", "m3"]);
  expect(learnKeys([again], [{ id: "m3", identity: "e1", earlier: ["m1", "m2"] }])).toEqual([]);
  // Blocked by the new key, what they wrote under the old one is hidden too.
  expect(learnKeys([{ ...byKey, identity: "m2" }], [{ id: "m2", identity: "m2", earlier: ["m1"] }])[0].also).toEqual(["m1"]);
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
