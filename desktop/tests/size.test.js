// @ts-check
import assert from "node:assert/strict";
import { test } from "node:test";
import { sizeOn } from "../src/size.js";

test("the window is never larger than the screen, nor smaller than the app can be", () => {
  assert.deepEqual(sizeOn({ width: 1920, height: 1040 }), { width: 1200, height: 800 });
  assert.deepEqual(sizeOn({ width: 1366, height: 728 }), { width: 1200, height: 728 });
  assert.deepEqual(sizeOn({ width: 320, height: 200 }), { width: 420, height: 520 });
});
