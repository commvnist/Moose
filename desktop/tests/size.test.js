// @ts-check
import assert from "node:assert/strict";
import { test } from "node:test";
import { inSight, sizeOn } from "../src/size.js";

test("the window is never larger than the screen, nor smaller than the app can be", () => {
  assert.deepEqual(sizeOn({ width: 1920, height: 1040 }), { width: 1200, height: 800 });
  assert.deepEqual(sizeOn({ width: 1366, height: 728 }), { width: 1200, height: 728 });
  assert.deepEqual(sizeOn({ width: 320, height: 200 }), { width: 420, height: 520 });
});

test("a window is out of sight where its top can't be taken hold of on any screen", () => {
  const screens = [{ x: 0, y: 25, width: 1920, height: 1015 }, { x: 1920, y: 0, width: 1280, height: 1024 }];
  const at = (/** @type {number} */ x, /** @type {number} */ y) => ({ x, y, width: 1200, height: 800 });
  for (const [x, y] of [[0, 25], [360, 0], [-1000, 100], [3000, 900], [1500, 900]]) assert.equal(inSight(at(x, y), screens), true, `${x} ${y}`);
  for (const [x, y] of [[3200, 0], [-1150, 100], [100, -400], [100, 1030], [0, 25 + 1015]]) assert.equal(inSight(at(x, y), screens), false, `${x} ${y}`);
  assert.equal(inSight(at(2000, 100), screens.slice(0, 1)), false);
});
