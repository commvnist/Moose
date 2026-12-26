// @ts-check
import assert from "node:assert/strict";
import { test } from "node:test";
import { boxFor, readPlace } from "../src/place.js";

const LAPTOP = { x: 0, y: 0, width: 1366, height: 728 };
const BESIDE = { x: 1366, y: -200, width: 1920, height: 1040 };
const at = (/** @type {number} */ x, /** @type {number} */ y, width = 1000, height = 700) => ({ x, y, width, height, maximized: false });

test("the first window fits the screen it opens on", () => {
  assert.deepEqual(boxFor(null, [{ x: 0, y: 0, width: 1920, height: 1040 }]), { width: 1200, height: 800 });
  assert.deepEqual(boxFor(null, [LAPTOP]), { width: 1200, height: 728 });
  assert.deepEqual(boxFor(null, []), { width: 1200, height: 800 });
});

test("it opens where it was, on whichever screen", () => {
  assert.deepEqual(boxFor(at(100, 20), [LAPTOP]), { x: 100, y: 20, width: 1000, height: 700 });
  assert.deepEqual(boxFor(at(1500, -150), [LAPTOP, BESIDE]), { x: 1500, y: -150, width: 1000, height: 700 });
  // Windows' own borders reach over the edge by a few pixels.
  assert.deepEqual(boxFor(at(-7, -7), [LAPTOP]), { x: -7, y: -7, width: 1000, height: 700 });
});

test("where its screen is gone, or its top can't be reached, it keeps its size alone", () => {
  for (const lost of [at(1500, -150), at(-950, 100), at(100, -300), at(100, 720), at(1300, 100)]) {
    assert.deepEqual(boxFor(lost, [LAPTOP]), { width: 1000, height: 700 });
  }
});

test("it is never larger than the screen, nor smaller than the app can be", () => {
  assert.deepEqual(boxFor(at(1400, 0, 1900, 1000), [LAPTOP, BESIDE]), { x: 1400, y: 0, width: 1900, height: 1000 });
  assert.deepEqual(boxFor(at(1500, 0, 1900, 1000), [LAPTOP]), { width: 1366, height: 728 });
  assert.deepEqual(boxFor(at(10, 10, 50, 50), [LAPTOP]), { width: 420, height: 520 });
});

test("what isn't a place is none", () => {
  for (const said of [undefined, null, "x", {}, at(0, 0, 0, 10), { ...at(0, 0), x: "1" }, { ...at(0, 0), y: 0.5 }, { ...at(0, 0), width: 1e9 }]) {
    assert.equal(readPlace(said), null);
  }
  assert.deepEqual(readPlace({ ...at(1, 2), maximized: "yes", more: 1 }), at(1, 2));
});
