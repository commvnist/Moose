// What the app draws of a call: whom a change concerns, how the pictures
// share the room, and which of them is large.

import { test, expect } from "@playwright/test";
import { CallStore, type CallParticipant, type CallState } from "../src/callState";
import { grid, largeOf, NARROWEST, type Picture } from "../src/calls/tiles";
import { watchConsole } from "./console";

watchConsole();

test("a change to one person is told once and leaves the others as they were", () => {
  const people = ["a", "b", "c"].map((device) => ({ device, speaking: false }) as CallParticipant);
  // Call.ts works on one state in place and shows it again and again.
  const state = { participants: people, muted: false } as CallState;
  const store = new CallStore();
  let told = 0;
  store.subscribe(() => told++);
  store.show(state, null, null);
  const before = store.snapshot().call!;
  store.show(state, null, null);
  expect(told).toBe(1);

  people[1].speaking = true;
  store.show(state, null, null);
  const after = store.snapshot().call!;
  expect(told).toBe(2);
  expect(after.participants.map((p, i) => p === before.participants[i])).toEqual([true, false, true]);
  expect(before.participants[1].speaking).toBe(false);
});

test("equal pictures stay inside their room, until they would be too small to tell who is who", () => {
  for (const [width, height] of [[344, 260], [1100, 440], [1600, 560]]) {
    for (let count = 1; count <= 25; count++) {
      const g = grid(width, height, count, 8);
      const rows = Math.ceil(count / g.columns);
      expect(g.columns * g.width + (g.columns - 1) * 8).toBeLessThanOrEqual(width);
      // Only tiles that another column would make too narrow may scroll.
      const narrower = (width - g.columns * 8) / (g.columns + 1);
      if (narrower >= NARROWEST) expect(rows * g.height + (rows - 1) * 8).toBeLessThanOrEqual(height);
      expect(g.width).toBeGreaterThanOrEqual(NARROWEST);
    }
  }
  expect(grid(1100, 440, 2, 8).columns).toBe(2);
  expect(grid(344, 400, 2, 8).columns).toBe(1);
});

test("the large picture is the one chosen while it is there, else the newest screen of someone else", () => {
  const pictures: Picture[] = [
    { device: "me", kind: "screen" },
    { device: "a", kind: "screen" },
    { device: "a", kind: "camera" },
  ];
  expect(largeOf(pictures, null, "me", ["a", "me"])).toBe("screen a");
  expect(largeOf(pictures, "camera a", "me", ["a"])).toBe("camera a");
  expect(largeOf(pictures, "camera gone", "me", ["a"])).toBe("screen a");
  expect(largeOf(pictures, "equal", "me", ["a"])).toBe(null);
  expect(largeOf(pictures, null, "me", ["me"])).toBe(null);
});
