// What a full disk leaves of Chromium's logs, and how it is cut: a wrong cut
// loses messages, and one too few has Chromium delete them all.

import { after, test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, chmodSync, existsSync, linkSync, mkdirSync, mkdtempSync, promises, readFileSync, readdirSync, rmSync, statSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";
import { aged, ANY, checksum, dropOld, inTurn, isHeld, isOpen, keepSpare, keptOf, mayGo, mendDatabases as mendAll, nameOf, readingOf, refused, tellMended, toldOf } from "../src/mend.js";
import { made, opened } from "./leveldb.js";

/// Every case, with real files where it has them, and not only those chosen:
/// minutes in place of seconds. The nightly run sets it.
const ALL = !!process.env.MEND_ALL;

const BLOCK = 32_768;
const homes = /** @type {string[]} */ ([]);
after(() => homes.forEach((home) => rmSync(home, { recursive: true, force: true })));

/** A log as LevelDB writes it, of writes of these sizes; and where each ends. */
const logOf = (/** @type {(number | Buffer)[]} */ ...sizes) => laid(0, ...sizes);
/// The same where the log goes on `at` bytes into it.
function laid(/** @type {number} */ at, /** @type {(number | Buffer)[]} */ ...sizes) {
  /** @type {Buffer[]} */
  const parts = [];
  /** @type {number[]} */
  const ends = [];
  const add = (/** @type {Buffer} */ b) => (parts.push(b), (at += b.length));
  sizes.forEach((size, n) => {
    const whole = typeof size === "number" ? write(n + 1, 1, size) : size;
    let left = whole.length;
    let first = true;
    do {
      let room = BLOCK - (at % BLOCK);
      if (room < 7) {
        add(Buffer.alloc(room));
        room = BLOCK;
      }
      const now = Math.min(left, room - 7);
      left -= now;
      const part = Buffer.alloc(7 + now);
      part.writeUInt16LE(now, 4);
      part[6] = first ? (left ? 2 : 1) : left ? 3 : 4;
      whole.copy(part, 7, whole.length - left - now, whole.length - left);
      part.writeUInt32LE(checksum(part.subarray(6)), 0);
      add(part);
      first = false;
    } while (left);
    ends.push(at);
  });
  return { log: Buffer.concat(parts), ends };
}

/// Up to where `log` is right, where nothing that was stored may have gone
/// behind that; else null.
async function wholeUntil(/** @type {Buffer} */ log) {
  const { until, back } = await readingOf(log);
  return back ? null : until;
}
/// The same where something may have; else null.
async function backUntil(/** @type {Buffer} */ log) {
  const { until, back } = await readingOf(log);
  return back ? until : null;
}

/// A write as LevelDB numbers it: `count` changes from `number` on.
function write(/** @type {number} */ number, /** @type {number} */ count, /** @type {number} */ size) {
  const bytes = Buffer.alloc(size, number);
  bytes.writeBigUInt64LE(BigInt(number), 0);
  bytes.writeUInt32LE(count, 8);
  // The first is one that stores something.
  if (size > 12) bytes[12] = 1;
  return bytes;
}

/// `writes` as they are laid behind `log`, which ends anywhere.
function behind(/** @type {Buffer} */ log, /** @type {Buffer[]} */ ...writes) {
  return Buffer.concat([log, laid(log.length, ...writes).log]);
}

const SIZES = [13, 100_000, 14, 32_750, 15, 40_000, 200];

/// A table: only its end is looked at.
const TABLE = Buffer.concat([Buffer.from("a table"), Buffer.from("57fb808b247547db", "hex")]);
/// The list of tables as LevelDB begins it, naming one and the log, and then
/// what changes nothing: how far it tidied up, by keys of these sizes.
const listOf = (/** @type {number[]} */ ...sizes) =>
  logOf(
    Buffer.from([1, 3, 97, 98, 99, 2, 7, 9, 0, 3, 8, 4, 0x80, 1, 7, 0, 4, 9, 1, 97, 1, 98, 6, 0, 4, 7, 0, 5, TABLE.length, 1, 97, 1, 98]),
    ...sizes.map((size) => Buffer.concat([Buffer.from([5, 1, size]), Buffer.alloc(size, 5)])),
  );

/// What comes of the only database of `profile`.
async function mendDatabases(/** @type {string} */ profile, /** @type {Omit<NonNullable<Parameters<typeof mendAll>[1]>, "anyway"> & { anyway?: boolean }} */ { anyway, ...how }) {
  const said = await mendAll(profile, { ...how, ...(anyway && { anyway: new Set([nameOf("http://localhost:1")]) }) });
  assert.ok(said.size <= 1);
  return said.get(nameOf("http://localhost:1")) ?? { mended: 0, whole: true };
}

function profile(/** @type {Buffer} */ log, name = "http_localhost_1.indexeddb") {
  const home = mkdtempSync(path.join(tmpdir(), "moose-mend-"));
  homes.push(home);
  const folder = path.join(home, "IndexedDB", `${name}.leveldb`);
  mkdirSync(path.join(home, "IndexedDB", `${name}.blob`, "1"), { recursive: true });
  mkdirSync(folder);
  writeFileSync(path.join(home, "IndexedDB", `${name}.blob`, "1", "00"), "a picture");
  writeFileSync(path.join(folder, "CURRENT"), "MANIFEST-000001\n");
  writeFileSync(path.join(folder, "MANIFEST-000001"), listOf().log);
  writeFileSync(path.join(folder, "000005.ldb"), TABLE);
  writeFileSync(path.join(folder, "LOCK"), "");
  writeFileSync(path.join(folder, "000007.log"), log);
  return { home, folder, file: path.join(folder, "000007.log"), copy: path.join(home, "Mended", `${name}.leveldb`) };
}
const MENDED = { mended: 1, whole: true };
const nobody = { say: () => {}, opened: async () => false };
const DAY = 86_400_000;
/// Two starts `days` from now, a day apart, each of which finds what is old.
async function later(/** @type {string} */ home, /** @type {number} */ days) {
  const from = Date.now() + 60_000;
  for (let day = 0; ; day += 9) {
    await dropOld(home, { now: from + Math.min(day, days) * DAY });
    if (day >= days) return;
  }
}

test("the checksum is LevelDB's own", async () => {
  // CRC-32C of "123456789" is e3069283 (RFC 3720), turned by 15 bits and moved on.
  const crc = 0xe3069283;
  assert.equal(checksum(Buffer.from("123456789")), (((crc >>> 15) | (crc << 17)) + 0xa282ead8) >>> 0);
});

test("a log cut anywhere ends after its last whole record", async () => {
  const { log, ends } = logOf(...SIZES);
  assert.equal(await wholeUntil(log), log.length);
  for (let at = 0; at <= log.length; at += at % BLOCK < 60 || at % BLOCK > BLOCK - 60 ? (ALL ? 1 : 37) : ALL ? 97 : 997) {
    const kept = await wholeUntil(log.subarray(0, at));
    const before = ends.filter((end) => end <= at).at(-1) ?? 0;
    // The zeros at a block's end may stay with it.
    assert.ok(kept === before || (kept === at && log.subarray(before, at).every((b) => b === 0) && at - before < 7), `${at}: ${kept}, not ${before}`);
  }
});

test("a bit that turned with whole records behind it isn't a full disk's work: that log is left alone", async () => {
  const { log, ends } = logOf(...SIZES);
  let left = 0;
  for (let at = 0; at < log.length; at += ALL ? 311 : 2_111) {
    const turned = Buffer.from(log);
    turned[at] ^= 1 << at % 8;
    const kept = await wholeUntil(turned);
    if (kept === null) left += 1;
    // In the zeros it says nothing.
    else assert.equal(kept, log.length, `${at} of ${log.length}`);
  }
  assert.ok(left > (ALL ? 300 : 40), String(left));
});

test("nor is any bit of the last records, which are all there", async () => {
  const { log, ends } = logOf(3_000, 200, 18, 700);
  for (let bit = ends[0] * 8; bit < log.length * 8; bit += ALL ? 1 : 7) {
    const turned = Buffer.from(log);
    turned[bit >> 3] ^= 1 << (bit & 7);
    assert.equal(await wholeUntil(turned), null, String(bit / 8));
  }
});

test("a bit that turned in a write with others behind it isn't taken for one that was cut off", async () => {
  const { log, ends } = logOf(write(1, 3, 500), write(4, 1, 40_000), write(5, 4, 20_000), write(9, 0, 12), write(9, 2, 9_000));
  for (let bit = ends[1] * 8; bit < ends[2] * 8; bit += ALL ? 37 : 1_499) {
    const turned = Buffer.from(log);
    turned[bit >> 3] ^= 1 << (bit & 7);
    assert.equal(await wholeUntil(turned), null, String(bit / 8));
  }
});

test("a stored value that holds what looks like the start of a write is none", async () => {
  const before = [write(300, 3, 500), write(303, 1, 9_000)];
  // From a real log: the end of a key and the start of its value.
  const looks = Buffer.from("04011b010d00010101030000000000003a40b3131bff15fe", "hex");
  const value = write(304, 5, 9_000);
  looks.copy(value, 20);
  const { log, ends } = logOf(...before, value, write(309, 1, 30_000), write(310, 1, 30_000), write(311, 1, 30_000));
  log.fill(0xa7, ends[1] + 4_000, ends[2] + 500);
  assert.equal(await wholeUntil(log), null);
  // Nor where only a bit of it turned, and it seems to go on past its end.
  const { log: last, ends: at } = logOf(...before, value, write(309, 1, 800));
  looks.copy(last, at[2] - 200);
  assert.equal(await wholeUntil(last), null);
  // Nor do whole ones behind what covers a record's very start.
  const { log: other } = logOf(...before, write(304, 5, 60_000), write(309, 1, 9_000), write(310, 1, 60_000));
  other.fill(0xa7, BLOCK * 2, BLOCK * 2 + 3_000);
  assert.equal(await wholeUntil(other), null);
});

test("bytes from elsewhere in a log, or from another place of its own, take it back to before them", async () => {
  const sizes = Array.from({ length: 60 }, (_, n) => write(1 + n * 3, 3, 300 + ((n * 977) % 5_000)));
  const { log, ends } = logOf(...sizes);
  assert.equal(await wholeUntil(log), log.length);
  for (let at = 0; at + 40_000 < log.length; at += ALL ? 512 : 4_608)
    for (const from of [at + 1_024, at + 3_072, at + 9_216, Math.max(0, at - 1_536), log.length - 5_000]) {
      const hit = Buffer.from(log);
      log.copy(hit, at, from, from + 4_096);
      if (hit.equals(log)) continue;
      const until = await backUntil(hit);
      assert.ok(until !== null && until <= (ends.find((end) => end > at) ?? 0), `${at} from ${from}: ${until}`);
      assert.ok(until >= (ends.findLast((end) => end <= at) ?? 0), `${at} from ${from}: ${until}`);
    }
});

test("what another person sent and lies in a write that failed is never taken for one that was stored", async () => {
  const before = [write(1, 3, 500), write(4, 1, 9_000)];
  const { log } = logOf(...before);
  // As whoever sent a picture could make it, with the number guessed.
  const planted = (/** @type {number} */ number, size = 600) => laid(0, write(number, 1, size)).log;
  const both = Buffer.concat([planted(5), planted(6)]);
  // Where the picture's bytes come to lie across the border of a block.
  const border = BLOCK - (log.length % BLOCK) - 7 - 300;
  let seen = 0;
  for (const [where, at, bytes] of /** @type {const} */ ([
    ["at the start", 12, planted(5)],
    ["in the middle", 4_000, planted(5)],
    ["the numbers after", 4_000, planted(6)],
    ["two of them", 4_000, both],
    ["two at the start", 12, both],
    ["across a block's border", border, planted(5)],
    ["two across it", border - 500, both],
    ["in the next block", BLOCK, planted(5)],
    ["at the end", 40_000 - 607, planted(5)],
    ["two at the end", 40_000 - both.length, both],
  ])) for (const cut of [1, 9, 300, 3_000]) for (const more of [[], [write(5, 1, 300)], [write(6, 1, 300), write(7, 1, 40_000)]]) {
    const failed = write(5, 1, 40_000);
    bytes.copy(failed, at);
    const all = behind(behind(log, failed).subarray(0, -cut), ...more);
    const why = `${where}, ${cut} bytes short, ${more.length} behind it`;
    const { until, back } = await readingOf(all);
    assert.equal(until, log.length, why);
    if (more.length > 0) assert.ok(back, `${why}: says nothing of what was stored behind it`);
    const { home, file } = profile(all);
    await mendDatabases(home, nobody);
    assert.ok(readFileSync(file).equals(log), why);
    seen += Number(all.includes(bytes.subarray(0, 200)));
  }
  // Else none of this says anything.
  assert.ok(seen > 60, String(seen));
});

test("whatever happened to a log, what stays of it is what LevelDB reads of it itself, and that opens", async () => {
  let x = 11;
  const any = (/** @type {number} */ below) => (x = (x * 48_271) % 2_147_483_647) % below;
  for (let n = 0; n < (ALL ? 5_000 : 300); n++) {
    let number = 1;
    let log = Buffer.alloc(0);
    for (let round = 0; round < 1 + any(3); round++) {
      const writes = Array.from({ length: 1 + any(5) }, () => {
        const count = 1 + any(4);
        return write((number += count) - count, count, 13 + any(any(3) ? 900 : 60_000));
      });
      log = behind(log, ...writes);
      const end = log.length;
      const does = any(6);
      if (does === 0) log = log.subarray(0, end - any(Math.min(end, 9_000)));
      if (does === 1) log[any(end)] ^= 1 << any(8);
      if (does === 2) log.fill(any(2) ? 0 : 0xa7, any(end), Math.max(0, end - any(200)));
      if (does === 3) log.copy(log, any(end), any(end), any(end) + 4_096);
      if (does === 4) log = Buffer.concat([log, Buffer.alloc(any(9_000))]);
    }
    const { until, back } = await readingOf(log);
    const [kept, was] = [opened(log.subarray(0, until)), opened(log)];
    assert.ok(!kept.damaged, `${n}`);
    // Zeros in the place of what was stored say nothing to LevelDB.
    assert.ok(kept.all.every((one, at) => one.equals(was.all[at])), `${n}`);
    if (!back) assert.equal(kept.all.length, was.all.length, `${n}`);
    if (until === log.length) assert.ok(!was.damaged, `${n}`);
  }
});

test("the page is told where whole writes went, and not where only the broken one did", async () => {
  const { log, ends } = logOf(...SIZES);
  const { home, file } = profile(log.subarray(0, ends[4] + 100));
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.equal(readFileSync(file).length, ends[4]);
  assert.deepEqual(await toldOf(home, ORIGIN), {});
  // Stored by an app that couldn't mend.
  writeFileSync(file, behind(log.subarray(0, ends[4] + 100), write(6, 1, 60)));
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.equal(readFileSync(file).length, ends[4]);
  const { back } = await toldOf(home, ORIGIN);
  assert.equal(back, (await keptOf(home, ORIGIN))?.made);
});

for (const [how, share, more] of [
  // As Chromium has it: anything may open the file, and nothing read it.
  ["locked", "ReadWrite", "$held.Lock(0, [long]::MaxValue); "],
  ["shared with nobody", "None", ""],
]) test(`on Windows databases are open while something has their lock ${how}`, { skip: process.platform !== "win32" }, async () => {
  const { home, folder, file } = profile(Buffer.concat([logOf(...SIZES).log, logOf(20).log.subarray(0, 8)]));
  const lock = path.join(folder, "LOCK");
  // Empty, as LevelDB leaves it, and reading it is all that is done.
  assert.equal(statSync(lock).size, 0);
  assert.equal(await isOpen(folder), null);
  const holder = spawn("powershell", ["-NoProfile", "-Command", `$held = [IO.File]::Open('${lock}', 'Open', 'ReadWrite', '${share}'); ${more}Start-Sleep 30`]);
  try {
    for (let i = 0; i < 200 && !(await isOpen(folder)); i++) await new Promise((done) => setTimeout(done, 50));
    assert.equal(await isOpen(folder), true);
    const size = statSync(file).size;
    assert.deepEqual(await mendDatabases(home, { say: () => {}, wait: 100 }), { error: "later" });
    assert.equal(statSync(file).size, size);
    assert.equal(statSync(lock).size, 0);
  } finally {
    holder.kill();
    await new Promise((done) => holder.once("exit", done));
  }
  assert.deepEqual(await mendDatabases(home, { say: () => {} }), MENDED);
});

test("the lock counts only on the disk it is on", { skip: process.platform !== "linux" }, async () => {
  const { folder } = profile(logOf(...SIZES).log);
  const lock = path.join(folder, "LOCK");
  assert.equal(await isOpen(folder), false);
  const { ino, dev } = statSync(lock, { bigint: true });
  const holder = spawn("flock", [lock, "sleep", "30"]);
  try {
    for (let i = 0; i < 100 && !(await isOpen(folder)); i++) await new Promise((done) => setTimeout(done, 50));
    assert.equal(await isOpen(folder), true);
  } finally {
    execFileSync("pkill", ["-P", String(holder.pid)]);
    holder.kill();
  }
  // A stranger's, of a file with the same number elsewhere: not sure.
  const said = (/** @type {string} */ disk) => isOpen(folder, async () => `1: POSIX  ADVISORY  WRITE 9 ${disk}:${ino} 0 EOF\n`);
  const hex = (/** @type {bigint} */ n) => n.toString(16).padStart(2, "0");
  assert.equal(await said(`${hex((dev >> 8n) & 0xfffn)}:${hex((dev & 0xffn) | ((dev >> 12n) & 0xfff00n))}`), true);
  assert.equal(await said("fe:63"), null);
  assert.equal(await isOpen(folder, async () => `1: POSIX  ADVISORY  WRITE 9 fe:63:${ino}1 0 EOF\n`), false);
});

test("zeros in it, as after the power went, are passed over as LevelDB does", async () => {
  const { log } = logOf(...SIZES);
  const padded = Buffer.concat([log, Buffer.alloc(BLOCK - (log.length % BLOCK)), logOf(write(SIZES.length + 1, 1, 70)).log]);
  assert.equal(await wholeUntil(padded), padded.length);
  // A write behind them that was cut off goes as any other.
  assert.equal(await backUntil(padded.subarray(0, -9)), log.length);
  // Not where they took the place of what was stored, also of a whole block.
  const block = Buffer.from(log);
  block.fill(0, BLOCK, BLOCK * 2);
  assert.equal(await wholeUntil(block), null);
  const { log: many, ends: at } = logOf(...Array.from({ length: 5 }, () => BLOCK - 7));
  assert.deepEqual(at, [1, 2, 3, 4, 5].map((n) => n * BLOCK));
  many.fill(0, BLOCK, BLOCK * 2);
  assert.equal(await wholeUntil(many), null);
  padded.fill(0, 0, 4_096);
  assert.equal(await wholeUntil(padded), null);
  // LevelDB would write on behind those at the end.
  for (const size of [1, 6, 7, 9_000, 40_000]) assert.equal(await backUntil(Buffer.concat([log, Buffer.alloc(size)])), log.length, String(size));
  // But for those that fill a block up, all or some.
  const { log: full } = logOf(BLOCK - 12);
  for (const size of [1, 4, 5]) assert.equal(await wholeUntil(Buffer.concat([full, Buffer.alloc(size)])), full.length + size, String(size));
  assert.equal(await backUntil(Buffer.concat([full, Buffer.alloc(6)])), full.length);
});

test("zeros where an account began are damage, also in the only block there is, though LevelDB says nothing of them", async () => {
  const { log } = logOf(3_000, 5_000, 700, 60, 80, 900);
  log.fill(0, 0, 4_096);
  assert.ok(log.length < BLOCK);
  const { home, folder, file, copy } = profile(log);
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 1, whole: true });
  assert.ok((await toldOf(home, ORIGIN)).back);
  assert.equal(readFileSync(file).length, 0);
  assert.ok(readFileSync(path.join(copy, path.basename(folder), "000007.log")).equals(log));
});

test("zeros from a write to the end are cut, and the page is told that more may have been there", async () => {
  const { log, ends } = logOf(...SIZES);
  log.fill(0, ends[4] + 100);
  const { home, file } = profile(log);
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 1, whole: true });
  assert.ok((await toldOf(home, ORIGIN)).back);
  assert.equal(readFileSync(file).length, ends[4]);
});
test("any number of writes that failed one behind the other go without a word, whatever each left", async () => {
  const before = [write(271_801, 3, 300), write(271_804, 8, 40_000)];
  const { log } = logOf(...before);
  // LevelDB writes a record's head first: often no more than that has room.
  for (const left of [[7, 7, 7], [7, 7, 7, 7], [7, 7, 7, 7, 7, 7, 7, 7], [7, 18], [14, 15], [25], [26], [27], [7, 14, 23], [71], [83], [85], [410], [832], [19, 300, 7, 7, 9_000]]) {
    let torn = log;
    let number = 271_812;
    for (const bytes of left) {
      torn = Buffer.concat([torn, laid(torn.length, write(number, 4, 20_000)).log.subarray(0, bytes)]);
      number += 4;
    }
    assert.equal(await wholeUntil(torn), log.length, String(left));
    // One that was stored behind them doesn't.
    assert.equal(await backUntil(behind(torn, write(number, 3, 92))), log.length, `${left}, and one more`);
    // Nor where they stand where more was damaged.
    assert.equal(await backUntil(Buffer.concat([log, Buffer.alloc(90, 0xa7), torn.subarray(log.length), Buffer.alloc(90, 0xa7)])), log.length, `${left}, damaged`);
  }
  // The second ends just where a part of the first was to.
  const end = Math.ceil(log.length / BLOCK) * BLOCK;
  for (const over of [4_096, 20_000]) {
    const first = Buffer.concat([log, laid(log.length, write(271_812, 1, 90_000)).log]).subarray(0, end + over);
    const both = Buffer.concat([first, laid(0, write(271_813, 1, 90_000)).log]).subarray(0, end + BLOCK);
    assert.equal(await wholeUntil(both), log.length, String(over));
  }
  // A log that begins so.
  const fresh = Buffer.concat([7, 14, 23].map((bytes, n) => laid(0, write(271_812 + n * 4, 4, 20_000)).log.subarray(0, bytes)));
  assert.equal(await wholeUntil(fresh), 0);
});

const all = (/** @type {string} */ at) =>
  readdirSync(at, { recursive: true, withFileTypes: true })
    .filter((each) => each.isFile())
    .map((each) => path.join(each.parentPath, each.name))
    .sort()
    .map((file) => [path.relative(at, file), createHash("sha256").update(readFileSync(file)).digest("hex")]);
const ORIGIN = "http://localhost:1";
const START = [write(1, 3, 500), write(4, 1, 40_000)];
/// A log with what is right, a broken write, and something stored behind it.
function several() {
  const { log: right } = logOf(...START);
  const log = behind(behind(right, write(5, 4, 20_000)).subarray(0, -9_000), write(5, 1, 900), write(6, 1, 9_000));
  return { log, right };
}

test("after a full disk what reads as whole is kept too, once a week and at most twice", async () => {
  const { log } = logOf(...START);
  const { home, folder, copy } = profile(log);
  const before = all(folder);
  const told = { ...nobody, keeps: true };
  const NOTHING = { mended: 0, whole: true };
  assert.deepEqual(await mendDatabases(home, nobody), NOTHING);
  assert.equal(existsSync(copy), false);
  // Where it can't be, nothing waits for it.
  const full = async () => { throw Object.assign(new Error(), { code: "ENOSPC" }); };
  for (const opened of [full, async () => true]) assert.deepEqual(await mendDatabases(home, { say: () => {}, keeps: true, wait: 150, opened }), NOTHING);
  // Nor may it fill the disk again.
  assert.deepEqual(await mendDatabases(home, { ...told, leaves: Number.MAX_SAFE_INTEGER }), NOTHING);
  assert.equal(existsSync(path.join(home, "Mended")), false);
  assert.deepEqual(await mendDatabases(home, told), { ...NOTHING, copied: true });
  const kept = path.join(copy, path.basename(folder));
  assert.deepEqual(all(kept), before.filter(([name]) => name !== "LOCK"));
  assert.deepEqual(all(folder), before);
  assert.deepEqual(await toldOf(home, ORIGIN), {});
  assert.equal((await keptOf(home, ORIGIN))?.healthy, true);
  // A disk that is full each day for 25 days, with more stored on each.
  const copies = () => readdirSync(path.join(home, "Mended")).length;
  let made = 0;
  for (let day = 0; day < 25; day++) {
    writeFileSync(path.join(folder, "000007.log"), logOf(...START, write(5, 1, 20 + day)).log);
    const now = Date.now() + day * DAY;
    const is = await mendDatabases(home, { ...told, now });
    made += Number("copied" in is);
    await tellMended(home, ORIGIN, "over", { now });
    assert.ok(copies() <= 2, `day ${day}`);
  }
  // The clock of the files says today: each new one is of today.
  assert.ok(made > 0 && copies() === 2);
  // One of what was damaged isn't healthy.
  writeFileSync(path.join(folder, "000007.log"), several().log);
  await mendDatabases(home, told);
  assert.equal((await keptOf(home, ORIGIN))?.healthy, undefined);
  assert.ok(copies() <= 2);
  // Of an account that is signed out none is made.
  await tellMended(home, ORIGIN, "gone", { sign: "a" });
  assert.deepEqual(await mendDatabases(home, told), NOTHING);
  assert.ok(!existsSync(path.join(home, "Mended")));
});

test("which account leaves is noted before anything of it goes, stays known until somebody signs in, and is taken back alone", async () => {
  const { home, copy } = profile(several().log);
  await mendDatabases(home, nobody);
  const { back } = await toldOf(home, ORIGIN);
  assert.ok(back && existsSync(copy));
  await tellMended(home, ORIGIN, "leaves", { sign: "a-b_C9" });
  assert.deepEqual(await toldOf(home, ORIGIN), { out: "a-b_C9", back });
  assert.ok(existsSync(copy));
  await tellMended(home, ORIGIN, "stays");
  assert.deepEqual(await toldOf(home, ORIGIN), { back });
  // Whose leaving it is has to be said.
  await assert.rejects(tellMended(home, ORIGIN, "leaves"));
  await assert.rejects(tellMended(home, ORIGIN, "gone"));
  assert.deepEqual(await toldOf(home, ORIGIN), { back });
  // What can't be read may have said that one left.
  const states = path.join(home, "Mending");
  const [state] = readdirSync(states);
  const says = readFileSync(path.join(states, state));
  writeFileSync(path.join(states, state), Buffer.alloc(says.length));
  assert.equal((await toldOf(home, ORIGIN)).out, true);
  await tellMended(home, ORIGIN, "stays");
  assert.deepEqual(await toldOf(home, ORIGIN), {});
  await tellMended(home, ORIGIN, "leaves", { sign: "a-b_C9" });
  await tellMended(home, ORIGIN, "gone", { sign: "a-b_C9" });
  assert.deepEqual(await toldOf(home, ORIGIN), { out: "a-b_C9" });
  assert.ok(!existsSync(copy));
  await tellMended(home, ORIGIN, "new");
  assert.deepEqual(await toldOf(home, ORIGIN), {});
});

test("that an account leaves is noted on a full disk too, in the room kept for it", async () => {
  const { home } = profile(several().log);
  await mendDatabases(home, nobody);
  const spare = path.join(home, "Mending", "room");
  // One that a full disk cut short is none.
  mkdirSync(path.dirname(spare), { recursive: true });
  writeFileSync(spare, "");
  await assert.rejects(failing(["writeFile"], "ENOSPC", () => true, () => keepSpare(home)));
  assert.equal(existsSync(`${spare}.new`), false);
  await keepSpare(home);
  assert.equal(statSync(spare).size, 16_384);
  // Full until that room is free.
  const says = await failing(["writeFile"], "ENOSPC", () => existsSync(spare), () => tellMended(home, ORIGIN, "leaves", { sign: "a" }));
  assert.equal(says, null);
  assert.equal((await toldOf(home, ORIGIN)).out, "a");
  assert.equal(existsSync(spare), false);
  assert.deepEqual(refused(Object.assign(new Error(), { code: "ENOSPC" })), { error: "full" });
});

test("the copies of a signed-out account go though there is no room to note that it was", async () => {
  const { home, copy } = profile(several().log);
  await mendDatabases(home, nobody);
  // Stands for a full disk: no folder can be made there.
  rmSync(path.join(home, "Mending"), { recursive: true });
  writeFileSync(path.join(home, "Mending"), "");
  await assert.rejects(tellMended(home, ORIGIN, "gone", { sign: "a" }));
  assert.equal(existsSync(copy), false);
});

/**
 * Has `work` end at its step `at` that changes something on the disk, as where
 * the app or the computer ends there; whether it came that far. `fails`: only
 * the steps it picks fail, as where something has a file open. `isHalf`: of
 * what that step writes, half is there.
 * @param {number} at
 * @param {() => Promise<unknown>} work
 * @param {((name: string, args: any[]) => boolean) | null} [fails]
 */
async function endedAt(at, work, fails, isHalf = false) {
  const real = /** @type {Record<string, any>} */ ({});
  const all = /** @type {Record<string, any>} */ (promises);
  let step = 0;
  for (const name of ["rename", "rm", "mkdir", "writeFile", "copyFile", "link", "truncate", "rmdir", "open"]) {
    real[name] = all[name];
    all[name] = (/** @type {any[]} */ ...args) => {
      if (name === "open" && (args[1] ?? "r") === "r") return real[name](...args);
      const isEnd = !fails && step === at;
      if (fails ? fails(name, args) : step++ >= at) {
        if (isEnd && isHalf && (name === "writeFile" || name === "copyFile")) {
          const bytes = name === "writeFile" ? Buffer.from(args[1]) : readFileSync(args[0]);
          writeFileSync(name === "writeFile" ? args[0] : args[1], bytes.subarray(0, bytes.length >> 1));
        }
        return Promise.reject(Object.assign(new Error("ended"), { code: "EBUSY" }));
      }
      return real[name](...args);
    };
  }
  syncBuiltinESMExports();
  try {
    await work();
  } finally {
    Object.assign(all, real);
    syncBuiltinESMExports();
  }
  return fails ? true : step > at;
}

test("that something went is told at each start until the person has read it, and the copy goes 30 days after the account was read, not before", async () => {
  const { home, copy } = profile(several().log);
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  const { back } = await toldOf(home, ORIGIN);
  assert.equal(back, (await keptOf(home, ORIGIN))?.made);
  // Nobody has looked at it yet: it stays, however long that is.
  await later(home, 400);
  assert.ok(existsSync(copy));
  await tellMended(home, ORIGIN, "over");
  await later(home, 28);
  for (let start = 0; start < 3; start++) {
    await mendDatabases(home, nobody);
    assert.deepEqual(await toldOf(home, ORIGIN), { back });
    await tellMended(home, ORIGIN, "over");
    assert.ok(existsSync(path.join(copy, "whole")));
  }
  await tellMended(home, ORIGIN, "told", await toldOf(home, ORIGIN));
  assert.deepEqual(await toldOf(home, ORIGIN), {});
  assert.ok(existsSync(copy));
  await later(home, 31);
  assert.ok(!existsSync(copy));
  assert.deepEqual(readdirSync(path.join(home, "Mending")), []);
  // Gone before it was read of, what went is still told.
  const other = profile(several().log);
  await mendDatabases(other.home, nobody);
  await tellMended(other.home, ORIGIN, "over");
  await later(other.home, 31);
  assert.ok(!existsSync(other.copy));
  assert.ok((await toldOf(other.home, ORIGIN)).back);
  assert.equal(await keptOf(other.home, ORIGIN), null);
});

test("a cut that isn't made after all says nothing of a loss, and one that was made does", async () => {
  const { log, right } = several();
  const { home, file, copy } = profile(log);
  // Something opens it just before the cut.
  let asked = 0;
  const opened = async () => existsSync(path.join(copy, "whole")) && asked++ === 0;
  assert.deepEqual(await mendDatabases(home, { ...nobody, opened, anyway: true }), { mended: 0, whole: false });
  assert.ok(readFileSync(file).equals(log));
  assert.deepEqual(await toldOf(home, ORIGIN), {});
  for (const [code, says] of [["EIO", "unread"], ["EBUSY", "later"], ["ENOSPC", "full"]]) {
    const is = await failing(["truncate"], code, () => true, () => mendDatabases(home, nobody));
    assert.ok("error" in is && is.error === says);
    assert.deepEqual(await toldOf(home, ORIGIN), {}, code);
  }
  // What was noted before stays.
  await tellMended(home, ORIGIN, "gone", { sign: "a" });
  await failing(["truncate"], "EIO", () => true, () => mendDatabases(home, nobody));
  assert.deepEqual(await toldOf(home, ORIGIN), { out: "a" });
  await tellMended(home, ORIGIN, "new");
  // Cut, though it isn't known to be on the disk.
  const isCut = () => statSync(file).size === right.length;
  assert.deepEqual(await notSynced("EIO", isCut, () => mendDatabases(home, nobody)), { error: "unread" });
  assert.ok((await toldOf(home, ORIGIN)).back);
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 0, whole: true });
  assert.ok((await toldOf(home, ORIGIN)).back);
});

/**
 * Has each write through to the disk fail with `code` during `work`, once
 * `from` says so.
 * @template T
 */
async function notSynced(/** @type {string} */ code, /** @type {(handle: any) => boolean | Promise<boolean>} */ from, /** @type {() => Promise<T>} */ work) {
  const handle = await promises.open(process.execPath);
  const its = Object.getPrototypeOf(handle);
  await handle.close();
  const { sync } = its;
  its.sync = async function () {
    if (await from(this)) throw Object.assign(new Error("fails"), { code });
    return sync.call(this);
  };
  try {
    return await work();
  } finally {
    its.sync = sync;
  }
}

test("where there is no room for a copy it is said how much it takes, which is all of it where no file can have a second name", async () => {
  const { log } = several();
  for (const isNamed of [true, false]) {
    const { home, folder } = profile(log);
    writeFileSync(path.join(folder, "000005.ldb"), Buffer.concat([Buffer.alloc(300_000), TABLE]));
    writeFileSync(path.join(folder, "MANIFEST-000001"), "");
    const work = () => failing(["copyFile"], "ENOSPC", () => true, () => mendDatabases(home, nobody));
    const is = await (isNamed ? work() : failing(["link"], "EPERM", () => true, work));
    assert.ok("error" in is && is.error === "full" && is.takes);
    assert.ok(isNamed ? is.takes < 200_000 : is.takes > 300_000 + log.length, `${isNamed}: ${is.takes}`);
    assert.ok(!existsSync(path.join(home, "Mended")));
  }
});

test("a folder that can't be written through is no reason to leave all as it is, where the file system has no such thing", { skip: process.platform === "win32" }, async () => {
  const isFolder = async (/** @type {any} */ handle) => (await handle.stat()).isDirectory();
  for (const [code, ofFolders, says] of /** @type {const} */ ([["EINVAL", true, null], ["ENOTSUP", true, null], ["EIO", true, "unread"], ["ENOSPC", true, "full"], ["EINVAL", false, "unread"]])) {
    const { log } = several();
    const { home, file } = profile(log);
    const is = await notSynced(code, async (handle) => (await isFolder(handle)) === ofFolders, () => mendDatabases(home, nobody));
    assert.equal("error" in is ? is.error : null, says, `${code} ${ofFolders}`);
    assert.equal(readFileSync(file).equals(log), says !== null);
  }
});

/**
 * Has each `n`th look of `file` see what `as` makes of it, during `work`.
 * @template T
 */
async function seen(/** @type {string} */ file, /** @type {(n: number, bytes: Buffer) => Buffer} */ as, /** @type {() => Promise<T>} */ work) {
  const all = /** @type {Record<string, any>} */ (promises);
  const { readFile } = all;
  let n = 0;
  all.readFile = async (/** @type {any[]} */ ...args) => {
    const bytes = await readFile(...args);
    return args[0] === file ? as(n++, bytes) : bytes;
  };
  syncBuiltinESMExports();
  try {
    return await work();
  } finally {
    all.readFile = readFile;
    syncBuiltinESMExports();
  }
}

test("a log that goes as it is read is no damage, and no fault of the disk", { skip: process.platform === "win32" }, async () => {
  const { log, ends } = logOf(...SIZES);
  const { home, folder, file } = profile(log.subarray(0, ends[3]));
  symlinkSync("gone", path.join(folder, "000009.log"));
  assert.deepEqual(await mendDatabases(home, nobody), { error: "later" });
  assert.ok(readFileSync(file).equals(log.subarray(0, ends[3])));
});

test("a disk that answers short, or otherwise the second time, has told of no damage", async () => {
  const { log, ends } = logOf(...SIZES);
  const turned = (/** @type {Buffer} */ bytes, /** @type {number} */ at) => {
    const other = Buffer.from(bytes);
    other[at] ^= 1;
    return other;
  };
  for (const name of ["000007.log", "MANIFEST-000001"]) {
    for (const [why, as, comes] of /** @type {[string, (n: number, bytes: Buffer) => Buffer, unknown][]} */ ([
      ["short each time", (_, bytes) => bytes.subarray(0, bytes.length - 5), { error: "unread" }],
      ["another damage each time", (n, bytes) => turned(bytes, n % 2 ? 30 : 9), { error: "later" }],
      ["only at first", (n, bytes) => (n ? bytes : turned(bytes, 9)), { mended: 0, whole: true }],
      ["only at first and then", (n, bytes) => (n > 1 ? bytes : turned(bytes, 9)), { error: "later" }],
    ])) {
      const { home, folder, file } = profile(log.subarray(0, ends[3]));
      const list = readFileSync(path.join(folder, "MANIFEST-000001"));
      assert.deepEqual(await seen(path.join(folder, name), as, () => mendDatabases(home, nobody)), comes, `${name}: ${why}`);
      assert.ok(readFileSync(file).equals(log.subarray(0, ends[3])) && readFileSync(path.join(folder, "MANIFEST-000001")).equals(list), `${name}: ${why}`);
      assert.ok(!existsSync(path.join(home, "Mended")), `${name}: ${why}`);
      assert.deepEqual(await toldOf(home, ORIGIN), {}, `${name}: ${why}`);
    }
  }
});

test("nothing is cut where the copy isn't known to be on the disk", async () => {
  for (const [code, says] of [["ENOSPC", "full"], ["EDQUOT", "full"], ["EIO", "unread"]]) {
    // From the first on, and from each later one that comes before the cut.
    for (let good = 0; ; good++) {
      const { log } = several();
      const { home, file } = profile(log);
      let n = 0;
      let failed = 0;
      const is = await notSynced(code, () => n++ >= good && statSync(file).size === log.length && ++failed > 0, () => mendDatabases(home, nobody));
      if (failed === 0) {
        assert.ok(good > 5, String(good));
        break;
      }
      assert.ok("error" in is && is.error === says, `${code} after ${good}`);
      assert.ok(readFileSync(file).equals(log), `${code} after ${good}`);
      assert.deepEqual(await mendDatabases(home, nobody), MENDED);
    }
  }
});

test("an account that was signed out is told as such at each start, whatever is mended, until somebody signs in", async () => {
  const { log } = several();
  const { home, file } = profile(log);
  await tellMended(home, ORIGIN, "gone", { sign: "a" });
  for (const each of [log, log, logOf(...SIZES).log]) {
    writeFileSync(file, each);
    await mendDatabases(home, nobody);
    for (const what of /** @type {const} */ (["over", "lost", "told"])) await tellMended(home, ORIGIN, what, await toldOf(home, ORIGIN));
    assert.deepEqual(await toldOf(home, ORIGIN), { out: "a" });
    await later(home, 31);
    assert.deepEqual(await toldOf(home, ORIGIN), { out: "a" });
  }
  await tellMended(home, ORIGIN, "new");
  assert.deepEqual(await toldOf(home, ORIGIN), {});
});

test("a log of zeros alone lost what was in it, and an empty one nothing", async () => {
  assert.deepEqual(await readingOf(Buffer.alloc(0)), { until: 0, back: false });
  for (const size of [7, 9_000, BLOCK, 3 * BLOCK + 5]) {
    const { home, file, copy } = profile(Buffer.alloc(size));
    assert.deepEqual(await mendDatabases(home, nobody), MENDED, String(size));
    assert.equal(readFileSync(file).length, 0);
    assert.ok((await toldOf(home, ORIGIN)).back && existsSync(copy));
  }
});

test("a log that LevelDB doesn't need any more says nothing, and one that comes after a damage goes with it", async () => {
  const { log, ends } = logOf(...SIZES);
  const { home, folder, file } = profile(log.subarray(0, ends[3] + 3));
  const old = Buffer.from(log);
  old.fill(0xa7, 0, 9_000);
  writeFileSync(path.join(folder, "000003.log"), old);
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.equal(readFileSync(file).length, ends[3]);
  assert.ok(readFileSync(path.join(folder, "000003.log")).equals(old));
  const next = path.join(folder, "000009.log");
  const newer = logOf(write(8, 1, 60), write(9, 1, 80)).log;
  // Not behind one that only failed.
  writeFileSync(file, log.subarray(0, ends[4] + 300));
  writeFileSync(next, newer);
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.deepEqual([readFileSync(file).length, readFileSync(next).length], [ends[4], newer.length]);
  const hit = Buffer.from(log);
  hit.fill(0xa7, ends[1] - 9_000, ends[1] - 4_000);
  writeFileSync(file, hit);
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 2, whole: true });
  assert.ok((await toldOf(home, ORIGIN)).back);
  assert.deepEqual([readFileSync(file).length, readFileSync(next).length], [ends[0], 0]);
});

test("a number far above the one before it isn't what a failed write left, and a value that ends in zeros is no damage", async () => {
  const { log } = logOf(write(1, 3, 500), write(4, 1, 9_000));
  assert.equal(await wholeUntil(behind(log, write(1_000_005, 1, 20_000)).subarray(0, -9_000)), log.length);
  assert.equal(await backUntil(behind(log, write(1_000_006, 1, 20_000)).subarray(0, -9_000)), log.length);
  assert.equal(await backUntil(behind(log, write(4, 1, 20_000)).subarray(0, -9_000)), log.length);
  const zeros = write(5, 1, 9_000);
  zeros.fill(0, 5_000);
  assert.equal(await wholeUntil(behind(log, zeros).subarray(0, -300)), log.length);
});

test("a log is read in the time its size takes, whatever is in it, and others get their turn", { timeout: 120_000 }, async () => {
  const small = Array.from({ length: 2_000 }, (_, n) => write(5 + n, 1, 1_900 + (n % 200)));
  const part = laid(0, ...small).log;
  const took = [];
  for (const mb of ALL ? [4, 16, 100] : [4]) {
    const torn = behind(logOf(write(1, 3, 500), write(4, 1, 9_000)).log, write(5, 4, 20_000)).subarray(0, -9_000);
    /** As many starts, each with its own. */
    const real = [torn];
    for (let size = 0; size < mb * 1e6; size += part.length) real.push(laid(real.reduce((sum, { length }) => sum + length, 0) % BLOCK, ...small).log);
    const odd = Buffer.alloc(mb * 1e6);
    for (let i = 0, x = 7; i < odd.length; i++) odd[i] = (x = (x * 48_271) % 2_147_483_647) % 3;
    for (const log of [Buffer.concat(real), Buffer.concat([torn, odd]), laid(0, ...Array.from({ length: mb * 500 }, (_, n) => write(1 + n, 1, 2_000))).log, Buffer.concat([torn.subarray(0, -9_000), laid(0, write(5, 1, 60_000)).log.subarray(0, 32_768), odd])]) {
      let longest = 0;
      let last = performance.now();
      const tick = setInterval(() => {
        longest = Math.max(longest, performance.now() - last);
        last = performance.now();
      }, 1);
      const from = performance.now();
      await readingOf(log);
      clearInterval(tick);
      took.push([mb, Math.round(performance.now() - from), Math.round(Math.max(longest, performance.now() - last))]);
    }
  }
  console.log(`MB, ms in all, ms at a stretch: ${took.map((one) => one.join(" ")).join("; ")}`);
  for (const [mb, ms] of took) assert.ok(ms < mb * 250 + 500, `${mb} MB in ${ms} ms`);
});

test("a healthy profile isn't written to, and one with nothing to mend or none neither", async () => {
  const { home, folder, file, copy } = profile(logOf(...SIZES).log);
  const as = () => readdirSync(folder).map((name) => [name, statSync(path.join(folder, name)).mtimeMs, readFileSync(path.join(folder, name)).length]);
  const before = as();
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 0, whole: true });
  assert.deepEqual(as(), before);
  assert.ok(!existsSync(path.dirname(copy)));
  assert.deepEqual(await mendDatabases(path.join(home, "nowhere"), nobody), { mended: 0, whole: true });
  // Begun, and nothing stored.
  for (const name of ["CURRENT", "MANIFEST-000001", "000005.ldb", "000007.log"]) rmSync(path.join(folder, name));
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 0, whole: true });
  assert.ok(!existsSync(path.dirname(copy)) && existsSync(path.dirname(file)));
});

test("what isn't understood is kept whole a second time before anything opens it, and else nothing is opened", async () => {
  const { log } = logOf(...SIZES);
  const list = Buffer.from(listOf(60, 80).log);
  list[60] ^= 4;
  const LEFT = { mended: 0, whole: false };
  for (const [name, bytes] of /** @type {const} */ ([["MANIFEST-000001", list], ["CURRENT", Buffer.from("something newer")]])) {
    const { home, folder, copy } = profile(log);
    writeFileSync(path.join(folder, name), bytes);
    // Not while something has it open, nor where there is no room.
    assert.deepEqual(await mendDatabases(home, { say: () => {}, opened: async () => true, wait: 200 }), { error: "later" }, name);
    const full = await mendDatabases(home, { say: () => {}, opened: async () => { throw Object.assign(new Error(), { code: "ENOSPC" }); } });
    assert.ok("error" in full && full.error === "full", name);
    assert.ok(!existsSync(path.dirname(copy)), name);
    assert.deepEqual(await mendDatabases(home, nobody), LEFT, name);
    const kept = path.join(copy, path.basename(folder));
    for (const file of ["000007.log", "MANIFEST-000001", "CURRENT", "000005.ldb"]) assert.ok(readFileSync(path.join(kept, file)).equals(readFileSync(path.join(folder, file))), `${name}: ${file}`);
    assert.ok(readFileSync(path.join(folder, name)).equals(bytes), name);
    // The same at each start is kept once.
    const { mtimeMs } = statSync(copy);
    assert.deepEqual(await mendDatabases(home, nobody), LEFT, name);
    assert.deepEqual([readdirSync(path.dirname(copy)).length, statSync(copy).mtimeMs], [1, mtimeMs], name);
    // The account is gone: the page is told where it is, and it stays.
    assert.equal(await tellMended(home, "http://localhost:1", "lost"), path.join(home, "Mended"));
    await tellMended(home, "http://localhost:1", "over");
    assert.ok(existsSync(kept), name);
    assert.equal(await tellMended(home, "http://localhost:1", "gone", { sign: "a" }), null);
    assert.equal(await tellMended(home, "http://localhost:1", "lost"), null);
  }
});

test("damage in the middle takes the log back to before it, and the copy stays until 30 days after the account was read", async () => {
  const { log, ends } = logOf(...SIZES);
  const hit = Buffer.from(log);
  hit.fill(0xa7, ends[1] - 9_000, ends[1] - 4_000);
  assert.deepEqual([await wholeUntil(hit), await backUntil(hit)], [null, ends[0]]);
  const { home, folder, file, copy } = profile(hit);
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 1, whole: true });
  assert.ok(readFileSync(file).equals(log.subarray(0, ends[0])));
  const kept = path.join(copy, path.basename(folder), "000007.log");
  assert.ok(readFileSync(kept).equals(hit));
  assert.match(readFileSync(path.join(copy, "CACHEDIR.TAG"), "latin1"), /^Signature: 8a477f597d28d172789f06886806bc55/);
  // The page is told at each start, and that the account opened isn't enough.
  const is = await keptOf(home, ORIGIN);
  assert.equal(is?.kept, path.join(home, "Mended"));
  // When it goes isn't known before that.
  assert.ok(Math.abs((is.made ?? 0) - Date.now()) < 60_000 && is.until === undefined);
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 0, whole: true });
  assert.equal(await tellMended(home, ORIGIN, "over"), null);
  const until = (await keptOf(home, ORIGIN))?.until ?? 0;
  assert.ok(Math.abs(until - Date.now() - 30 * DAY) < 60_000);
  assert.deepEqual(await keptOf(home, ORIGIN), { ...is, until });
  assert.equal(await keptOf(home, "http://localhost:2"), null);
  await tellMended(home, ORIGIN, "told", await toldOf(home, ORIGIN));
  // Nor for a clock that says that it is time, but for days that went by.
  for (const now of [until - 21 * DAY, until + 300 * DAY, until - 20 * DAY, until - 11 * DAY]) await dropOld(home, { now });
  assert.ok(existsSync(kept));
  await dropOld(home, { now: until - 9 * DAY });
  assert.ok(!existsSync(path.join(home, "Mended")));
  assert.equal(await keptOf(home, ORIGIN), null);
});

test("damage where the log begins takes it back to what the tables hold", async () => {
  const { log } = logOf(...SIZES);
  const hit = Buffer.from(log);
  hit.fill(0xa7, 0, 600);
  assert.equal(await backUntil(hit), 0);
  const { home, file } = profile(hit);
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 1, whole: true });
  assert.equal(readFileSync(file).length, 0);
  assert.ok((await toldOf(home, ORIGIN)).back);
  assert.ok(await keptOf(home, ORIGIN));
});

test("the list of tables isn't taken back", async () => {
  const { home, folder } = profile(logOf(...SIZES).log);
  const list = Buffer.from(listOf(9_000, 9_000, 60).log);
  list.fill(0xa7, 12_000, 14_000);
  writeFileSync(path.join(folder, "MANIFEST-000001"), list);
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 0, whole: false });
  assert.ok(readFileSync(path.join(folder, "MANIFEST-000001")).equals(list));
  assert.deepEqual(await toldOf(home, ORIGIN), {});
});

test("a mending cut short after the copy was made tells the page of it once it is through", async () => {
  const { log, ends } = logOf(...SIZES);
  const hit = Buffer.from(log);
  hit.fill(0xa7, ends[1] - 9_000, ends[1] - 4_000);
  const { home, file } = profile(hit);
  // Open again just before the cut.
  let looked = 0;
  assert.deepEqual(await mendDatabases(home, { say: () => {}, opened: async () => ++looked > 1, wait: 0 }), { error: "later" });
  assert.ok(readFileSync(file).equals(hit));
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 1, whole: true });
  assert.ok((await toldOf(home, ORIGIN)).back);
  assert.equal(readdirSync(path.join(home, "Mended")).length, 1);
});

test("a table that is missing or isn't as it was written isn't understood, nor is a list or a log that is missing", async () => {
  const { log } = logOf(...SIZES);
  for (const [name, bytes] of /** @type {const} */ ([
    ["000005.ldb", null],
    ["000005.ldb", Buffer.alloc(0)],
    ["000005.ldb", TABLE.subarray(1)],
    ["000005.ldb", Buffer.alloc(TABLE.length)],
    ["000007.log", null],
    ["MANIFEST-000001", null],
    // Something newer than is known here.
    ["MANIFEST-000001", logOf(Buffer.from([1, 1, 97, 10, 1])).log],
  ])) {
    const { home, folder, copy } = profile(log);
    if (bytes) writeFileSync(path.join(folder, name), bytes);
    else rmSync(path.join(folder, name));
    assert.deepEqual(await mendDatabases(home, nobody), { mended: 0, whole: false }, name);
    assert.deepEqual(readdirSync(path.join(copy, path.basename(folder))).sort(), readdirSync(folder).filter((n) => n !== "LOCK").sort(), name);
  }
  // By its old name it is as good.
  const { home, folder } = profile(log);
  writeFileSync(path.join(folder, "000005.sst"), TABLE);
  rmSync(path.join(folder, "000005.ldb"));
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 0, whole: true });
});

test("each server's database is mended by itself, whatever is in the way of another's", async () => {
  const { log, ends } = logOf(...SIZES);
  const torn = log.subarray(0, ends[3] + 3);
  const { home, folder, file } = profile(torn);
  const other = nameOf("https://moose.test");
  const there = path.join(home, "IndexedDB", other);
  mkdirSync(there);
  for (const name of readdirSync(folder)) writeFileSync(path.join(there, name), readFileSync(path.join(folder, name)));
  const opened = async (/** @type {string} */ at) => at === folder;
  const its = path.basename(folder);
  assert.deepEqual(Object.fromEntries(await mendAll(home, { say: () => {}, opened, wait: 100 })), { [its]: { error: "later" }, [other]: MENDED });
  assert.ok(readFileSync(file).equals(torn));
  // The person's word is for the one they are on.
  assert.deepEqual(await mendAll(home, { say: () => {}, opened, wait: 100, anyway: new Set([other]), only: its }), new Map([[its, { error: "later" }]]));
  assert.deepEqual(await mendAll(home, { ...nobody, only: other }), new Map([[other, { mended: 0, whole: true }]]));
});

test("a log read in the middle of a write is well once it is read again", async () => {
  const { log, ends } = logOf(...SIZES);
  const { home, file } = profile(log.subarray(0, ends[5] + 30));
  const opened = async () => (writeFileSync(file, log), true);
  assert.deepEqual(await mendDatabases(home, { say: () => {}, opened, wait: 100 }), { mended: 0, whole: true });
});

test("a copy that can't be deleted keeps no other, is said to be there, and goes at a later start", { skip: process.getuid?.() === 0 }, async () => {
  const { log, ends } = logOf(...SIZES);
  const { home, file, copy } = profile(log.subarray(0, ends[1] + 3));
  await mendDatabases(home, nobody);
  writeFileSync(file, log.subarray(0, ends[2] + 3));
  await mendDatabases(home, nobody);
  assert.deepEqual(readdirSync(path.dirname(copy)).length, 2);
  const held = path.join(copy, path.basename(copy));
  // On Windows as a scanner or a backup has it: open, and shared with nobody.
  const one = path.join(held, "CURRENT");
  const holder = process.platform === "win32" ? spawn("powershell", ["-NoProfile", "-Command", `$held = [IO.File]::Open('${one}', 'Open', 'Read', 'None'); Start-Sleep 60`]) : null;
  if (!holder) chmodSync(held, 0o500);
  const isFree = () => {
    try {
      return readFileSync(one).length > 0;
    } catch {
      return false;
    }
  };
  for (let i = 0; holder && i < 200 && isFree(); i++) await new Promise((done) => setTimeout(done, 50));
  assert.equal(await tellMended(home, "http://localhost:1", "gone", { sign: "a" }), path.dirname(copy));
  assert.deepEqual(readdirSync(path.dirname(copy)).sort(), [path.basename(copy), `${path.basename(copy)}.gone`]);
  // Said to be there, though it is no copy for whoever comes next, nor takes
  // theirs with it.
  assert.deepEqual(await keptOf(home, ORIGIN), { kept: path.dirname(copy), going: true });
  assert.equal(await tellMended(home, "http://localhost:1", "lost"), null);
  writeFileSync(file, log.subarray(0, ends[3] + 3));
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.ok(existsSync(path.join(`${copy}.1`, "whole")));
  const both = await keptOf(home, ORIGIN);
  assert.ok(both?.going && both.made);
  if (holder) {
    holder.kill();
    await new Promise((done) => holder.once("exit", done));
  } else chmodSync(held, 0o700);
  await mendDatabases(home, nobody);
  assert.deepEqual(readdirSync(path.dirname(copy)), [`${path.basename(copy)}.1`]);
  await tellMended(home, "http://localhost:1", "gone", { sign: "a" });
  assert.ok(!existsSync(path.dirname(copy)));
});

test("on a Mac what has the lock open is asked of its lsof, which proves only that one has", { skip: process.platform === "win32" }, async () => {
  const { home } = profile(logOf(...SIZES).log);
  const lsof = path.join(home, "lsof");
  for (const [does, is] of /** @type {const} */ ([["echo 412", true], ["exit 1", false], ["exec sleep 20", false], ["echo no such file; exit 1", false]])) {
    writeFileSync(lsof, `#!/bin/sh\n${does}\n`);
    chmodSync(lsof, 0o700);
    assert.equal(await isHeld(home, lsof, does.includes("sleep") ? 500 : 20_000), is, does);
  }
  assert.equal(await isHeld(home, path.join(home, "none")), false);
});

test("a mistake in the mending costs nothing: all is kept first", async () => {
  const { log, ends } = logOf(...SIZES);
  const torn = log.subarray(0, ends[3] + 3);
  const { home, file, folder, copy } = profile(torn);
  let asked = 0;
  const opened = async () => {
    if (asked++ === 0) throw new TypeError("a mistake");
    return false;
  };
  assert.deepEqual(await mendDatabases(home, { say: () => {}, opened }), { mended: 0, whole: false });
  for (const at of [file, path.join(copy, path.basename(folder), "000007.log")]) assert.ok(readFileSync(at).equals(torn));
});

test("what is in the way for good is opened at the person's word, with a copy where one can be made", async () => {
  const { log, ends } = logOf(...SIZES);
  const { home, copy } = profile(log.subarray(0, ends[3] + 3));
  const held = { say: () => {}, opened: async () => true, wait: 200 };
  assert.deepEqual(await mendDatabases(home, held), { error: "later" });
  assert.deepEqual(await mendDatabases(home, { ...held, anyway: true }), { mended: 0, whole: false });
  assert.ok(existsSync(path.join(copy, "whole")));
  // Free again, it is mended as ever.
  assert.deepEqual(await mendDatabases(home, { ...nobody, anyway: true }), MENDED);
});

test("the list of tables loses only an end that was cut off", async () => {
  const { log, ends } = listOf(60, 80, 90);
  for (const [bytes, mended] of /** @type {const} */ ([[log.subarray(0, ends[2] + 20), 1], [Buffer.concat([log.subarray(0, ends[2]), Buffer.alloc(3)]), 1], [Buffer.concat([log.subarray(0, ends[2]), Buffer.alloc(50_000)]), 1], [Buffer.alloc(log.length), 0], [Buffer.concat([log.subarray(0, 70), log.subarray(75)]), 0]])) {
    const { home, folder } = profile(logOf(...SIZES).log);
    const list = path.join(folder, "MANIFEST-000001");
    writeFileSync(list, bytes);
    assert.deepEqual(await mendDatabases(home, nobody), { mended, whole: mended === 1 });
    assert.equal(readFileSync(list).length, mended ? ends[2] : bytes.length);
  }
});

test("a damaged one is kept whole beside it first, then cut, and the copy goes 30 days after the account opened", async () => {
  const { log, ends } = logOf(...SIZES);
  const torn = log.subarray(0, ends[5] - 11);
  const { home, folder, file, copy } = profile(torn);
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.ok(readFileSync(file).equals(log.subarray(0, ends[4])));
  const leveldb = path.join(copy, path.basename(folder));
  assert.ok(readFileSync(path.join(leveldb, "000007.log")).equals(torn));
  assert.deepEqual(readdirSync(leveldb).sort(), ["000005.ldb", "000007.log", "CURRENT", "MANIFEST-000001"]);
  assert.equal(readFileSync(path.join(leveldb.replace(/\.leveldb$/, ".blob"), "1", "00"), "utf8"), "a picture");
  assert.ok(!existsSync(path.join(copy, "part")));
  // A second name, not a second file: it takes no room.
  assert.equal(statSync(path.join(leveldb, "000005.ldb")).nlink, 2);
  // Again changes nothing, and what was cut short is taken up.
  assert.deepEqual(await mendDatabases(home, nobody), { mended: 0, whole: true });
  writeFileSync(file, torn);
  mkdirSync(`${copy}.new`);
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.ok(readFileSync(path.join(leveldb, "000007.log")).equals(torn));
  // Another server's account opening says nothing of this one.
  await tellMended(home, "https://localhost", "gone", { sign: "a" });
  await tellMended(home, "http://localhost:1", "over");
  assert.ok(existsSync(leveldb));
  await later(home, 31);
  assert.ok(!existsSync(path.dirname(copy)));
});

test("only the loss that was read of counts as told: one since then is still to be said", async () => {
  const { home } = profile(several().log);
  await mendDatabases(home, nobody);
  const { back } = await toldOf(home, ORIGIN);
  assert.ok(back);
  for (const read of [undefined, NaN, back - 1]) await tellMended(home, ORIGIN, "told", { back: read });
  assert.deepEqual(await toldOf(home, ORIGIN), { back });
  await tellMended(home, ORIGIN, "told", { back });
  assert.deepEqual(await toldOf(home, ORIGIN), {});
});

test("where the mending goes wrong and so does keeping all of it, nothing is opened but at the person's word", async () => {
  const { log } = several();
  const { home, file } = profile(log);
  const wrong = { ...nobody, opened: async () => { throw new TypeError("a mistake"); } };
  assert.deepEqual(await mendDatabases(home, wrong), { error: "unread" });
  assert.deepEqual(await mendDatabases(home, { ...wrong, anyway: true }), { mended: 0, whole: false });
  assert.ok(readFileSync(file).equals(log));
});

test("a table that the database may write over has a file of its own in the copy", async () => {
  for (const isKnown of [true, false]) {
    const { home, folder, copy } = profile(several().log);
    const list = path.join(folder, "MANIFEST-000001");
    // Damaged at its end, or before that.
    writeFileSync(list, isKnown ? Buffer.concat([readFileSync(list), Buffer.alloc(9)]) : Buffer.alloc(40, 7));
    for (const name of ["000006.ldb", "000008.ldb", "000009.sst"]) writeFileSync(path.join(folder, name), name);
    assert.deepEqual(await mendDatabases(home, nobody), { mended: isKnown ? 2 : 0, whole: isKnown });
    const names = (/** @type {string} */ name) => statSync(path.join(copy, path.basename(folder), name)).nlink;
    assert.deepEqual(["000005.ldb", "000006.ldb", "000008.ldb", "000009.sst"].map(names), [2, 2, 1, 1]);
  }
});

test("where files can't have a second name, or there is no room for all, only the logs and the list are kept, unless that list goes back too", async () => {
  const { log, ends } = logOf(...SIZES);
  const torn = log.subarray(0, ends[3] + 3);
  const failures = /** @type {[string[], string, (name: string, args: any[]) => boolean][]} */ ([
    [["link"], "EPERM", () => true],
    // Only some of them.
    [["link"], "EMLINK", (_, [from]) => String(from).endsWith("00")],
    [["copyFile"], "ENOSPC", (_, [from]) => path.basename(String(from)) === "LOG"],
  ]);
  for (const [names, code, pick] of failures) {
    const { home, folder, file, copy } = profile(torn);
    writeFileSync(path.join(folder, "LOG"), "what it did");
    const start = () => failing(names, code, pick, () => mendDatabases(home, nobody));
    assert.deepEqual(await start(), MENDED);
    assert.ok(readFileSync(file).equals(log.subarray(0, ends[3])));
    const leveldb = path.join(copy, path.basename(folder));
    assert.deepEqual(readdirSync(leveldb).sort(), ["000007.log", "CURRENT", "MANIFEST-000001"], code);
    assert.ok(readFileSync(path.join(leveldb, "000007.log")).equals(torn));
    assert.ok(existsSync(path.join(copy, "part")) && !existsSync(`${copy}.new`));
    assert.ok(!existsSync(leveldb.replace(/\.leveldb$/, ".blob")));
    // The database may then delete tables: they are copied, and what was kept
    // without them is no such copy.
    const list = path.join(folder, "MANIFEST-000001");
    writeFileSync(list, Buffer.concat([readFileSync(list), Buffer.alloc(9)]));
    if (code === "ENOSPC") {
      const is = await start();
      assert.ok("error" in is && is.error === "full");
      continue;
    }
    assert.deepEqual(await start(), MENDED);
    assert.ok(!existsSync(path.join(`${copy}.1`, "part")));
    assert.deepEqual(readFileSync(path.join(`${copy}.1`, path.basename(folder), "000005.ldb")), TABLE);
    assert.equal(readFileSync(path.join(`${copy}.1`, path.basename(folder).replace(/\.leveldb$/, ".blob"), "1", "00"), "utf8"), "a picture");
  }
});

test("a copy from before more was written isn't taken for one of what is there now", async () => {
  const { log, ends } = logOf(...SIZES);
  const { home, folder, copy } = profile(log.subarray(0, ends[3] + 3));
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  // The same end of the same log again, but another list of tables.
  writeFileSync(path.join(folder, "000007.log"), log.subarray(0, ends[3] + 3));
  const list = readFileSync(path.join(folder, "MANIFEST-000001"));
  const now = Buffer.concat([list, made("edits 60", list).subarray(list.length)]);
  writeFileSync(path.join(folder, "MANIFEST-000001"), now);
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.ok(readFileSync(path.join(`${copy}.1`, path.basename(folder), "MANIFEST-000001")).equals(now));
});

test("where there is no room a copy that nobody needs goes first, and at the person's word it is opened without one", async () => {
  const { log, ends } = logOf(...SIZES);
  const torn = log.subarray(0, ends[3] + 3);
  const { home, file, copy } = profile(torn);
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  const isOld = () => existsSync(copy);
  const more = log.subarray(0, ends[4] + 3);
  writeFileSync(file, more);
  const start = (/** @type {boolean} */ anyway) => failing(["copyFile"], "ENOSPC", isOld, () => mendDatabases(home, { ...nobody, anyway }));
  // The account wasn't read since: that one stays, and nothing is changed.
  assert.deepEqual(await start(false), { error: "full", takes: more.length + 40 + "MANIFEST-000001\n".length });
  assert.deepEqual(await start(true), { mended: 0, whole: false });
  assert.ok(isOld() && readFileSync(file).equals(more));
  await tellMended(home, ORIGIN, "over");
  assert.deepEqual(await start(false), MENDED);
  assert.ok(readFileSync(file).equals(log.subarray(0, ends[4])));
  assert.ok(readFileSync(path.join(copy, path.basename(path.dirname(file)), "000007.log")).equals(more));
});

test("a copy cut short is made anew before anything is cut", async () => {
  const { log, ends } = logOf(...SIZES);
  const { home, folder, copy } = profile(log.subarray(0, ends[3] + 3));
  mkdirSync(path.join(`${copy}.new`, path.basename(folder)), { recursive: true });
  linkSync(path.join(folder, "000005.ldb"), path.join(`${copy}.new`, path.basename(folder), "000005.ldb"));
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.ok(existsSync(path.join(copy, "whole")) && !existsSync(`${copy}.new`));
});

test("of many full disks before the account was read the oldest copy stays, and the newest beside it", async () => {
  const { log, ends } = logOf(...SIZES);
  const { home, folder, file, copy } = profile(log.subarray(0, ends[1] + 3));
  const at = path.dirname(copy);
  const kept = () => readdirSync(at).map((name) => readFileSync(path.join(at, name, path.basename(folder), "000007.log")).length).sort((a, b) => a - b);
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  utimesSync(path.join(copy, "whole"), 1_000, 1_000);
  for (const n of [2, 3, 4, 5]) {
    writeFileSync(file, log.subarray(0, ends[n] + 3));
    assert.deepEqual(await mendDatabases(home, nobody), MENDED);
    assert.deepEqual(kept(), [ends[1] + 3, ends[n] + 3]);
  }
  await tellMended(home, ORIGIN, "lost");
  await later(home, 400);
  assert.equal(readdirSync(at).length, 2);
  // Once it was read, the one before the newest stays instead.
  await tellMended(home, ORIGIN, "over");
  writeFileSync(file, log.subarray(0, ends[2] + 3));
  assert.deepEqual(await mendDatabases(home, nobody), MENDED);
  assert.deepEqual(kept(), [ends[2] + 3, ends[5] + 3]);
  await tellMended(home, ORIGIN, "gone", { sign: "a" });
  assert.ok(!existsSync(at));
});

test("what something has open, or writes to, is left as it is", async () => {
  const { log, ends } = logOf(...SIZES);
  const torn = log.subarray(0, ends[3] + 3);
  for (const opened of [async () => true, (() => { let asked = 0; return async () => asked++ > 0; })()]) {
    const { home, file } = profile(torn);
    assert.deepEqual(await mendDatabases(home, { say: () => {}, opened, wait: 200 }), { error: "later" });
    assert.ok(readFileSync(file).equals(torn));
  }
  // It let go in time.
  let asked = 0;
  const { home } = profile(torn);
  assert.deepEqual(await mendDatabases(home, { say: () => {}, opened: async () => asked++ < 3, wait: 2_000 }), MENDED);
});

/**
 * Has what `pick` picks of the calls of `name` fail with `code` during `work`.
 * @template T
 */
async function failing(/** @type {string[]} */ names, /** @type {string} */ code, /** @type {(name: string, args: any[]) => boolean} */ pick, /** @type {() => Promise<T>} */ work) {
  const all = /** @type {Record<string, any>} */ (promises);
  const real = Object.fromEntries(names.map((name) => [name, all[name]]));
  for (const name of names) all[name] = (/** @type {any[]} */ ...args) => (pick(name, args) ? Promise.reject(Object.assign(new Error("fails"), { code })) : real[name](...args));
  syncBuiltinESMExports();
  try {
    return await work();
  } finally {
    Object.assign(all, real);
    syncBuiltinESMExports();
  }
}
const isIn = (/** @type {string} */ file, /** @type {string} */ folder) => String(file).split(path.sep).includes(folder);

test("what is noted of a database and can't be read just now isn't taken for nothing: nothing is opened, nor any copy deleted", async () => {
  for (const [code, says] of [["EBUSY", "later"], ["EIO", "unread"]]) {
    const NO = { error: says };
    const { home, file } = profile(several().log);
    await mendDatabases(home, nobody);
    await tellMended(home, ORIGIN, "over");
    const was = all(home);
    await failing(["readFile"], code, (_, [at]) => isIn(at, "Mending") || path.basename(String(at)) === "since", async () => {
      await assert.rejects(toldOf(home, ORIGIN));
      await assert.rejects(keptOf(home, ORIGIN));
      await later(home, 90);
    });
    assert.deepEqual(all(home), was);
    // Not even which there are.
    await failing(["readdir"], code, (_, [at]) => path.basename(String(at)) === "Mended", () => assert.rejects(keptOf(home, ORIGIN)));
    await failing(["readdir"], code, (_, [at]) => path.basename(String(at)) === "IndexedDB", async () => {
      const said = await mendAll(home, nobody);
      assert.deepEqual(said.get(ANY), NO);
      for (const is of said.values()) assert.deepEqual(is, NO);
      assert.deepEqual((await mendAll(home, { ...nobody, only: nameOf(ORIGIN) })).get(nameOf(ORIGIN)), NO);
    });
    assert.deepEqual(all(home), was);
    // Nor is a damaged one cut before what went can be noted.
    writeFileSync(file, several().log);
    assert.deepEqual(await failing(["readFile"], code, (_, [at]) => isIn(at, "Mending"), () => mendDatabases(home, nobody)), NO);
    assert.ok(readFileSync(file).equals(several().log));
  }
});

test("what isn't understood and opens all the same is kept once a week for the same reason, and never more than twice", async () => {
  const { log } = logOf(...SIZES);
  const list = Buffer.from(listOf(60, 80).log);
  list[60] ^= 4;
  for (const opens of [true, false]) {
    const { home, folder, file, copy } = profile(log);
    writeFileSync(path.join(folder, "MANIFEST-000001"), list);
    const copies = () => readdirSync(path.dirname(copy)).length;
    let size = 0;
    const start = async (now = Date.now()) => {
      writeFileSync(file, logOf(...SIZES, 100 + size++).log);
      assert.deepEqual(await mendDatabases(home, { ...nobody, now }), { mended: 0, whole: false });
      if (opens) await tellMended(home, ORIGIN, "over", { now });
    };
    for (let n = 0; n < 6; n++) await start();
    assert.equal(copies(), 1);
    await start(Date.now() + 8 * DAY);
    assert.equal(copies(), 2);
    // Another cause is another damage.
    writeFileSync(path.join(folder, "CURRENT"), "something newer");
    await start();
    assert.equal(copies(), 2);
    assert.ok(readdirSync(path.dirname(copy)).some((name) => readFileSync(path.join(path.dirname(copy), name, "why"), "utf8").includes("isn't as it should be")));
  }
});

test("a mending of several logs ended at any step, or in the middle of a write, never leaves one that opens as whole though its beginning is gone, and the next start ends it", { timeout: 900_000 }, async () => {
  const { log, ends } = logOf(...SIZES);
  const hit = Buffer.from(log);
  hit.fill(0xa7, ends[1] - 9_000, ends[1] - 4_000);
  const torn = log.subarray(0, -90);
  const cut = (/** @type {Buffer} */ bytes) => bytes.subarray(0, -9);
  const [second, third, fourth] = [logOf(write(8, 1, 60), write(9, 1, 80)).log, logOf(write(10, 1, 70), write(11, 1, 90)).log, logOf(write(12, 1, 50)).log];
  const bad = Buffer.concat([Buffer.alloc(40, 0xa7), second.subarray(40)]);
  const list = listOf(60, 80).log;
  // The first nine are those the Android app is tested on (MendTest.java).
  const sets = [
    ...[[hit, second], [hit, cut(second)], [torn, cut(second)], [torn, second]],
    ...[[hit, second, third], [torn, second, cut(third)], [hit, cut(second), third], [torn, cut(second), cut(third)], [several().log, second, third]],
    ...[[log, bad, third], [torn, hit, third, fourth]],
  ];
  const now = (/** @type {string} */ folder) => readdirSync(folder).filter((each) => /\.log$|^MANIFEST/.test(each)).sort().map((each) => readFileSync(path.join(folder, each)).toString("latin1"));
  let between = 0;
  for (const [which, logs] of sets.entries()) for (const isTorn of [false, true]) {
    if (!ALL && (which !== 4 || isTorn)) continue;
    const make = () => {
      const its = profile(logs[0]);
      logs.forEach((bytes, n) => writeFileSync(path.join(its.folder, `${String(7 + 2 * n).padStart(6, "0")}.log`), bytes));
      writeFileSync(path.join(its.folder, "MANIFEST-000001"), isTorn ? list.subarray(0, -5) : list);
      return its;
    };
    const well = make();
    const before = now(well.folder);
    const said = await mendDatabases(well.home, nobody);
    assert.ok("mended" in said && said.mended > 0 && said.whole, `set ${which}`);
    const end = now(well.folder);
    const told = !!(await toldOf(well.home, ORIGIN)).back;
    for (const isHalf of [false, true]) for (let at = 0; ; at++) {
      const { home, folder, copy } = make();
      const isCut = await endedAt(at, () => mendDatabases(home, nobody), null, isHalf);
      const left = now(folder);
      const why = `set ${which}, list ${isTorn ? "torn" : "whole"}, ${isHalf ? "in the middle of" : "before"} step ${at}`;
      if (left.join() !== before.join() && left.join() !== end.join()) between++;
      else if (!ALL && isCut) {
        rmSync(home, { recursive: true, force: true });
        continue;
      }
      const is = await mendDatabases(home, nobody);
      assert.ok("mended" in is && is.whole, why);
      if (left.join() !== end.join()) assert.ok(is.mended > 0, `${why}: taken for whole`);
      assert.deepEqual(now(folder), end, why);
      // All of it is in the one copy.
      assert.deepEqual(readdirSync(path.join(home, "Mended")), [path.basename(copy)], why);
      assert.deepEqual(now(path.join(copy, path.basename(folder))), before, why);
      assert.equal(!!(await toldOf(home, ORIGIN)).back, told, why);
      rmSync(home, { recursive: true, force: true });
      if (!isCut) break;
    }
  }
  assert.ok(between > (ALL ? 20 : 1), String(between));
});

test("a clock that is wrong brings a copy's end nearer by ten days for each time it jumps ahead, however far, and the server's time counts instead of it", async () => {
  const make = async () => {
    const its = profile(several().log);
    await mendDatabases(its.home, nobody);
    await tellMended(its.home, ORIGIN, "over", { now: 0 });
    return its;
  };
  let files = 0;
  /** The day on which the copy went, with a start on each. The first two are with files. */
  const wentOn = async (/** @type {(day: number) => number} */ clock, /** @type {(day: number) => number | null} */ server = () => null, step = 1) => {
    if (!ALL && files++ > 1) {
      let since = aged(/** @type {any} */ ({}), { now: 0 });
      for (let day = 0; day < 200; day += step) {
        const now = (day + clock(day)) * DAY;
        const at = server(day);
        since = aged(since, { now });
        if (mayGo({ asked: false, since })) return day;
        if (at !== null) since = aged(since, { now, home: at * DAY });
        if (mayGo({ asked: false, since })) return day;
      }
      return null;
    }
    const { home, copy } = await make();
    for (let day = 0; day < 200; day += step) {
      await dropOld(home, { now: (day + clock(day)) * DAY });
      const at = server(day);
      if (at !== null) await tellMended(home, ORIGIN, "time", { now: (day + clock(day)) * DAY, home: at * DAY });
      if (!existsSync(copy)) return day;
    }
    return null;
  };
  assert.equal(await wentOn((day) => (day % 2) * 500, (day) => 7_000 + day), 30);
  assert.equal(await wentOn(() => 0), 30);
  // Ahead from the first day on, or for one or two days.
  assert.equal(await wentOn((day) => (day > 0 ? 40 : 0)), 21);
  assert.equal(await wentOn((day) => (day === 1 || day === 2 ? 40 : 0)), 22);
  assert.equal(await wentOn((day) => (day === 5 ? 4_000 : 0)), 22);
  // Behind as the account was read, and set right later.
  assert.equal(await wentOn((day) => (day < 4 ? 0 : 900)), 21);
  assert.equal(await wentOn((day) => (day < 9 ? 0 : -900)), 31);
  // Whatever it is, that jumps each day, the server's time counts.
  assert.equal(await wentOn((day) => (day % 2) * 500, (day) => day), 30);
  assert.ok(((await wentOn((day) => (day % 2) * 500)) ?? 0) < 30);
  // Once it is known that clock alone no longer has the copy go.
  assert.equal(await wentOn(() => 0, (day) => (day < 3 ? day : null)), null);
  // Nobody there for long: it stays longer, not less.
  assert.equal(await wentOn(() => 0, () => null, 40), 120);
  // What isn't a time says nothing.
  const { home, copy } = await make();
  const was = readFileSync(path.join(copy, "since"), "utf8");
  for (const home_ of [NaN, Infinity, undefined]) await tellMended(home, ORIGIN, "time", { home: home_ });
  assert.equal(readFileSync(path.join(copy, "since"), "utf8"), was);
});

test("a copy that the person has deleted, or that goes with the account's old keys, says nothing of a sign-out", async () => {
  // From before a sign-out, and from after it.
  for (const out of [false, true]) {
    const { home, copy } = profile(several().log);
    if (out) await tellMended(home, ORIGIN, "gone", { sign: "a" });
    await mendDatabases(home, nobody);
    const told = await toldOf(home, ORIGIN);
    assert.ok(told.back && existsSync(copy) && !!told.out === out);
    // Nor does having none to delete.
    for (let n = 0; n < 2; n++) {
      assert.equal(await tellMended(home, ORIGIN, "drop"), null);
      assert.ok(!existsSync(path.join(home, "Mended")));
      assert.deepEqual(await toldOf(home, ORIGIN), told);
      assert.equal(await keptOf(home, ORIGIN), null);
    }
  }
  // One that can't be deleted is said to be there, and goes at a later start.
  const other = profile(several().log);
  await mendDatabases(other.home, nobody);
  const kept = path.join(other.home, "Mended");
  for (let n = 0; n < 2; n++) assert.equal(await failing(["rm"], "EBUSY", (_, [at]) => at === other.copy, () => tellMended(other.home, ORIGIN, "drop")), kept);
  assert.deepEqual(await keptOf(other.home, ORIGIN), { kept, going: true });
  await dropOld(other.home);
  assert.ok(!existsSync(other.copy));
  assert.equal(await keptOf(other.home, ORIGIN), null);
});

test("a copy goes once 30 days were counted since the account was read, or as soon as it is asked for, whatever the clocks say", () => {
  const CLOCKS = {
    right: () => 0,
    "behind at first": (/** @type {number} */ day) => (day < 5 ? -1_000 : 0),
    "ahead at first": (/** @type {number} */ day) => (day < 5 ? 1_000 : 0),
    "ahead for a while": (/** @type {number} */ day) => (day >= 10 && day < 13 ? 60 : 0),
    "back for a while": (/** @type {number} */ day) => (day >= 20 && day < 24 ? -1_000 : 0),
    "a little fast": (/** @type {number} */ day) => day / 1_000,
    "ahead every other day": (/** @type {number} */ day) => (Math.floor(day) % 2) * 500,
  };
  let cases = 0;
    for (const [clock, off] of Object.entries(CLOCKS))
      for (const step of [0.05, 0.5, 1, 3, 9.9, 12, 45])
        for (const heard of [Infinity, 0, 4, 25])
            for (const asks of [Infinity, 7]) {
              cases++;
              const why = `clock ${clock}, looked at every ${step} days, server from day ${heard}, asked for on day ${asks}`;
              const at = (/** @type {number} */ day) => (day + off(day)) * DAY;
              let since = aged(/** @type {any} */ ({}), { now: at(0) });
              let jumps = 0;
              let went = null;
              for (let n = 1; n * step < 400 && went === null; n++) {
                const day = n * step;
                since = aged(since, { now: at(day) });
                if (at(day) - at(day - step) > (step + 0.1) * DAY) jumps++;
                if (day >= heard) since = aged(since, { now: at(day), home: (7_000 + day) * DAY });
                const asked = day >= asks;
                if (!mayGo({ asked, since })) continue;
                went = day;
                if (!asked) assert.ok(day >= (since.home ? heard + 30 : 30 - 10 * jumps) - 0.5, `${why}: went on day ${day}`);
              }
              assert.ok(went !== null, `${why}: never went`);
              // As soon as it is asked for, and by itself no later than it has to.
              if (went > asks) assert.ok(went <= asks + step, `${why}: only on day ${went}`);
              else if (clock === "right" && step < 10 && asks > 400) assert.ok(went <= (heard < 30 ? heard + 30 : 30) + 2 * step + 0.1, `${why}: only on day ${went}`);
            }
  assert.equal(cases, 7 * 7 * 4 * 2);
  assert.equal(mayGo({ asked: false, since: null }), false);
});

test("whichever of several cuts are made, what is damaged before them still shows", () => {
  for (let n = 0; n < 7; n++) {
    // The list of tables, and the logs from the oldest.
    const cuts = Array.from({ length: n }, (_, at) => /** @type {any} */ ({ file: String(at) }));
    const turn = inTurn(cuts);
    assert.deepEqual([...turn].sort((a, b) => Number(a.file) - Number(b.file)), cuts);
    for (let made = 0; made < n; made++) for (const done of turn.slice(0, made)) for (const left of turn.slice(made)) assert.ok(Number(left.file) < Number(done.file));
  }
});

/// The rule for copies, written apart from what keeps it: one that could still
/// bring back what is gone stays, unless it is one too many. Here a day is
/// counted as it is, and what the app reads from its clock may be another; each
/// time that jumps ahead it may go ten days sooner.
/// With files only some of them, spread over all, unless ALL is set.
test("no copy goes while it may still be needed but one too many, and each goes in the end, in every state, whatever happens then and whatever the clock says", { timeout: 1_200_000 }, async () => {
  const { log, right } = several();
  const other = logOf(...SIZES, 5_000).log.subarray(0, -90);
  const STARTS = [1, 3, 10, 29, 30.5, 31.6, 33, 40, 72, 74, 400, 402];
  /** What the clock is wrong by, in days, on a day. */
  const CLOCKS = {
    right: () => 0,
    "behind at first": (/** @type {number} */ day) => (day < 5 ? -1_000 : 0),
    "ahead at first": (/** @type {number} */ day) => (day < 5 ? 1_000 : 0),
    "ahead for one start": (/** @type {number} */ day) => (day === 10 ? 60 : 0),
    "back for one start": (/** @type {number} */ day) => (day === 33 ? -1_000 : 0),
  };
  const STATES = /** @type {const} */ (["mended", "kept whole", "not understood", "read", "read, damaged again", "read, damaged anew", "damaged three times", "signed out, damaged since", "signed out, damaged since, read"]);
  const EVENTS = /** @type {const} */ (["nothing", "lost", "told", "over", "new", "drop", "gone", "the same damage", "another damage", "a full disk", "left open"]);
  let cases = 0;
  let went = 0;
  let nth = 0;
  for (const [clock, off] of Object.entries(CLOCKS))
    for (const state of STATES)
      for (const event of EVENTS)
        for (const first of [true, false]) {
          if (!ALL && nth++ % 47 !== 0) continue;
          cases++;
          const why = `${state}; ${event} ${first ? "at once" : "on day 3"}; clock ${clock}`;
          const { home, folder, file, copy } = profile(log);
          const at = path.dirname(copy);
          // The files are older than all that is noted, but for a clock that is behind.
          const base = Date.now() + 60_000;
          let day = 0;
          let born = 0;
          const when = () => ({ now: base + (day + off(day)) * DAY });
          const least = 30 - 10 * (Number(clock !== "right") + Number(event === "left open"));
          /** Each copy there is, by what is in it: since when it isn't needed, which came before, and whether it was asked for. */
          const known = /** @type {Map<string, { free: number | null, nth: number, given: boolean }>} */ (new Map());
          const here = () => (existsSync(at) ? readdirSync(at).filter((name) => existsSync(path.join(at, name, "whole")) && !existsSync(path.join(at, `${name}.gone`))) : []);
          // A name may be given again, and so may a file's number: a mark says which it is.
          let marks = 0;
          const idOf = (/** @type {string} */ name) => {
            const mark = path.join(at, name, "mark");
            if (!existsSync(mark)) writeFileSync(mark, String(marks++));
            return `${name} ${readFileSync(mark, "utf8")}`;
          };
          const look = () => {
            const now = here().map(idOf);
            assert.ok(now.length <= 2, `${why}: ${now.length} copies on day ${day}`);
            const isNew = now.some((id) => !known.has(id));
            for (const id of now) if (!known.has(id)) known.set(id, { free: null, nth: born++, given: false });
            for (const [id, { free, nth, given }] of [...known]) {
              if (now.includes(id)) continue;
              // One too many: never the oldest of those still needed.
              const isMany = isNew && now.length === 2 && (free !== null || now.some((each) => (known.get(each)?.nth ?? 0) < nth && known.get(each)?.free === null));
              assert.ok(given || isMany || (free !== null && day - free >= least), `${why}: ${id} went on day ${day}, ${free === null ? "and was needed" : `free since day ${free}`}`);
              known.delete(id);
              went++;
            }
          };
          const start = async (how = {}) => {
            const is = await mendDatabases(home, { ...nobody, ...how, ...when() });
            look();
            // What was found damaged, or is kept for a full disk, needs the copy that has it again.
            if ("mended" in is && (is.mended > 0 || !is.whole || is.copied)) for (const [id, one] of known) if (readFileSync(path.join(at, id.split(" ")[0], path.basename(folder), "000007.log")).equals(current)) one.free = null;
          };
          let current = /** @type {Buffer} */ (log);
          const damage = async (/** @type {Buffer} */ bytes, how = {}) => {
            writeFileSync(file, bytes);
            current = bytes;
            await start(how);
          };
          const tell = async (/** @type {Parameters<typeof tellMended>[2]} */ what) => {
            const isAsked = what === "gone" || what === "drop";
            if (isAsked) for (const is of known.values()) is.given = true;
            await tellMended(home, ORIGIN, what, { ...when(), ...(what === "gone" && { sign: "a" }), ...(what === "told" && (await toldOf(home, ORIGIN))) });
            look();
            if (isAsked) assert.equal(known.size, 0, why);
            if (what === "over") for (const is of known.values()) is.free ??= day;
          };

          if (state === "kept whole") await damage(right, { keeps: true });
          else if (state === "not understood") {
            const list = Buffer.from(listOf(60, 80).log);
            list[60] ^= 4;
            writeFileSync(path.join(folder, "MANIFEST-000001"), list);
            await damage(right);
          } else if (state.startsWith("signed out")) {
            await start();
            await tell("gone");
            await damage(log);
          } else await start();
          if (state.includes("read")) await tell("over");
          if (state === "read, damaged again") await damage(log);
          if (state === "read, damaged anew") await damage(other);
          if (state === "damaged three times") for (const n of [90, 9_000]) {
            // Each a moment later than the one before, as the disk counts it.
            await new Promise((resolve) => setTimeout(resolve, 20));
            await damage(other.subarray(0, -n));
          }
          assert.ok(known.size > 0, why);

          const happens = async () => {
            if (event === "the same damage") await damage(current);
            else if (event === "another damage") await damage(other);
            else if (event === "a full disk") await damage(readFileSync(file), { keeps: true });
            else if (event === "left open") {
              for (const more of [0, 40]) await dropOld(home, { now: when().now + more * DAY });
              look();
            } else if (event !== "nothing") await tell(event);
          };
          if (first) await happens();
          for (day of STARTS) {
            await start();
            if (day === 3 && !first) await happens();
          }
          for (const [id, is] of known) assert.equal(is.free, null, `${why}: ${id} is still there, free since day ${is.free}`);
        }
  assert.ok(cases > (ALL ? 900 : 15) && went > (ALL ? 200 : 4), `${cases} cases, ${went} went`);
});
