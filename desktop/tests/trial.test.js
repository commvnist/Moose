// @ts-check
// A new version is started once before it takes the old one's place: here
// each is a script that does what a version may do.
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { replaceAppImage, WontStart } from "../src/install.js";
import { starts, triedIn } from "../src/trial.js";

const dir = mkdtempSync(path.join(tmpdir(), "moose-trial-"));
after(() => rmSync(dir, { recursive: true, force: true }));
const skip = process.platform === "win32";

/** A version that does `what`: `$home` is the folder it is tried in. */
function version(/** @type {string} */ what) {
  const file = path.join(mkdtempSync(path.join(dir, "of-")), "Moose.AppImage.new");
  writeFileSync(file, `#!/bin/sh\nfor one; do case "$one" in --try=*) home="\${one#--try=}";; esac; done\n${what}\n`);
  chmodSync(file, 0o755);
  return file;
}
const RUNS = 'printf 1.1.0 > "$home/ran"';
const alive = (/** @type {number} */ pid) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

test("one that runs says so, is started as the app was, and leaves nothing", { skip }, async () => {
  const file = version(`echo "$@" > "$0.args"; ${RUNS}`);
  assert.equal(await starts(file, { version: "1.1.0", dir, args: ["--no-sandbox"] }), true);
  const [first, store, tried] = readFileSync(`${file}.args`, "utf8").trim().split(" ");
  assert.deepEqual([first, store], ["--no-sandbox", "--password-store=basic"]);
  const home = triedIn([tried]) ?? "";
  assert.equal(path.dirname(home), dir);
  assert.equal(existsSync(home), false);
});

test("one that ends at once, says nothing, or is another version doesn't", { skip }, async () => {
  const how = { version: "1.1.0", dir, within: 600 };
  for (const what of ["exit 0", "exit 1", "kill -SEGV $$", "sleep 60", 'printf 1.0.9 > "$home/ran"']) assert.equal(await starts(version(what), how), false, what);
  const no = version("");
  writeFileSync(no, "not a program");
  assert.equal(await starts(no, how), false);
  assert.equal(await starts(path.join(dir, "none"), how), false);
  assert.deepEqual(readdirSync(dir).filter((name) => name.startsWith("try-")), []);
});

test("a slow one is waited for, and none outlives its trial, nor what it started", { skip }, async () => {
  assert.equal(await starts(version(`sleep 1; ${RUNS}`), { version: "1.1.0", dir }), true);
  const hangs = version('sleep 60 & echo $! > "$0.child"; echo $$ > "$0.own"; wait');
  const given = new AbortController();
  setTimeout(() => given.abort(), 500);
  const since = performance.now();
  assert.equal(await starts(hangs, { version: "1.1.0", dir, ended: given.signal }), false);
  assert.ok(performance.now() - since < 5_000, "given up at once");
  await new Promise((done) => setTimeout(done, 100));
  for (const name of ["child", "own"]) assert.equal(alive(Number(readFileSync(`${hangs}.${name}`, "utf8"))), false, name);
});

test("only one that runs takes the old one's place", { skip }, async () => {
  const at = mkdtempSync(path.join(dir, "app-"));
  const to = path.join(at, "Moose.AppImage");
  writeFileSync(to, "old", { mode: 0o755 });
  const old = statSync(to).ino;
  const tried = (/** @type {string} */ beside) => starts(beside, { version: "1.1.0", dir });
  let asked = 0;
  const may = async () => ((asked += 1), true);
  await assert.rejects(replaceAppImage(version("exit 1"), to, may, tried), WontStart);
  assert.deepEqual([statSync(to).ino, asked, readdirSync(at)], [old, 0, ["Moose.AppImage"]]);
  // While it is tried the old one is still there, for a start by hand or after a power cut.
  const seen = /** @type {string[]} */ ([]);
  const good = version(RUNS);
  assert.equal(await replaceAppImage(good, to, may, async (beside) => (seen.push(readFileSync(to, "utf8")), tried(beside))), true);
  assert.deepEqual([seen, asked, readdirSync(at)], [["old"], 1, ["Moose.AppImage"]]);
  assert.equal(readFileSync(to, "utf8"), readFileSync(good, "utf8"));
});
