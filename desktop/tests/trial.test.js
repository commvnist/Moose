// @ts-check
// A new version is started once before it takes the old one's place: here
// each is a script that does what a version may do.
import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { replaceAppImage, WontStart } from "../src/install.js";
import { starts, tried, triedIn } from "../src/trial.js";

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

/** Waits until `is`, however busy the computer. */
const until = async (/** @type {() => boolean} */ is) => {
  while (!is()) await new Promise((done) => setTimeout(done, 20));
};

test("one that runs says so, is started as the app was, and leaves nothing", { skip }, async () => {
  const file = version(`echo "$@" > "$0.args"; echo "$APPIMAGELAUNCHER_DISABLE" > "$0.launcher"; ${RUNS}`);
  assert.equal(await starts(file, { version: "1.1.0", dir, args: ["--no-sandbox"] }), "runs");
  assert.equal(readFileSync(`${file}.launcher`, "utf8"), "1\n", "by itself, not by AppImageLauncher");
  const [first, store, tried] = readFileSync(`${file}.args`, "utf8").trim().split(" ");
  assert.deepEqual([first, store], ["--no-sandbox", "--password-store=basic"]);
  const home = triedIn([tried]) ?? "";
  assert.equal(path.dirname(home), dir);
  assert.equal(existsSync(home), false);
});

test("one that ends with a fault or is another version fails, and one that says nothing is late", { skip }, async () => {
  const how = { version: "1.1.0", dir };
  for (const what of ["exit 1", "kill -SEGV $$", 'printf 1.0.9 > "$home/ran"', 'printf 1.0.9 > "$home/ran"; sleep 60']) assert.equal(await starts(version(what), how), "fails", what);
  assert.equal(await starts(version("sleep 60"), { ...how, within: 600 }), "late");
  const no = version("");
  writeFileSync(no, "not a program");
  assert.equal(await starts(no, how), "fails");
  assert.equal(await starts(path.join(dir, "none"), how), "fails");
  assert.deepEqual(readdirSync(dir).filter((name) => name.startsWith("try-")), []);
});

test("one that another took over or ended says nothing about the version", { skip }, async () => {
  for (const what of ["exit 0", "kill -TERM $$", "kill -KILL $$"]) assert.equal(await starts(version(what), { version: "1.1.0", dir }), "untried", what);
});

test("the app ends by itself where it can't say that it runs, or whoever tries it is gone", async () => {
  const its = async (/** @type {string} */ folder, /** @type {Parameters<typeof tried>[1]["ready"]} */ ready) => {
    const ended = /** @type {number[]} */ ([]);
    await tried(folder, { version: "1.1.0", ready, end: (code) => void ended.push(code), within: 100 });
    await until(() => ended.length > 0);
    // Nor a second time.
    await new Promise((done) => setTimeout(done, 200));
    return ended;
  };
  const folder = mkdtempSync(path.join(dir, "says-"));
  assert.deepEqual(await its(folder, async (runs, fails) => (runs(), fails("as it ends its page does too"))), [0]);
  assert.equal(readFileSync(path.join(folder, "ran"), "utf8"), "1.1.0");
  assert.deepEqual(await its(path.join(dir, "none"), async (runs) => runs()), [1], "no room, say");
  assert.deepEqual(await its(folder, async () => {}), [1], "nothing comes");
  assert.deepEqual(await its(folder, () => Promise.reject(new Error("no pages"))), [1]);
});

test("a slow one is waited for, and none outlives its trial, nor what it started", { skip }, async () => {
  assert.equal(await starts(version(`sleep 1; ${RUNS}`), { version: "1.1.0", dir }), "runs");
  const hangs = version('sleep 60 & echo $! > "$0.child"; echo $$ > "$0.own"; wait');
  const given = new AbortController();
  const pid = (/** @type {string} */ name) => (existsSync(`${hangs}.${name}`) ? Number(readFileSync(`${hangs}.${name}`, "utf8")) : 0);
  const trying = starts(hangs, { version: "1.1.0", dir, ended: given.signal });
  await until(() => pid("child") > 0 && pid("own") > 0);
  given.abort();
  // Not only as its minute is over.
  const since = performance.now();
  assert.equal(await trying, "untried");
  assert.ok(performance.now() - since < 30_000, "given up at once");
  await until(() => !alive(pid("child")) && !alive(pid("own")));
});

test("only one that runs takes the old one's place", { skip }, async () => {
  const at = mkdtempSync(path.join(dir, "app-"));
  const to = path.join(at, "Moose.AppImage");
  writeFileSync(to, "old", { mode: 0o755 });
  const old = statSync(to).ino;
  const runs = async (/** @type {string} */ beside) => (await starts(beside, { version: "1.1.0", dir })) === "runs";
  let asked = 0;
  const may = async () => ((asked += 1), true);
  await assert.rejects(replaceAppImage(version("exit 1"), to, may, runs), WontStart);
  assert.deepEqual([statSync(to).ino, asked, readdirSync(at)], [old, 0, ["Moose.AppImage"]]);
  // While it is tried the old one is still there, for a start by hand or after a power cut.
  const seen = /** @type {string[]} */ ([]);
  const good = version(RUNS);
  assert.equal(await replaceAppImage(good, to, may, async (beside) => (seen.push(readFileSync(to, "utf8")), runs(beside))), true);
  assert.deepEqual([seen, asked, readdirSync(at)], [["old"], 1, ["Moose.AppImage"]]);
  assert.equal(readFileSync(to, "utf8"), readFileSync(good, "utf8"));
});
