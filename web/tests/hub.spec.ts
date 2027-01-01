// The hub through which the worker's features call back into it.

import { test, expect } from "@playwright/test";
import { hub, join, type Hub } from "../src/worker/hub";

test("a call through the hub names what was called too early, and reaches the worker once joined", () => {
  expect(() => hub.persist()).toThrow("hub.persist was called before join");
  expect(() => hub.push()).toThrow("hub.push was called before join");
  const called: string[] = [];
  const parts: Hub = {
    persist: async () => void called.push("persist"),
    push: () => void called.push("push"),
    after: () => void called.push("after"),
    afterSpace: () => void called.push("afterSpace"),
    flush: () => void called.push("flush"),
    lookAnew: () => void called.push("lookAnew"),
    startSpace: () => void called.push("startSpace"),
    callHolds: () => false,
    connAt: () => {
      throw new Error("not called");
    },
    connFor: () => {
      throw new Error("not called");
    },
    close: () => void called.push("close"),
    returnCommunity: () => void called.push("returnCommunity"),
    readFrom: () => void called.push("readFrom"),
    unrelay: () => void called.push("unrelay"),
    published: async () => null,
    tellFriends: async () => void called.push("tellFriends"),
    syncInbox: async () => void called.push("syncInbox"),
    viewOf: () => {
      throw new Error("not called");
    },
    authed: async () => new Response(),
    keepChoice: async () => void called.push("keepChoice"),
    syncVault: async () => true,
    settleStatuses: () => void called.push("settleStatuses"),
    wakeAnew: () => void called.push("wakeAnew"),
    api: async () => {
      throw new Error("not called");
    },
    admissionBody: () => ({}),
  };
  join(parts);
  void hub.persist();
  hub.push();
  expect(called).toEqual(["persist", "push"]);
  expect(() => join(parts)).toThrow("hub.join was called twice");
});
