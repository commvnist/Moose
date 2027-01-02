// The hub through which the worker's features call back into it.

import { test, expect } from "@playwright/test";
import { hub, join, type Hub } from "../src/worker/hub";

test("a call through the hub names what was called too early, and reaches the worker once joined", () => {
  expect(() => hub.persist()).toThrow("hub.persist was called before join");
  expect(() => hub.push()).toThrow("hub.push was called before join");
  const called: string[] = [];
  const parts: Hub = {
    persist: async () => void called.push("persist"),
    look: async () => void called.push("look"),
    push: () => void called.push("push"),
    after: () => void called.push("after"),
    afterSpace: () => void called.push("afterSpace"),
    published: async () => new Response(),
    syncInbox: async () => void called.push("syncInbox"),
    viewOf: () => {
      throw new Error("not called");
    },
    authed: async () => new Response(),
    unsigned: async () => new Response(),
    syncList: async () => void called.push("syncList"),
    removed: async () => void called.push("removed"),
    accountMoved: () => void called.push("accountMoved"),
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
