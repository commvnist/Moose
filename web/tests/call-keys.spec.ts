// The engine's frame keys go into LiveKit's keyring one after another, in the
// order given: a keyring that takes a moment for each, as LiveKit's key import
// does, stands in for it. When each goes in is for the engine
// (crates/client/src/call/keys.rs).

import { test, expect } from "@playwright/test";
import { KeyQueue, SLOTS, type Keyring } from "../src/callKeys";
import { watchConsole } from "./console";

watchConsole();

const key = (byte: number) => btoa(String.fromCharCode(...new Array(16).fill(byte))).replace(/=+$/, "");

function setUp() {
  const put: [device: string, slot: number, byte: number][] = [];
  const failures: unknown[] = [];
  const ring: Keyring & { fails: boolean } = {
    fails: false,
    async put(device, slot, bytes) {
      // The first of them takes the longest.
      await new Promise((done) => setTimeout(done, 20 - 5 * Math.min(put.length, 3)));
      if (this.fails) throw new Error("import failed");
      expect([bytes.length, slot < SLOTS]).toEqual([16, true]);
      put.push([device, slot, bytes[0]]);
    },
  };
  return { put, failures, ring, keys: new KeyQueue(ring, (error) => failures.push(error)) };
}

test("keys go into the keyring in the order given, and none before the room is joined", async () => {
  const { put, keys } = setUp();
  void keys.put([{ device: "me", slot: 1, key: key(1) }, { device: "a", slot: 4, key: key(2) }]);
  const last = keys.put([{ device: "a", slot: 5, key: key(3) }, { device: "me", slot: 2, key: key(4) }]);
  await new Promise((done) => setTimeout(done, 50));
  expect(put).toEqual([]);
  keys.connected();
  await last;
  expect(put).toEqual([["me", 1, 1], ["a", 4, 2], ["a", 5, 3], ["me", 2, 4]]);
});

test("a key that can't be put is reported once, and nothing more is put", async () => {
  const { put, keys, ring, failures } = setUp();
  keys.connected();
  await keys.put([{ device: "me", slot: 1, key: key(1) }]);
  ring.fails = true;
  await keys.put([{ device: "a", slot: 1, key: key(2) }, { device: "b", slot: 1, key: key(3) }]);
  expect(failures).toHaveLength(1);
  ring.fails = false;
  await keys.put([{ device: "a", slot: 1, key: key(2) }]);
  expect(put).toEqual([["me", 1, 1]]);
  expect(failures).toHaveLength(1);
});

test("once the call has ended nothing more is put", async () => {
  const { put, keys } = setUp();
  keys.connected();
  const first = keys.put([{ device: "me", slot: 1, key: key(1) }, { device: "a", slot: 1, key: key(2) }]);
  await new Promise((done) => setTimeout(done, 5));
  keys.stop();
  await first;
  expect(put).toEqual([["me", 1, 1]]);
});
