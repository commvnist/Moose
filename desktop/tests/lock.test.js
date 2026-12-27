// @ts-check
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readlinkSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { inLocksPlace, mayWrite } from "../src/lock.js";

const dir = mkdtempSync(path.join(tmpdir(), "moose-lock-"));
after(() => rmSync(dir, { recursive: true, force: true }));
const windows = process.platform === "win32";
function folder() {
  const at = mkdtempSync(path.join(dir, "of-"));
  return { at, lock: path.join(at, "SingletonLock") };
}

test("whether the app may write its folder is seen by trying, and nothing is left there", { skip: process.getuid?.() === 0 }, () => {
  const { at } = folder();
  assert.equal(mayWrite(at), true);
  assert.deepEqual(readdirSync(at), []);
  // By permission, not by a mark on the folder: that is all Windows' own answer looks at.
  const user = process.env.USERNAME ?? "";
  if (windows) execFileSync("icacls", [at, "/deny", `${user}:(WD,AD)`]);
  else chmodSync(at, 0o555);
  assert.equal(mayWrite(at), false);
  if (windows) execFileSync("icacls", [at, "/remove:d", user]);
  else chmodSync(at, 0o755);
  assert.equal(mayWrite(path.join(at, "none")), false);
});

test("a lock of the app's is left alone, whoever's it is", { skip: windows }, () => {
  const { at, lock } = folder();
  assert.equal(inLocksPlace(at, []), null);
  symlinkSync("somewhere-123", lock);
  assert.equal(inLocksPlace(at, []), null);
  assert.equal(readlinkSync(lock), "somewhere-123");
});

test("an empty thing in its place goes, where nothing runs for certain", { skip: windows }, () => {
  for (const make of [(/** @type {string} */ at) => mkdirSync(at), (/** @type {string} */ at) => writeFileSync(at, "")]) {
    const { at, lock } = folder();
    const socket = path.join(at, "s", "SingletonSocket");
    symlinkSync(socket, path.join(at, "SingletonSocket"));
    make(lock);
    assert.deepEqual(inLocksPlace(at, [socket]), { thing: lock, gone: false }, "one listens");
    assert.deepEqual(inLocksPlace(at, null), { thing: lock, gone: false }, "the system doesn't say");
    assert.equal(existsSync(lock), true);
    assert.deepEqual(inLocksPlace(at, ["/another"]), { thing: lock, gone: true });
    assert.equal(existsSync(lock), false);
  }
});

test("one with something in it stays", { skip: windows }, () => {
  const one = folder();
  mkdirSync(one.lock);
  writeFileSync(path.join(one.lock, "kept"), "");
  assert.deepEqual(inLocksPlace(one.at, []), { thing: one.lock, gone: false });
  assert.equal(existsSync(path.join(one.lock, "kept")), true);
  const two = folder();
  writeFileSync(two.lock, "text");
  assert.deepEqual(inLocksPlace(two.at, []), { thing: two.lock, gone: false });
  assert.equal(existsSync(two.lock), true);
});
