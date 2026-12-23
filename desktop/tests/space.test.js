// The free space the page is told: a wrong number lets it fill a disk.

import { test } from "node:test";
import assert from "node:assert/strict";
import { freeSpace } from "../src/space.js";

const says = (/** @type {number} */ bavail, /** @type {number} */ bsize) => freeSpace(async () => ({ bavail, bsize, bfree: 1e9 }), "/home/someone");

test("what this user may use is told in bytes, a full disk too", async () => {
  assert.deepEqual(await says(1000, 4096), { bytes: 4_096_000 });
  assert.deepEqual(await says(0, 4096), { bytes: 0 });
});

test("where the system doesn't say, there is no number and no reason", async () => {
  const later = { error: "later" };
  for (const [bavail, bsize] of [[-1, 4096], [1000, 0], [NaN, 4096], [Infinity, 4096]]) assert.deepEqual(await says(bavail, bsize), later, `${bavail} ${bsize}`);
  const missing = async (/** @type {string} */ folder) => Promise.reject(new Error(`ENOENT ${folder}`));
  assert.deepEqual(await freeSpace(missing, "/home/someone"), later);
});
