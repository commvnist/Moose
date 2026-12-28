// What a database lives through, from a damage on: it is mended, opened, written
// on, and opened again, twice. Whatever the damage was, nothing that came after
// the first mending may ever go with another. mend-lives.txt has drawn ones,
// which the Android app is tested on too; MEND_ALL draws many more.

import { after, test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { mendDatabases, tellMended, toldOf } from "../src/mend.js";
import { linesOf, made, opened, parted, TABLE } from "./leveldb.js";

const BLOCK = 32_768;
const NAME = "https_chat.example_0.indexeddb.leveldb";
const ORIGIN = "https://chat.example";
const homes = /** @type {string[]} */ ([]);
after(() => homes.forEach((home) => rmSync(home, { recursive: true, force: true })));

/** @typedef {{ name: string, stored: string, damage: string, list: string, listDamage: string, writes: (logs: Buffer[]) => string, edits: string, writesOn: (logs: Buffer[]) => string, editsOn: string }} Life */

const join = (/** @type {string[]} */ ...steps) => steps.filter(Boolean).join("; ");

/** Whether `one` is what `all` begins with. */
const begins = (/** @type {Buffer[]} */ one, /** @type {Buffer[]} */ all) => one.length <= all.length && one.every((each, n) => each.equals(all[n]));

/** In front of what a session writes: it begins a new log. */
const NEW = "new; ";

/** Lives `life`, and answers with what came of it as a line of the file has it. */
async function live(/** @type {Life} */ life) {
  const home = mkdtempSync(path.join(tmpdir(), "moose-lives-"));
  const folder = path.join(home, "IndexedDB", NAME);
  mkdirSync(folder, { recursive: true });
  const fileOf = (/** @type {number} */ n) => path.join(folder, `${String(7 + n).padStart(6, "0")}.log`);
  const listFile = path.join(folder, "MANIFEST-000001");
  const [stores, damages] = [parted(life.stored), parted(life.damage)];
  const damagedLogs = stores.map((stored, n) => made(join(stored, damages[n])));
  let logs = damagedLogs.length;
  const damagedList = made(join(life.list, life.listDamage));
  for (const [file, bytes] of Object.entries({ CURRENT: "MANIFEST-000001\n", "000005.ldb": TABLE, LOCK: "" })) writeFileSync(path.join(folder, file), bytes);
  for (const [n, log] of damagedLogs.entries()) writeFileSync(fileOf(n), log);
  writeFileSync(listFile, damagedList);
  const start = async () => {
    const came = (await mendDatabases(home, { say: () => {}, opened: async () => false })).get(NAME);
    assert.ok(came && "mended" in came);
    const { back } = await toldOf(home, ORIGIN);
    await tellMended(home, ORIGIN, "told", { back });
    return { is: `${came.mended} ${came.whole ? "whole" : "left"}${back ? " back" : ""}`, whole: came.whole, back: !!back, logs: Array.from({ length: logs }, (_, n) => readFileSync(fileOf(n))), list: readFileSync(listFile) };
  };
  const reads = (/** @type {Buffer} */ bytes, /** @type {string} */ why) => {
    const { all, damaged } = opened(bytes);
    assert.ok(!damaged, why);
    return all;
  };
  const readsAll = (/** @type {Buffer[]} */ all, /** @type {string} */ why) => all.flatMap((log) => reads(log, why));
  const first = await start();
  const digest = createHash("sha256").update(Buffer.concat(damagedLogs)).update(damagedList).digest("hex").slice(0, 16);
  const line = (/** @type {string} */ writes, /** @type {string} */ on) =>
    [life.name, life.stored, life.damage, life.list, life.listDamage, writes, life.edits, on, life.editsOn, digest, first.is, first.logs.map(({ length }) => length).join(" // "), first.list.length].join(" | ");
  if (!first.whole) {
    assert.ok(first.logs.every((log, n) => log.equals(damagedLogs[n])) && first.list.equals(damagedList), "left as it was");
    assert.ok(opened(damagedList).damaged || life.listDamage, "only a damaged list is left");
    rmSync(home, { recursive: true, force: true });
    return line("", "");
  }
  // What is kept is what was stored, up to somewhere, and what isn't is said.
  // An end of the list is none of it yet.
  const isCutOff = (/** @type {string} */ damage) => damage.startsWith("cut") && !damage.includes("writes");
  // Nor is a write cut off, whether the next log was begun after it or not.
  const stored = stores.flatMap((how, n) => opened(made(how)).all.slice(0, isCutOff(damages[n]) ? -1 : undefined));
  const edits = opened(made(life.list)).all;
  const kept = readsAll(first.logs, "the logs after the mending");
  assert.ok(begins(kept, stored), "nothing but what was stored");
  assert.ok(kept.length === stored.length || first.back, "what went is said");
  if (damages.every((damage) => !damage || isCutOff(damage))) assert.ok(!first.back, "only the write cut off");
  if (life.damage.includes("fails")) assert.ok(first.back, "what was written behind a failed write goes, and that is said");
  // Where the next log goes on, nothing was where the one before has zeros.
  if (damages.slice(0, -1).every((damage) => !damage || /^zeros \d+$/.test(damage)) && !damages.at(-1)) assert.ok(stores.length < 2 || (kept.length === stored.length && !first.back), "all is there");
  const keptEdits = reads(first.list, "the list after the mending");
  assert.ok(keptEdits.length > 0 && begins(keptEdits, edits) && keptEdits.length >= edits.length - 1, "the list but for its end");

  // Each start finds all of before, whatever was written on.
  const all = [...kept];
  const allEdits = [...keptEdits];
  let last = first;
  const again = async (/** @type {string} */ why, /** @type {string} */ writes = "", /** @type {string} */ more = "") => {
    if (writes.startsWith(NEW)) logs += 1;
    const on = last.logs[logs - 1] ?? Buffer.alloc(0);
    writes = writes.replace(NEW, "");
    const [log, list] = [writes ? made(writes, on) : on, more ? made(more, last.list) : last.list];
    const before = [...last.logs.slice(0, logs - 1), log];
    writeFileSync(fileOf(logs - 1), log);
    writeFileSync(listFile, list);
    // Those of a session that was ended in a write, but that one.
    const whole = (/** @type {string} */ steps, /** @type {Buffer} */ on) => (steps ? opened(made(steps.split(";")[0], on)).all.slice(opened(on).all.length) : []);
    const [now, nowEdits] = [whole(writes, on), whole(more, last.list)];
    all.push(...(writes.includes("cut") ? now.slice(0, -1) : now));
    allEdits.push(...(more.includes("cut") ? nowEdits.slice(0, -1) : nowEdits));
    const isCut = [writes, more].filter((steps) => steps.includes("cut")).length;
    const next = await start();
    assert.ok(next.whole && !next.back, `${why}: ${next.is}`);
    if (!isCut) assert.ok(next.logs.every((log, n) => log.equals(before[n])) && next.list.equals(list), `${why}: nothing is cut`);
    const [found, foundEdits] = [readsAll(next.logs, why), reads(next.list, why)];
    assert.ok(found.length === all.length && begins(all, found), `${why}: ${found.length} writes of ${all.length}`);
    assert.ok(foundEdits.length === allEdits.length && begins(allEdits, foundEdits), `${why}: ${foundEdits.length} of the list's ${allEdits.length}`);
    last = next;
  };
  await again("started again at once");
  const writes = life.writes(last.logs);
  await again("after a session", writes, life.edits);
  const on = life.writesOn(last.logs);
  await again("after another", on, life.editsOn);
  await again("and once more");
  rmSync(home, { recursive: true, force: true });
  return line(writes, on);
}

/** Before that they have one log each, and a writer that ends with its failed write. */
const FIRST_DRAWN = 240;

/** The `n`th life there is. */
function drawn(/** @type {number} */ n) {
  let x = 1 + n * 7_919;
  const any = (/** @type {number} */ below) => (x = (x * 48_271) % 2_147_483_647) % below;
  for (let i = 0; i < 9; i++) any(2);
  /** Writes as a session makes them, from `number` on. */
  const session = (/** @type {number} */ number, /** @type {number} */ most) =>
    "writes " + Array.from({ length: 1 + any(most) }, () => {
      const count = 1 + any(4);
      return `${(number += count) - count}:${count}:${13 + any([60, 900, 9_000, 60_000][any(4)])}`;
    }).join(" ");
  const nextOf = (/** @type {Buffer[]} */ ...logs) => {
    const write = logs.flatMap((log) => opened(log).all).at(-1);
    // The tables say how far it was.
    return write ? Number(write.readBigUInt64LE(0)) + write.readUInt32LE(8) : 1_000;
  };
  let stored = session(1, 6);
  const whole = made(stored);
  const lastOf = (/** @type {string} */ how) => made(how.slice(0, how.lastIndexOf(" "))).length;
  const list = `list${Array.from({ length: any(4) }, () => ` ${20 + any(100)}`).join("")}`;
  const wholeList = made(list);
  // From there on every other has several logs, or a writer that went on.
  const isMore = n >= FIRST_DRAWN && n % 2 === 1;
  const kind = isMore ? any(12) : n % 12;
  let [name, damage] = ["nothing", ""];
  const end = whole.length;
  // Anywhere in the last write, or in any.
  const inLast = () => { const from = stored.includes(" ", 7) ? lastOf(stored) : 0; return from + 1 + any(end - from - 1); };
  if (kind === 1) [name, damage] = ["cut off", `cut ${inLast()}`];
  if (kind === 2) {
    const at = inLast();
    const log = made(`cut ${at}`, whole);
    [name, damage] = ["a failed write, and more behind it", `cut ${at}; ${session(nextOf(log), 4)}`];
  }
  if (kind === 3) [name, damage] = ["a few zeros at the end", `zeros ${1 + any(6)}`];
  if (kind === 4) [name, damage] = ["zeros at the end", `zeros ${7 + any(any(2) ? 3_000 : 80_000)}`];
  if (kind === 5) [name, damage] = ["zeros from within to the end", `fill ${any(end)} ${end} 0`];
  if (kind === 6 || kind === 7) {
    // A last write that leaves less than a head's room in its block.
    const room = 1 + any(6);
    const left = BLOCK - (end % BLOCK);
    const size = left - 7 - room;
    if (size > 12) {
      stored += ` ${nextOf(whole)}:1:${size}`;
      const zeros = kind === 6 ? 1 + any(room) : room + 1 + any(9_000);
      [name, damage] = [kind === 6 ? "a block filled up, or a part of that" : "zeros behind a block that is filled up", `zeros ${zeros}`];
    } else [name, damage] = ["a zero at the end", "zeros 1"];
  }
  const from = any(end);
  if (kind === 8) [name, damage] = ["zeros", `fill ${from} ${Math.min(end, from + 1 + any(40_000))} 0`];
  if (kind === 9) [name, damage] = ["foreign bytes", `foreign ${from} ${Math.min(end, from + 1 + any(9_000))} ${1 + any(1_000)}`];
  if (kind === 10) [name, damage] = ["a bit", `turn ${from} ${any(8)}`];
  if (isMore && any(3) === 0) {
    const size = 40 + any([60, 9_000, 60_000][any(3)]);
    const number = nextOf(whole);
    [name, damage] = ["a writer that goes on behind its failed write", `fails ${number}:1:${size} ${1 + any(size - 1)}; ${session(number + 1, 4)}`];
  } else if (isMore) {
    // One or two more behind it.
    const [stores, damages] = [[stored], [damage]];
    name += ", with more logs";
    for (let more = 1 + any(2); more > 0; more--) {
      const [was, its] = [stores[stores.length - 1], damages[damages.length - 1]];
      const next = nextOf(made(its.startsWith("cut") && !its.includes("writes") ? join(was, its) : was));
      stores.push(session(next, 4));
      damages.push(any(2) ? `zeros ${7 + any(9_000)}` : "");
    }
    if (any(2)) damages[damages.length - 1] = "";
    [stored, damage] = [stores.join(" // "), damages.join(" // ")];
  }
  // The list has an own damage: often none, so that the log's goes on.
  const inList = any(4) ? 0 : 1 + any(4);
  const endOf = wholeList.length;
  const begin = list.includes(" ") ? lastOf(list) : endOf;
  const listDamage = kind === 11 || inList ? [begin < endOf ? `cut ${begin + 1 + any(endOf - begin - 1)}` : "zeros 5", `zeros ${1 + any(6)}`, `zeros ${7 + any(40_000)}`, `fill ${begin + any(endOf - begin || 1)} ${endOf} 0`, `turn ${any(endOf)} ${any(8)}`][kind === 11 ? any(5) : inList - 1] : "";
  const cut = (/** @type {string} */ how, /** @type {Buffer} */ on) => {
    const [before, all] = [made(how.slice(0, how.lastIndexOf(" ")), on).length, made(how, on).length];
    return how.split(" ").length > 2 && any(3) === 0 ? `${how}; cut ${before + 8 + any(all - before - 8)}` : how;
  };
  const isNew = () => n >= FIRST_DRAWN && any(3) === 0;
  const edits = () => `edits ${Array.from({ length: 1 + any(3) }, () => 20 + any(100)).join(" ")}`;
  return /** @type {Life} */ ({
    name, stored, damage, list, listDamage,
    writes: (logs) => (isNew() ? NEW : "") + session(nextOf(...logs), 4), edits: edits(),
    writesOn: (logs) => {
      const isIt = isNew();
      return (isIt ? NEW : "") + cut(session(nextOf(...logs), 4), isIt ? Buffer.alloc(0) : /** @type {Buffer} */ (logs.at(-1)));
    }, editsOn: edits(),
  });
}

const FILE = "mend-lives.txt";
const DRAWN = 480;
const ANEW = !!process.env.CASES_ANEW;

test("whatever the damage was, all that is written after the mending is there at each later start", { timeout: 900_000 }, async () => {
  if (ANEW) {
    const file = new URL(FILE, import.meta.url);
    const head = readFileSync(file, "utf8").split(/\r?\n/).filter((line) => line.startsWith("#"));
    const lines = [];
    for (let n = 0; n < DRAWN; n++) lines.push(await live(drawn(n)));
    writeFileSync(file, [...head, ...lines, ""].join("\n"));
    return;
  }
  const lives = linesOf(FILE);
  assert.equal(lives.length, DRAWN);
  for (const all of lives) {
    const [name, stored, damage, list, listDamage, writes, edits, on, editsOn] = all;
    const says = all.join(" | ");
    const is = await live({ name, stored, damage, list, listDamage, writes: () => writes, edits, writesOn: () => on, editsOn }).catch((error) => { throw new Error(`${says}: ${error.message}`, { cause: error }); });
    assert.equal(is, says);
  }
});

test("and for many more", { skip: !process.env.MEND_ALL, timeout: 3_000_000 }, async () => {
  for (let n = DRAWN; n < Number(process.env.MEND_ALL === "1" ? 6_000 : process.env.MEND_ALL); n++) await live(drawn(n)).catch((error) => { throw new Error(`life ${n}: ${error.message}`, { cause: error }); });
});
