// Removing or banning someone with what they leave, on a stand-in for the
// connection that can be cut halfway.

import { test, expect } from "@playwright/test";
import type { Action, Invite, Removal, View } from "../src/shared/protocol";
import { remove, type Hands } from "../src/shared/removal";
import { watchConsole } from "./console";

watchConsole();

/// A community with Zed ("z"), an invite link and a webhook Zed made and
/// three messages, the first from before Zed changed keys, on a server that takes `takes` changes and then goes
/// quiet.
function community(takes: number) {
  const server = { takes, refuses: "", log: [] as string[], keys: ["z", "z before"] };
  const members = new Set(["me", "y", "z"]);
  const bans = new Set<string>();
  const hooks = new Set([5]);
  const messages = new Set([1, 2, 3]);
  let cancelled = false;
  let queue: Action[] = [];
  function land(a: Action) {
    server.log.push(a.kind);
    if (a.kind === "ban" || a.kind === "kick") members.delete(a.member);
    if (a.kind === "ban") bans.add(a.member);
    if (a.kind === "revokeInvite") cancelled = true;
    if (a.kind === "deleteWebhook") hooks.delete(a.webhook);
    if (a.kind === "deleteMessage") messages.delete(a.id);
  }
  const hands: Hands = {
    view: () =>
      ({
        community: {
          members: [...members].map((id) => ({ id })),
          bans: [...bans].map((id) => ({ id })),
          webhooks: [...hooks].map((id) => ({ id, maker: "z" })),
          channels: [{ id: 1, kind: "text", canView: true, canManageMessages: true }],
        },
      }) as unknown as View,
    invites: () => [{ id: "i", maker: "z", joined: [{ member: "y" }], state: cancelled ? "cancelled" : bans.has("z") ? "banned" : members.has("z") ? "open" : "removed" }] as unknown as Invite[],
    keysOf: (member) => (member === "z" || server.keys.includes(member) ? server.keys : [member]),
    act(a) {
      if (a.kind === "kick" && !members.has(a.member)) throw new Error("not a member");
      queue.push(a);
    },
    async settled() {
      while (queue.length && server.takes > 0 && !server.refuses) {
        land(queue.shift()!);
        server.takes -= 1;
      }
      const refused = server.refuses || null;
      // As the engine: what waits behind a refused change is dropped.
      if (refused) queue = [];
      return { refused: queue.length ? null : refused, waiting: queue.length > 0 };
    },
    page: async () => ({ messages: [...messages].map((id) => ({ id, channel: 1, sender: id === 1 ? "z before" : "z", serverTime: 100 })), more: false }),
  };
  return { server, hands };
}

const all = (ban: boolean): Removal => ({ member: "z", ban, suspend: true, brought: ["y"], invites: true, cameBy: true, webhooks: true, since: 0 });

for (const ban of [true, false]) {
  const first = ban ? "ban" : "kick";
  test(`a connection lost during a ${first} is said, and trying again does the rest once`, async () => {
    const { server, hands } = community(0);
    // Nothing reached the server.
    await expect(remove(hands, all(ban))).rejects.toThrow("may not be");
    // While that still waits, nothing is sent behind it.
    await expect(remove(hands, all(ban))).rejects.toThrow("your last change");
    // It lands, then, for a ban who came by their link, the webhook and a
    // message go before the server is quiet. The link itself ended with it.
    server.takes = 1;
    await hands.settled();
    server.takes = ban ? 3 : 2;
    const cut = await remove(hands, all(ban));
    expect(cut.deleted).toBe(1);
    expect(cut.problem).toContain("Not done yet: 2 messages.");
    server.takes = 100;
    await hands.settled();
    expect(await remove(hands, all(ban))).toEqual({ deleted: 0, problem: null });
    expect(server.log).toEqual([first, ...(ban ? ["ban"] : []), "deleteWebhook", "deleteMessage", "deleteMessage", "deleteMessage"]);
  });
}

test("only messages known to be deleted are counted when the server refuses", async () => {
  const { server, hands } = community(1);
  const settled = hands.settled;
  hands.settled = async () => {
    if (server.log.length) server.refuses = "Too many changes today.";
    return settled();
  };
  const { deleted, problem } = await remove(hands, all(true));
  expect(deleted).toBe(0);
  expect(problem).toBe("Too many changes today. Not done yet: 1 other person, 1 webhook and 3 messages.");
});

test("someone who changes keys while being banned isn't said to be banned", async () => {
  const { server, hands } = community(1);
  const settled = hands.settled;
  hands.settled = async () => {
    const answer = await settled();
    if (server.log.length) server.keys = ["z after", "z", "z before"];
    return answer;
  };
  await expect(remove(hands, all(true))).rejects.toThrow("changed keys");
});
