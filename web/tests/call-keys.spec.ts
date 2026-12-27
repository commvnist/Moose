// When a call's frame keys go into LiveKit's keyring and are overwritten,
// with LiveKit's keyring and the clock stood in for: a keyring that takes
// a moment for each key, as LiveKit's key import does, and a clock the
// test moves.

import { test, expect } from "@playwright/test";
import { KeySchedule, OLD_KEYS_KEPT_MS, OWN_KEY_DELAY_MS, SLOTS, type EpochKeys, type Keyring } from "../src/callKeys";
import { watchConsole } from "./console";

watchConsole();

/// What each device's slots hold now.
class Ring implements Keyring {
  slots = new Map<string, Uint8Array[]>();
  async put(device: string, slot: number, key: Uint8Array) {
    // A later task, as crypto.subtle.importKey resolves.
    await new Promise((done) => setTimeout(done, 0));
    const held = this.slots.get(device) ?? Array.from({ length: SLOTS }, () => new Uint8Array(16));
    held[slot] = new Uint8Array(key);
    this.slots.set(device, held);
  }
  /// The slots of `device` that hold `key`.
  holding(device: string, key: Uint8Array): number[] {
    return (this.slots.get(device) ?? []).flatMap((k, slot) => (k.every((b, i) => b === key[i]) ? [slot] : []));
  }
}

class Clock {
  now = 0;
  private jobs: { at: number; job: () => void; live: boolean }[] = [];
  timer = (job: () => void, ms: number) => {
    const entry = { at: this.now + ms, job, live: true };
    this.jobs.push(entry);
    return () => (entry.live = false);
  };
  /// Moves to `at`, running each timer due on the way.
  advance(to: number) {
    for (;;) {
      const due = this.jobs.filter((j) => j.live && j.at <= to).sort((a, b) => a.at - b.at)[0];
      if (!due) break;
      due.live = false;
      this.now = due.at;
      due.job();
    }
    this.now = to;
  }
}

function key(byte: number): Uint8Array {
  return new Uint8Array(16).fill(byte);
}

function b64(bytes: Uint8Array): string {
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

/// An epoch's keys: each device with its key's fill byte, at `slot`.
function epoch(slot: number, devices: Record<string, number>, removed: string[] = []): EpochKeys {
  return {
    keys: Object.entries(devices).map(([device, byte]) => ({ identity: device, device, keyIndex: slot, key: b64(key(byte)) })),
    removed,
  };
}

function setUp() {
  const ring = new Ring();
  const clock = new Clock();
  const failures: unknown[] = [];
  const schedule = new KeySchedule(ring, () => "me", (e) => failures.push(e), clock.timer);
  return { ring, clock, schedule, failures };
}

test("a remote key is set at once, this device's own a second after a commit that removes no one, and old slots are overwritten after five seconds", async () => {
  const { ring, clock, schedule } = setUp();
  await schedule.keys(epoch(1, { me: 1, a: 2 }));
  // The first epoch here: this device's key at once.
  expect(ring.holding("me", key(1))).toEqual([1]);
  expect(ring.holding("a", key(2))).toEqual([1]);

  clock.advance(2_000);
  await schedule.keys(epoch(2, { me: 3, a: 4 }));
  expect(ring.holding("a", key(4))).toEqual([2]);
  expect(ring.holding("me", key(3))).toEqual([]);
  clock.advance(2_000 + OWN_KEY_DELAY_MS - 1);
  await schedule.idle();
  expect(ring.holding("me", key(3))).toEqual([]);
  clock.advance(2_000 + OWN_KEY_DELAY_MS);
  await schedule.idle();
  expect(ring.holding("me", key(3))).toEqual([2]);

  // The previous epoch's key still decodes late frames until the scrub.
  expect(ring.holding("a", key(2))).toEqual([1]);
  clock.advance(2_000 + OLD_KEYS_KEPT_MS);
  await schedule.idle();
  expect(ring.holding("a", key(2))).toEqual([]);
  expect(ring.holding("a", key(4))).toEqual([2]);
  // This device's own slots are never overwritten.
  expect(ring.holding("me", key(1))).toEqual([1]);
});

test("while people come one after another, each hears this device a second after they came", async () => {
  const { ring, clock, schedule } = setUp();
  await schedule.keys(epoch(1, { me: 1, a: 2 }));
  // One more every 0.6 seconds, who has the keys from their own epoch on.
  for (let n = 2; n <= 10; n++) {
    clock.advance(n * 600);
    await schedule.keys(epoch(n, { me: 10 + n, a: 2 }));
    clock.advance(n * 600 + 500);
    await schedule.idle();
    if (n > 2) expect(ring.holding("me", key(10 + n - 1)), `whom epoch ${n - 1} let in`).toEqual([n - 1]);
    expect(ring.holding("me", key(10 + n))).toEqual([]);
  }
  // A removal moves it on at once, and no step before it comes after.
  clock.advance(6_600);
  await schedule.keys(epoch(11, { me: 30, a: 2 }, ["r"]));
  expect(ring.holding("me", key(30))).toEqual([11]);
  const put: number[] = [];
  const puts = ring.put.bind(ring);
  ring.put = (device, slot, k) => (device === "me" && put.push(slot), puts(device, slot, k));
  clock.advance(20_000);
  await schedule.idle();
  expect(put).toEqual([]);
});

test("a removal that lands while an older epoch's slots are being overwritten keeps the removed device's keys out", async () => {
  const { ring, clock, schedule } = setUp();
  await schedule.keys(epoch(1, { me: 1, a: 2, r: 3 }));
  // The five-second overwrite starts; the removal arrives during it.
  clock.advance(OLD_KEYS_KEPT_MS);
  const removal = schedule.keys(epoch(2, { me: 4, a: 5 }, ["r"]));
  await removal;
  await schedule.idle();
  clock.advance(OLD_KEYS_KEPT_MS * 3);
  await schedule.idle();
  expect(ring.holding("r", key(3))).toEqual([]);
  // A removal moves this device to the new key at once.
  expect(ring.holding("me", key(4))).toEqual([2]);
});

test("after a commit that removes someone, the previous epoch's keys are overwritten a second later, not five", async () => {
  // The removed device knows every member's previous key; senders move off
  // it at once on a removal, so receivers keep it only for frames in flight.
  const { ring, clock, schedule } = setUp();
  await schedule.keys(epoch(1, { me: 1, a: 2, r: 3 }));
  clock.advance(10_000);
  await schedule.keys(epoch(2, { me: 4, a: 5 }, ["r"]));
  clock.advance(10_000 + OWN_KEY_DELAY_MS - 1);
  await schedule.idle();
  expect(ring.holding("a", key(2))).toEqual([1]);
  clock.advance(10_000 + OWN_KEY_DELAY_MS);
  await schedule.idle();
  expect(ring.holding("a", key(2))).toEqual([]);
  expect(ring.holding("a", key(5))).toEqual([2]);
});

test("a commit that removes no one, landing within a second of a removal, doesn't keep the removed device's keys for five more seconds", async () => {
  const { ring, clock, schedule } = setUp();
  await schedule.keys(epoch(1, { me: 1, a: 2, r: 3 }));
  clock.advance(10_000);
  await schedule.keys(epoch(2, { me: 4, a: 5 }, ["r"]));
  clock.advance(10_500);
  await schedule.keys(epoch(3, { me: 6, a: 7, b: 8 }));
  clock.advance(10_000 + OWN_KEY_DELAY_MS);
  await schedule.idle();
  // The epoch the removed device knew is gone; the two since are kept.
  expect(ring.holding("a", key(2))).toEqual([]);
  expect(ring.holding("a", key(5))).toEqual([2]);
  expect(ring.holding("a", key(7))).toEqual([3]);
  expect(ring.holding("b", key(8))).toEqual([3]);
  // Then the add-only commit's own overwrite, five seconds after it.
  clock.advance(10_500 + OLD_KEYS_KEPT_MS);
  await schedule.idle();
  expect(ring.holding("a", key(5))).toEqual([]);
  expect(ring.holding("a", key(7))).toEqual([3]);
});

test("a device the log no longer entitles is neither heard nor able to hear this device until the group drops it", async () => {
  const { ring, clock, schedule } = setUp();
  await schedule.keys(epoch(1, { me: 1, a: 2, r: 3 }));
  clock.advance(1_000);
  await schedule.keys(epoch(2, { me: 4, a: 5, r: 6 }));
  clock.advance(1_500);
  await schedule.unentitledDevices(["r"]);
  // The commit's own timers come due.
  clock.advance(1_000 + OLD_KEYS_KEPT_MS);
  await schedule.idle();
  expect(ring.holding("r", key(6))).toEqual([]);
  expect(ring.holding("r", key(3))).toEqual([]);
  expect(ring.holding("me", key(4))).toEqual([]);
  expect(ring.holding("me", key(1))).toEqual([]);
  // Another member's key stays.
  expect(ring.holding("a", key(5))).toEqual([2]);

  // The group drops it: this device sends under the new key again.
  clock.advance(10_000);
  await schedule.keys(epoch(3, { me: 7, a: 8 }, ["r"]));
  expect(ring.holding("me", key(7))).toEqual([3]);
});

test("with no group, no key is held", async () => {
  const { ring, schedule } = setUp();
  await schedule.keys(epoch(1, { me: 1, a: 2 }));
  await schedule.keys({ keys: [], removed: [] });
  expect(ring.holding("a", key(2))).toEqual([]);
  expect(ring.holding("me", key(1))).toEqual([]);
});

test("a commit that still holds a device the log no longer entitles puts neither its key nor this device's own", async () => {
  const { ring, clock, schedule } = setUp();
  await schedule.keys(epoch(1, { me: 1, a: 2, r: 3 }));
  await schedule.unentitledDevices(["r"]);
  // Another commit lands before the one that drops it.
  clock.advance(1_000);
  await schedule.keys(epoch(2, { me: 4, a: 5, r: 6 }));
  clock.advance(1_000 + OLD_KEYS_KEPT_MS);
  await schedule.idle();
  expect(ring.holding("r", key(6))).toEqual([]);
  expect(ring.holding("me", key(4))).toEqual([]);
  expect(ring.holding("a", key(5))).toEqual([2]);
});

test("a key that can't be set stops the schedule and is reported, rather than stalling later changes unseen", async () => {
  const { ring, schedule, failures } = setUp();
  const put = ring.put.bind(ring);
  let refuse = true;
  ring.put = async (device, slot, k) => {
    if (refuse && device === "a") {
      refuse = false;
      throw new Error("import failed");
    }
    await put(device, slot, k);
  };
  await schedule.keys(epoch(1, { me: 1, a: 2 }));
  expect(failures).toHaveLength(1);
  // Nothing more is done: the call ends.
  await schedule.keys(epoch(2, { me: 3, a: 4 }));
  expect(ring.holding("a", key(4))).toEqual([]);
});
