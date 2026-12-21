// The room kept for a picture goes by what its sender's app said of it,
// which may be anything.

import { test, expect } from "@playwright/test";
import { roomFor, ROOM } from "../src/pictures";
import { watchConsole } from "./console";

watchConsole();

test("a picture's room is its own shape, no larger than a conversation shows", () => {
  expect(roomFor(4000, 3000)).toEqual({ width: 352, height: 264 });
  expect(roomFor(3000, 4000)).toEqual({ width: 228, height: 304 });
  expect(roomFor(200, 100)).toEqual({ width: 200, height: 100 });
});

test("a size that is none, or a shape nobody could see, keeps the room of an unknown picture", () => {
  for (const [w, h] of [[0, 0], [0, 10], [-5, 10], [NaN, 10], [Infinity, 10], [1.5, 10], [undefined, 10], [null, null], ["400", "300"], [4294967295, 4294967295], [1, 100_000], [100_000, 1]]) {
    expect(roomFor(w, h), `${String(w)}x${String(h)}`).toBeNull();
  }
});

test("no size gives more room than a conversation shows, or less than can be tapped", () => {
  for (const w of [1, 2, 17, 352, 353, 9999, 100_000]) {
    for (const h of [1, 2, 17, 304, 305, 9999, 100_000]) {
      const room = roomFor(w, h);
      if (!room) continue;
      expect(room.width).toBeLessThanOrEqual(ROOM.width);
      expect(room.height).toBeLessThanOrEqual(ROOM.height);
      expect(Math.min(room.width, room.height)).toBeGreaterThanOrEqual(44);
    }
  }
});
