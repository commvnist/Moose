// @ts-check
// Which release the app installs by itself, and when, and that it is the
// file that was signed. The first table is Android's too (ReleasesTest.java).

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { argsAgain, cutAgain, due, Installs, look, NoRoom, ownFile, replaceAppImage, toSay, triedOften, withoutRoom } from "../src/install.js";
import { endOf, keys, listAfter, NO_RELEASES } from "./website.js";

const HOUR = 3600_000;
const DAY = 24 * HOUR;
const signing = keys();
const folders = /** @type {string[]} */ ([]);
after(() => {
  signing.remove();
  for (const dir of folders) rmSync(dir, { recursive: true, force: true });
});
const folder = () => {
  const dir = mkdtempSync(path.join(tmpdir(), "moose-install-"));
  folders.push(dir);
  return dir;
};

/** Looks at `days` one after another, each the versions offered then as
 * "version" or "version:other files" or "version!" (urgent), the newest
 * first, at `at`; "?" is no answer. Gives what is due after each.
 * @param {[number, string][]} days
 */
async function looks(days, current = "1.0.0", failed = null) {
  /** @type {import("../src/install.js").Waiting[]} */
  let waiting = [];
  const found = [];
  for (const [at, offered] of days) {
    const its = new Map(offered.split(" ").map((o) => [o.replace(/[:!?].*/, ""), o]));
    const ask = async (/** @type {string} */ version) => {
      const one = its.get(version);
      if (!one) return /** @type {const} */ ("gone");
      return one.endsWith("?") ? null : { sums: one.replace("!", ""), urgent: one.endsWith("!") };
    };
    waiting = await look(waiting, { now: at, current, newest: [...its.keys()][0], ask });
    found.push(due(waiting, failed)?.version ?? "-");
  }
  return found.join(" ");
}

test("a release is due once it was seen, unchanged, for three days", async () => {
  const T = 1_800_000_000_000;
  /** @type {[string, [number, string][], string][]} */
  const table = [
    ["after three days", [[T, "1.1.0"], [T + DAY, "1.1.0"], [T + 2 * DAY, "1.1.0"], [T + 3 * DAY, "1.1.0"]], "- - - 1.1.0"],
    ["one each day doesn't start the wait anew", [[T, "1.1.0"], [T + DAY, "1.2.0 1.1.0"], [T + 2 * DAY, "1.3.0 1.2.0 1.1.0"], [T + 3 * DAY, "1.4.0 1.3.0 1.2.0 1.1.0"], [T + 4 * DAY, "1.4.0 1.3.0 1.2.0 1.1.0"]], "- - - 1.1.0 1.2.0"],
    ["taken back", [[T, "1.1.0"], [T + DAY, "1.1.0"], [T + 2 * DAY, "1.0.0"], [T + 3 * DAY, "1.1.0"], [T + 4 * DAY, "1.1.0"]], "- - - - -"],
    ["other files under the same version", [[T, "1.1.0"], [T + DAY, "1.1.0"], [T + 2 * DAY, "1.1.0:x"], [T + 3 * DAY, "1.1.0:x"], [T + 5 * DAY, "1.1.0:x"]], "- - - - -"],
    ["marked urgent", [[T, "1.1.0!"], [T + DAY, "1.1.0!"]], "- 1.1.0"],
    ["no answer counts for nothing", [[T, "1.1.0"], [T + DAY, "1.1.0?"], [T + 2 * DAY, "1.1.0?"], [T + 3 * DAY, "1.1.0?"], [T + 4 * DAY, "1.1.0"]], "- - - - -"],
    ["the clock put forward", [[T, "1.1.0"], [T + 900 * DAY, "1.1.0"], [T + 900 * DAY + HOUR, "1.1.0"]], "- - -"],
    ["the clock put back", [[T, "1.1.0"], [T - 900 * DAY, "1.1.0"], [T - 899 * DAY, "1.1.0"], [T - 898 * DAY, "1.1.0"], [T - 897 * DAY, "1.1.0"]], "- - - - 1.1.0"],
    ["first seen with the clock at 1970", [[0, "1.1.0"], [T, "1.1.0"], [T + HOUR, "1.1.0"]], "- - -"],
    ["the same and older ones", [[T, "1.0.0 0.9.0"], [T + 9 * DAY, "1.0.0 0.9.0"], [T + 18 * DAY, "0.9.0"]], "- - -"],
    ["two hours early on the last day", [[T, "1.1.0"], [T + DAY, "1.1.0"], [T + 2 * DAY, "1.1.0"], [T + 3 * DAY - 2 * HOUR, "1.1.0"]], "- - - 1.1.0"],
  ];
  for (const [what, days, expected] of table) assert.equal(await looks(days), expected, what);
  const three = /** @type {[number, string][]} */ ([0, 1, 2, 3].map((d) => [T + d * DAY, "1.2.0 1.1.0"]));
  assert.equal(await looks(three, "1.0.0", /** @type {any} */ ("1.2.0")), "- - - -", "nor the one that failed, nor one below it");
});

/// The list a version of these tests brings: the ones below it, each as `offered` has it.
/** @returns {string} */
function listOf(/** @type {string} */ version) {
  const before = ["1.1.0", "1.2.0", "1.3.0"].filter((one) => one < version).at(-1);
  return before ? listAfter(papers(before)) : NO_RELEASES;
}

/// A release as its page holds it, with an installer of `body`.
/** @returns {Record<string, string>} */
function offered(/** @type {string} */ version, body = `installer of ${version}`, more = "", key = "release", list = listOf(version)) {
  const its = papers(version, body, more, list);
  return { ...its, "SHA256SUMS.sig": signing.sign(its.SHA256SUMS, key) };
}

function papers(/** @type {string} */ version, body = `installer of ${version}`, more = "", list = listOf(version)) {
  const hash = (/** @type {string} */ text) => createHash("sha256").update(text).digest("hex");
  const about = `Moose v${version}\ncommit ${"a".repeat(40)}\ndate 2027-01-20\nlog ${endOf(list)}\n${more}`;
  const sums = `${hash(about)}  RELEASE\n${hash(list)}  RELEASES\n${hash(body)}  app.exe\n`;
  return /** @type {Record<string, string>} */ ({ RELEASE: about, RELEASES: list, "app.exe": body, SHA256SUMS: sums });
}

/// The app's updates over releases that `page` holds, the newest its first.
function app(/** @type {Record<string, Record<string, string>>} */ page, dir = folder(), current = "1.0.0") {
  const at = { now: 1_800_000_000_000, status: 0 };
  const installs = new Installs({
    dir,
    name: "app.exe",
    current,
    now: () => at.now,
    signers: async () => signing.signers,
    newest: async () => Object.keys(page)[0] ?? null,
    get: async (version, file, take) => {
      if (at.status) return at.status;
      const text = page[version]?.[file];
      if (text === undefined) return 404;
      for (let i = 0; i < text.length; i += 7) take(Buffer.from(text.slice(i, i + 7)));
      return 200;
    },
  });
  return { installs, at, dir };
}

const files = (/** @type {string} */ dir) => readdirSync(dir).filter((f) => f !== "updates.json");

test("with the person's yes it is fetched when due, and taken once", async () => {
  const page = { "1.1.0": offered("1.1.0") };
  const { installs, at, dir } = app(page);
  await installs.open();
  for (let day = 0; day < 4; day++, at.now += DAY) assert.equal(await installs.look(), false);
  assert.deepEqual(files(dir), [], "without a yes nothing is fetched");
  await installs.setAuto(true);
  assert.equal(await installs.look(), true);
  const taken = await installs.take(() => true);
  assert.equal(readFileSync(/** @type {string} */ (taken), "utf8"), "installer of 1.1.0");

  // The old version starts again: it failed, and isn't tried by itself again.
  const again = app(page, dir);
  assert.equal(await again.installs.open(), true);
  again.at.now = at.now + DAY;
  assert.equal(await again.installs.look(), false);
  assert.equal(await again.installs.take(() => false), null);
  // The person can ask for it, and the next one comes by itself.
  assert.equal(await again.installs.look("1.1.0"), true);

  const after = app({ "1.1.0": offered("1.1.0") }, dir, "1.1.0");
  assert.equal(await after.installs.open(), false);
  assert.equal(after.installs.kept.ready, null);
  assert.deepEqual(files(dir), [], "nothing is left once it runs");
});

test("asked for in the menu, that version comes without the wait", async () => {
  const page = { "1.2.0": offered("1.2.0"), "1.1.0": offered("1.1.0") };
  const { installs } = app(page);
  await installs.open();
  assert.equal(await installs.look("1.2.0"), true);
  assert.equal(installs.kept.ready?.version, "1.2.0");
  // The one that was named, also where a newer one came since; and none for one taken back.
  const other = app({ "1.1.0": page["1.1.0"] });
  await other.installs.open();
  await other.installs.look();
  const since = app(page, other.dir);
  await since.installs.open();
  await since.installs.look("1.1.0");
  assert.equal(since.installs.kept.ready?.version, "1.1.0");
  const gone = app({ "1.2.0": page["1.2.0"] }, other.dir);
  await gone.installs.open();
  assert.equal(await gone.installs.look("1.1.0"), false);
});

test("asked for while the app looks by itself, it comes after that", async () => {
  const { installs } = app({ "1.1.0": offered("1.1.0") });
  await installs.open();
  const byItself = installs.look();
  const askedFor = installs.look("1.1.0");
  assert.equal(await installs.look(), false, "one that nobody asked for doesn't wait");
  assert.deepEqual([await byItself, await askedFor], [false, true]);
  assert.equal(installs.kept.ready?.version, "1.1.0");
});

test("the one that is ready is installed at the person's word, though a newer one is on its way", async () => {
  const page = { "1.1.0": offered("1.1.0") };
  const before = app(page);
  await before.installs.open();
  await before.installs.look("1.1.0");
  const { installs, dir } = app({ "1.2.0": offered("1.2.0"), ...page }, before.dir);
  await installs.open();
  const { get } = installs.io;
  let begun = () => {};
  const coming = new Promise((resolve) => (begun = () => resolve(null)));
  // The newer one's first bytes come, and then nothing for hours.
  installs.io.get = async (version, file, take, ended) => {
    if (version !== "1.2.0" || file !== "app.exe") return get(version, file, take, ended);
    take(Buffer.from("inst"));
    begun();
    return new Promise((_, reject) => ended.addEventListener("abort", () => reject(new Error("ended"))));
  };
  const slow = installs.look("1.2.0").catch(() => "ended");
  await coming;
  assert.equal(await installs.take(() => true), null, "by itself it waits");
  const taken = await installs.take(() => false, 1000, () => true, true);
  assert.equal(readFileSync(/** @type {string} */ (taken), "utf8"), "installer of 1.1.0");
  assert.equal(await slow, "ended");
  assert.deepEqual(files(dir), ["1.1.0-app.exe"]);
});

test("asked for while another version is on its way, it doesn't wait for that one", { timeout: 10_000 }, async () => {
  const { installs } = app({ "1.2.0": offered("1.2.0") });
  await installs.open();
  await installs.look();
  installs.io.newest = async () => "1.3.0";
  const page = { "1.3.0": offered("1.3.0"), "1.2.0": offered("1.2.0") };
  let begun = () => {};
  const coming = new Promise((resolve) => (begun = () => resolve(null)));
  installs.io.get = async (version, file, take, ended) => {
    if (version === "1.3.0" && file === "app.exe") {
      begun();
      return new Promise((_, reject) => ended.addEventListener("abort", () => reject(new Error("ended"))));
    }
    take(Buffer.from(page[/** @type {keyof typeof page} */ (version)][file]));
    return 200;
  };
  const slow = installs.look("1.3.0").catch(() => "ended");
  await coming;
  assert.equal(await installs.look("1.2.0"), true);
  assert.equal(await slow, "ended");
  assert.equal(installs.kept.ready?.version, "1.2.0");
});

test("without room for it, it isn't fetched, and that is said", async () => {
  const { installs, dir } = app({ "1.1.0": offered("1.1.0") });
  installs.io.room = async (folder) => folder;
  await installs.open();
  assert.equal(await installs.look(), false, "to look takes none");
  await assert.rejects(installs.look("1.1.0"), (error) => error instanceof NoRoom && error.folder === dir);
  assert.deepEqual(files(dir), []);
  installs.io.room = async () => null;
  assert.equal(await installs.look("1.1.0"), true);
});

test("nothing but what was signed for that version is taken", async () => {
  const good = offered("1.1.0");
  /** @type {Record<string, Record<string, string>>} */
  const bad = {
    "another key": offered("1.1.0", undefined, "", "stranger"),
    "no signature": { ...good, "SHA256SUMS.sig": "" },
    "another file": { ...good, "app.exe": "installer of 1.1.1" },
    "a file cut off": { ...good, "app.exe": "installer" },
    "another RELEASE": { ...good, RELEASE: `${good.RELEASE}urgent yes\n` },
    "another list": { ...good, SHA256SUMS: `${good.SHA256SUMS}\n` },
    "an older release under a newer number": offered("0.9.0"),
  };
  for (const [what, files_] of Object.entries(bad)) {
    const { installs, dir } = app({ "1.1.0": files_ });
    await installs.open();
    assert.equal(await installs.look("1.1.0").catch(() => false), false, what);
    assert.equal(await installs.take(() => false), null, what);
    assert.deepEqual(files(dir), [], what);
  }
});

test("what is ready isn't put in place once taken back, changed here, or without an answer", async () => {
  const page = /** @type {Record<string, Record<string, string>>} */ ({ "1.1.0": offered("1.1.0") });
  const { installs, at, dir } = app(page);
  await installs.open();
  await installs.look("1.1.0");
  at.status = 503;
  assert.equal(await installs.take(() => false), null);
  at.status = 0;
  assert.ok(installs.kept.ready, "it waits for an answer");
  writeFileSync(path.join(dir, files(dir)[0]), "something else");
  assert.equal(await installs.take(() => false), null);
  assert.equal(installs.kept.ready, null);
  await installs.look("1.1.0");
  delete page["1.1.0"];
  assert.equal(await installs.take(() => false), null);
  assert.equal(installs.kept.trying, null);
});

test("kept notes that can't be read are left out", async () => {
  const dir = folder();
  writeFileSync(path.join(dir, "updates.json"), JSON.stringify({ auto: "yes", waiting: [{ version: "9.9.9", sums: "x", waited: 1e12 }], ready: { version: "9.9.9", file: "../x" }, known: { number: 3, hashes: [] }, hides: { version: "1.1.0" }, ran: { version: 1 }, missing: {} }));
  const { installs } = app({}, dir);
  await installs.open();
  assert.deepEqual(installs.kept, { auto: null, waiting: [], ready: null, trying: null, hidden: false, failed: null, asked: null, offered: null, late: null, known: null, hides: null, ran: { version: "1.0.0", sums: null }, missing: null });
});

const now = { failed: null, asks: false };

test("log_that_forks_is_refused: a version that hides another is never fetched, and is told of once", async () => {
  const page = /** @type {Record<string, any>} */ ({ "1.1.0": offered("1.1.0") });
  const { installs, dir } = app(page);
  await installs.open();
  await installs.look();
  await installs.answered("asked", "1.1.0");
  const { known } = installs.kept;
  const other = offered("1.1.0", "another installer");
  const bad = {
    "other files under the same version": ["1.1.0", other],
    "one that goes on from those": ["1.2.0", offered("1.2.0", undefined, "", "release", listAfter(other))],
    "one that leaves it out": ["1.3.0", offered("1.3.0", undefined, "", "release", NO_RELEASES)],
  };
  for (const [what, [version, its]] of Object.entries(bad)) {
    for (const one of Object.keys(page)) delete page[one];
    page[/** @type {string} */ (version)] = its;
    assert.equal(await installs.look(/** @type {string} */ (version)), false, what);
    assert.deepEqual([installs.kept.waiting, files(dir), installs.kept.known], [[], [], known], what);
    assert.deepEqual(toSay(installs.kept, now), { what: "hides", version }, what);
    await installs.told("hides");
    await installs.look();
    assert.equal(toSay(installs.kept, now), null, what);
  }
  // Without an answer it is still so, and with the true one not.
  const { kept } = installs;
  page["1.3.0"] = undefined;
  installs.io.get = async () => 503;
  await installs.look();
  assert.ok(kept.hides);
  const genuine = app({ "1.2.0": offered("1.2.0") }, dir);
  await genuine.installs.open();
  assert.equal(await genuine.installs.look("1.2.0"), true);
  assert.deepEqual([genuine.installs.kept.hides, genuine.installs.kept.known?.number], [null, 2]);
});

test("log_cut_short_is_refused: nor is one without the list, which every version has", async () => {
  const { RELEASES: list, ...its } = offered("1.1.0");
  const sums = its.SHA256SUMS.replace(/.*  RELEASES\n/, "");
  for (const one of [its, { ...its, SHA256SUMS: sums, "SHA256SUMS.sig": signing.sign(sums) }, { ...its, RELEASES: `${list}x` }]) {
    const { installs } = app({ "1.1.0": one });
    await installs.open();
    assert.equal(await installs.look("1.1.0").catch(() => false), false);
  }
});

test("release_missing_from_the_public_log_warns: after a week, once", async () => {
  const genuine = { "1.2.0": offered("1.2.0") };
  const one = offered("1.1.0", "made for one");
  /** @type {[string, Record<string, any>, Record<string, any>, number | null][]} */
  const table = [
    ["it is there", { "1.1.0": offered("1.1.0") }, genuine, null],
    ["it was made for this computer alone", { "1.1.0": one }, genuine, 7],
    ["no answer", { "1.1.0": one }, { "1.2.0": {} }, null],
  ];
  for (const [what, first, later, expected] of table) {
    const before = app(first);
    await before.installs.open();
    await before.installs.look("1.1.0");
    assert.ok(await before.installs.take(() => false));
    const { installs, at } = app(later, before.dir, "1.1.0");
    await installs.open();
    await installs.setAuto(true);
    assert.equal(installs.kept.ran?.sums, before.installs.kept.ready?.sums);
    let told = null;
    for (let day = 0; day < 10; day++, at.now += DAY) {
      await installs.look();
      if (installs.kept.hides) await installs.told("hides");
      if (toSay(installs.kept, now)?.what !== "missing") continue;
      assert.equal(told, null, what);
      told = day;
      await installs.told("missing");
    }
    assert.equal(told, expected, what);
  }
});

test("a version goes on waiting though many came since, as after a long time off", async () => {
  const page = /** @type {Record<string, any>} */ ({ "1.1.0": offered("1.1.0") });
  const { installs } = app(page);
  await installs.open();
  await installs.look();
  let last = page["1.1.0"];
  for (let n = 2; n < 40; n++) last = papers(`1.${n}.0`, undefined, "", listAfter(last));
  const all = { "1.40.0": offered("1.40.0", undefined, "", "release", listAfter(last)), ...page };
  installs.io.newest = async () => "1.40.0";
  Object.assign(page, all);
  for (let day = 0; day < 3; day++) {
    await installs.look();
    assert.deepEqual([installs.kept.waiting.map((one) => one.version), installs.kept.hides, installs.kept.known?.number], [["1.40.0", "1.1.0"], null, 40]);
  }
});

test("installed by hand, the app begins anew with what it knows of the releases", async () => {
  const alone = app({ "1.1.0": offered("1.1.0", "made for one") });
  await alone.installs.open();
  await alone.installs.look();
  const page = { "1.2.0": offered("1.2.0") };
  const shut = app(page, alone.dir);
  await shut.installs.open();
  assert.equal(await shut.installs.look("1.2.0"), false);
  const { installs } = app({ "1.3.0": offered("1.3.0") }, alone.dir, "1.2.0");
  await installs.open();
  assert.deepEqual([installs.kept.known, installs.kept.hides], [null, null]);
  assert.equal(await installs.look("1.3.0"), true);
});

test("one_signature_is_not_enough, where two are needed", async () => {
  const its = offered("1.1.0");
  const second = (/** @type {string} */ key) => ({ ...its, "SHA256SUMS.sig2": signing.sign(its.SHA256SUMS, key) });
  for (const [one, taken] of /** @type {[any, boolean][]} */ ([[its, false], [second("second"), true], [second("stranger"), false], [second("release"), false]])) {
    const { installs } = app({ "1.1.0": one });
    installs.io.signers = async () => signing.both;
    await installs.open();
    assert.equal(await installs.look("1.1.0").catch(() => false), taken);
  }
});

test("a folder that can't be written to never keeps the app from opening, and is emptied first", async () => {
  const page = { "1.1.0": offered("1.1.0") };
  const { installs, dir } = app(page);
  await installs.open();
  await installs.look("1.1.0");
  assert.ok(await installs.take(() => false));
  // Nothing can be written there any more, as on a full disk.
  mkdirSync(path.join(dir, "updates.json.tmp"));
  writeFileSync(path.join(dir, "updates.json.tmp", "x"), "");
  const cleared = app(page, dir).installs;
  assert.equal(await cleared.open(), true);
  assert.deepEqual(files(dir), []);
  // Still nothing: what was tried is known, and can't be kept.
  const file = path.join(folder(), "file");
  writeFileSync(file, "");
  await cleared.look("1.1.0");
  assert.ok(await cleared.take(() => false));
  const full = app(page, dir).installs;
  full.io.dir = path.join(file, "updates");
  assert.equal(await full.open(), true);
  assert.equal(full.kept.ready, null);
  // Nor where the folder is no folder.
  const none = app(page, path.join(file, "updates")).installs;
  assert.equal(await none.open(), false);
  await assert.rejects(none.look("1.1.0"));
  assert.equal(await none.take(() => false), null);
});

test("nothing is put in place once the app is looked at meanwhile", async () => {
  const { installs, dir } = app({ "1.1.0": offered("1.1.0") });
  await installs.open();
  await installs.look("1.1.0");
  assert.equal(await installs.take(() => true, 1000, () => false), null);
  assert.equal(JSON.parse(readFileSync(path.join(dir, "updates.json"), "utf8")).trying, null);
  assert.ok(await installs.take(() => true, 1000, () => true), "later it is");
});

test("opened by the person while it is put in place, the app comes back with its window", async () => {
  const page = { "1.1.0": offered("1.1.0") };
  const { installs, dir } = app(page);
  await installs.open();
  await installs.look("1.1.0");
  const kept = () => JSON.parse(readFileSync(path.join(dir, "updates.json"), "utf8"));
  // While the page is asked whether it is still offered.
  let hidden = true;
  const { get } = installs.io;
  installs.io.get = async (...asked) => ((hidden = false), get(...asked));
  assert.ok(await installs.take(() => hidden));
  assert.deepEqual([kept().trying, kept().hidden], ["1.1.0", false]);
  // And after that.
  assert.ok(await installs.take(() => true));
  assert.equal(kept().hidden, true);
  await installs.opened();
  assert.deepEqual([kept().trying, kept().hidden], ["1.1.0", false]);
});

test("each thing about a version is said once", async () => {
  const { installs, at } = app({ "1.2.0": offered("1.2.0"), "1.1.0": offered("1.1.0") });
  await installs.open();
  assert.equal(toSay(installs.kept, now), null);
  await installs.look();
  assert.deepEqual(toSay(installs.kept, now), { what: "choose", version: "1.2.0" });
  await installs.answered("asked", "1.2.0");
  assert.equal(toSay(installs.kept, now), null, "later is with the next version");
  installs.kept.asked = "1.1.0";
  assert.equal(toSay(installs.kept, now)?.what, "choose");
  await installs.setAuto(false);
  assert.deepEqual(toSay(installs.kept, now), { what: "tell", version: "1.2.0" });
  await installs.setAuto(true);
  for (let day = 0; day < 4; day++, at.now += DAY) await installs.look();
  assert.equal(toSay(installs.kept, now), null, "it installs itself");
  assert.deepEqual(toSay(installs.kept, { ...now, asks: true }), { what: "ready", version: "1.2.0" });
  await installs.answered("offered", "1.2.0");
  assert.equal(toSay(installs.kept, { ...now, asks: true }), null);
  assert.deepEqual(toSay(installs.kept, { failed: "1.2.0", asks: true }), { what: "failed", version: "1.2.0" });
});

test("the room is looked at, and the app starts again as it was started", async () => {
  const dir = folder();
  assert.equal(await withoutRoom([dir], 1), null);
  assert.equal(await withoutRoom([dir], 1e18), dir);
  assert.equal(await withoutRoom([path.join(dir, "none")], 1e18), null);
  assert.deepEqual(argsAgain(["/x/moose", "--no-sandbox", "--updated", "moose://a.example/invite#x", "--hidden"]), ["--no-sandbox", "--hidden", "--updated"]);
});

test("an AppImage is replaced whole, or stays", async () => {
  const dir = folder();
  const [from, to] = [path.join(dir, "new"), path.join(dir, "Moose.AppImage")];
  writeFileSync(from, "new");
  writeFileSync(to, "old", { mode: 0o755 });
  await assert.rejects(replaceAppImage(path.join(dir, "none"), to));
  assert.equal(readFileSync(to, "utf8"), "old");
  await replaceAppImage(from, to);
  assert.equal(readFileSync(to, "utf8"), "new");
  assert.equal(statSync(to).mode & 0o777, 0o755);
  assert.deepEqual(readdirSync(dir).sort(), ["Moose.AppImage", "new"]);
  // A call began while it was copied: asked once all of it is there, and nothing changes.
  writeFileSync(from, "newer");
  let copied = "";
  const may = async () => ((copied = readFileSync(`${to}.new`, "utf8")), false);
  assert.equal(await replaceAppImage(from, to, may), false);
  assert.deepEqual([copied, readFileSync(to, "utf8"), readdirSync(dir).sort()], ["newer", "new", ["Moose.AppImage", "new"]]);
});

test("a version that was put off is still ready, and isn't taken for one that failed", async () => {
  const page = { "1.1.0": offered("1.1.0") };
  const { installs, dir } = app(page);
  await installs.open();
  await installs.look("1.1.0");
  assert.ok(await installs.take(() => false));
  await installs.putOff();
  const next = app(page, dir).installs;
  assert.equal(await next.open(), false);
  assert.equal(next.kept.ready?.version, "1.1.0");
  assert.ok(await next.take(() => false));
});

test("how often a version came to nothing at the app's start is kept with it, and begins anew with the next", async () => {
  const page = /** @type {Record<string, any>} */ ({ "1.1.0": offered("1.1.0") });
  const { installs, dir } = app(page);
  await installs.open();
  await installs.setAuto(true);
  await installs.look("1.1.0");
  await installs.answered("offered", "1.1.0");
  const late = async (/** @type {Installs} */ one) => {
    assert.ok(await one.take(() => false));
    await one.putOff(true);
  };
  await late(installs);
  assert.deepEqual([triedOften(installs.kept), toSay(installs.kept, now)], [false, null]);
  const next = app(page, dir).installs;
  await next.open();
  // Given up for another reason, it counts for nothing.
  assert.ok(await next.take(() => false));
  await next.putOff();
  assert.deepEqual([next.kept.late, triedOften(next.kept)], [{ version: "1.1.0", times: 1 }, false]);
  await late(next);
  assert.deepEqual([triedOften(next.kept), toSay(next.kept, now)], [true, { what: "ready", version: "1.1.0" }]);
  await next.answered("offered", "1.1.0");
  assert.deepEqual([triedOften(next.kept), toSay(next.kept, now)], [true, null]);

  delete page["1.1.0"];
  page["1.2.0"] = offered("1.2.0");
  await next.look("1.2.0");
  assert.equal(next.kept.ready?.version, "1.2.0");
  assert.equal(triedOften(next.kept), false);
  await late(next);
  assert.deepEqual(next.kept.late, { version: "1.2.0", times: 1 });
});

test("an AppImage's try that was cut short says nothing about the version, and isn't made at every start", async () => {
  const page = /** @type {Record<string, any>} */ ({ "1.1.0": offered("1.1.0") });
  const { installs, dir } = app(page);
  const own = path.join(folder(), "Moose.AppImage");
  writeFileSync(own, "the old one");
  await installs.open(own);
  await installs.setAuto(true);
  await installs.look("1.1.0");
  await installs.answered("offered", "1.1.0");
  /// The computer goes off as it is tried, or the disk takes no word that it was given up.
  const cut = async (/** @type {Installs} */ one) => {
    assert.ok(await one.take(() => false));
    const next = app(page, dir).installs;
    assert.equal(await next.open(own), false);
    assert.equal(await next.placed(own), false);
    assert.deepEqual([next.kept.trying, next.kept.failed, next.kept.ready?.version, files(dir)], [null, null, "1.1.0", ["1.1.0-app.exe"]]);
    assert.deepEqual(JSON.parse(readFileSync(path.join(dir, "updates.json"), "utf8")), next.kept);
    return next;
  };
  const says = (/** @type {Installs} */ one) => [one.kept.late?.times, triedOften(one.kept), cutAgain(one.kept), toSay(one.kept, { failed: null, asks: false })?.what];
  const once = await cut(installs);
  assert.deepEqual(says(once), [1, false, false, undefined]);
  const twice = await cut(once);
  assert.deepEqual(says(twice), [2, true, false, "ready"]);
  await twice.answered("offered", "1.1.0");
  const again = await cut(twice);
  assert.deepEqual(says(again), [3, true, true, undefined], "asked once");

  // One that did show that it doesn't start has failed.
  assert.ok(await again.take(() => false));
  await again.failed();
  assert.deepEqual([again.kept.failed, again.kept.ready], ["1.1.0", null]);
});

test("a file that was cut in the folder too is fetched anew, never put in place", async () => {
  const page = { "1.1.0": offered("1.1.0") };
  const { installs, dir } = app(page);
  const own = path.join(folder(), "Moose.AppImage");
  writeFileSync(own, "the old one");
  await installs.open(own);
  await installs.look("1.1.0");
  const file = /** @type {string} */ (await installs.take(() => false));
  writeFileSync(file, "install");
  const next = app(page, dir).installs;
  await next.open(own);
  assert.equal(next.kept.ready?.version, "1.1.0");
  assert.equal(await next.take(() => false), null);
  assert.deepEqual([next.kept.ready, next.kept.trying, files(dir)], [null, null, []]);
  assert.equal(await next.look("1.1.0"), true);
  assert.equal(readFileSync(path.join(dir, "1.1.0-app.exe"), "utf8"), "installer of 1.1.0");
});

test("the new AppImage in its place is no try that was cut short, nor is anything on Windows", async () => {
  const page = { "1.1.0": offered("1.1.0") };
  for (const own of [path.join(folder(), "Moose.AppImage"), undefined]) {
    const { installs, dir } = app(page);
    await installs.open(own);
    await installs.look("1.1.0");
    assert.ok(await installs.take(() => false));
    if (own) writeFileSync(own, "installer of 1.1.0");
    const next = app(page, dir).installs;
    assert.equal(await next.open(own), true);
    assert.deepEqual([next.kept.failed, next.kept.ready, next.kept.late], ["1.1.0", null, null]);
    if (own) assert.equal(await next.placed(own), true);
  }
});

test("a look while a version is tried leaves the folder it is tried in, and the next start takes away what is left", async () => {
  const page = { "1.1.0": offered("1.1.0") };
  const { installs, dir } = app(page);
  await installs.open();
  await installs.look("1.1.0");
  mkdirSync(path.join(dir, "try-x"));
  await installs.look();
  assert.ok(readdirSync(dir).includes("try-x"));
  await app(page, dir).installs.open();
  assert.ok(!readdirSync(dir).includes("try-x"));
});

test("only the app people install for themselves updates itself", () => {
  const image = { platform: "linux", arch: "x64", appImage: "/home/a/Moose.AppImage", appDir: "/tmp/.mount_a", resources: "/tmp/.mount_a/resources" };
  assert.equal(ownFile(image), "moose-linux-x64.AppImage");
  assert.equal(ownFile({ ...image, resources: "/opt/Moose/resources" }), null, "the .deb, started from another AppImage");
  assert.equal(ownFile({ ...image, arch: "arm64" }), null);
  assert.equal(ownFile({ platform: "win32", arch: "x64", resources: "C:\\x" }), "moose-windows-x64.exe");
  assert.equal(ownFile({ platform: "darwin", arch: "x64", resources: "/x" }), null);
});
