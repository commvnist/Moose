import { expect, test } from "@playwright/test";
import { fold } from "../src/shared/rich";
import type { ChatMessage } from "../src/shared/protocol";
import { watchConsole } from "./console";

watchConsole();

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
