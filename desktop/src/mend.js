// @ts-check
// What a full disk leaves of the page's databases, mended before they are
// opened. Chromium keeps them in LevelDB, whose log is written at its end.
// A write that finds no room leaves part of a record there, and Chromium may
// write once more behind it. At the next opening it takes such a log for
// damaged and deletes every database of the page.
//
// So all of it is kept a second time first (`Mended`), or nothing is changed.
// Where files can't have a second name, or there is no room even so, only what
// that changes is, unless Chromium may still delete the rest.
// Then each log ends after the last whole write that LevelDB reads itself, and
// it opens. There is no other way to read one, and nothing changes by itself
// later: whoever can't read the account is told so, and the copy has what was
// cut. What isn't understood is left as it is, and Chromium may delete
// everything for it.
//
// What may stand whole behind a broken write is never taken, though a stored
// write may be among it. Pictures are kept as their senders sealed them, so
// others choose some of the bytes there: they could be made to look like one.
//
// The copy goes only where it is known that nobody needs it (`mayGo`). The
// tables that the database may not write over, and the large values, aren't
// written twice: a second name for the same file does. It takes no room until
// the database has replaced a table: then the copy is what keeps that on the
// disk.

import { access, copyFile, link, mkdir, open, readdir, readFile, rename, rm, rmdir, stat, statfs, truncate, writeFile } from "node:fs/promises";
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import path from "node:path";

const BLOCK = 32_768;
const HEAD = 7;
const FOLDER = "Mended";
/// Set in the copy once all of it is there.
const WHOLE = "whole";
/// In a copy that has only what a cut of the logs changes, as the tables and
/// large values can't have a second name.
const PART = "part";
/// In a copy: that the account was read since (`Since`).
const SINCE = "since";
/// In a copy that wasn't made for a cut: why it was, `HEALTHY` where nothing in
/// it is damaged.
const WHY = "why";
const HEALTHY = "healthy";
/// Beside the databases: a file for each that something is still to be done or
/// said of (`State`). Written whole or not at all; none says nothing.
const STATES = "Mending";
/// In there too: only room, for a note on a full disk.
const SPARE = "room";
const SPARE_BYTES = 16_384;
/// Where Chromium says what it did with a database, and why.
const TOLD = "LOG";
const DAY_MS = 24 * 60 * 60_000;
/// How long a copy is kept once it is known that the account opened without
/// it: it holds old keys, and what was deleted since.
const KEPT_MS = 30 * DAY_MS;
/// The most that one look at the clock counts for: one that is set wrong, or
/// right again, by any time brings a copy's end no nearer than this.
const STEP_MS = 10 * DAY_MS;
/// Looks closer together than this are one, so that not each writes.
const LOOKS_MS = 60 * 60_000;
/// Has programs that make backups leave a folder out, those that know of it
/// (bford.info/cachedir). A Mac has a mark of its own.
const TAG = "CACHEDIR.TAG";
const TAG_SAYS = "Signature: 8a477f597d28d172789f06886806bc55\n";
const TMUTIL_MS = 5_000;
/// Beside a copy that is to go, until all of it has.
const GONE = ".gone";
/// How long another process may take to let go of the databases, and how long
/// they are to rest where the system doesn't say for certain that none has them.
const LET_GO_MS = 5_000;
const REST_MS = 1_000;
/// How long a Mac may take to say whether it knows of one.
const LSOF_MS = 2_000;

const CRC = new Uint32Array(256).map((_, n) => {
  for (let i = 0; i < 8; i++) n = n & 1 ? (n >>> 1) ^ 0x82f63b78 : n >>> 1;
  return n;
});

/// The checksum LevelDB keeps of `bytes`: a CRC-32C, turned and moved on.
export function checksum(/** @type {Uint8Array} */ bytes) {
  let c = -1;
  for (let i = 0; i < bytes.length; i++) c = CRC[(c ^ bytes[i]) & 255] ^ (c >>> 8);
  c = ~c;
  return (((c >>> 15) | (c << 17)) + 0xa282ead8) >>> 0;
}

/// The record, or part of one, at `at` of `log`: where it ends and its kind.
/// Null where none is whole there. `anywhere`: also one that runs past the end
/// of its block, as LevelDB leaves none but behind a broken write.
function recordAt(/** @type {Buffer} */ log, /** @type {number} */ at, anywhere = false) {
  if (at + HEAD > log.length) return null;
  const end = at + HEAD + log.readUInt16LE(at + 4);
  // 1: a whole record; 2, 3 and 4: its first part, one between, its last.
  const kind = log[at + 6];
  if (kind < 1 || kind > 4 || (!anywhere && end > at + BLOCK - (at % BLOCK)) || end > log.length) return null;
  return checksum(log.subarray(at + 6, end)) === log.readUInt32LE(at) ? { end, kind } : null;
}

/// Whether the record at `at` is a whole one but for a bit of what it says of
/// its length or its kind.
function isTurned(/** @type {Buffer} */ log, /** @type {number} */ at) {
  const length = log.readUInt16LE(at + 4);
  for (let bit = 0; bit < 16; bit++) {
    const end = at + HEAD + (length ^ (1 << bit));
    if (end <= log.length && checksum(log.subarray(at + 6, end)) === log.readUInt32LE(at)) return true;
  }
  if (at + HEAD + length > log.length) return false;
  const as = Buffer.from(log.subarray(at + 6, at + HEAD + length));
  for (let bit = 0; bit < 8; bit++, as[0] ^= 1 << (bit - 1)) {
    as[0] ^= 1 << bit;
    if (checksum(as) === log.readUInt32LE(at)) return true;
  }
  return false;
}

const isZeros = (/** @type {Buffer} */ bytes) => bytes.every((byte) => byte === 0);

/// How far a number may be from the one before it where failed writes counted
/// between them.
const AHEAD = 1_000_000n;
/// Whether what begins at `at` says that it is a write that may come `next`,
/// which is null where it isn't known.
function follows(/** @type {Buffer} */ log, /** @type {number} */ at, /** @type {bigint | null} */ next) {
  if (at + HEAD + 8 > log.length || (log[at + 6] !== 1 && log[at + 6] !== 2)) return false;
  // A number has 56 bits.
  const number = log.readBigUInt64LE(at + HEAD);
  return next === null ? number >> 56n === 0n : number >= next && number <= next + AHEAD;
}
/// How far in a log it is read before others get their turn.
const TURN = 2_000_000;
const turn = () => new Promise((resolve) => setImmediate(resolve));

/// The whole write that begins at `at`: where it ends, its number and that of
/// the one after it. Null where none does. `anywhere`: as for `recordAt`.
function writeAt(/** @type {Buffer} */ log, /** @type {number} */ at, anywhere = false) {
  // A checksum takes long, and most often these are other bytes.
  if (at + HEAD > log.length || (log[at + 6] !== 1 && log[at + 6] !== 2)) return null;
  const parts = [];
  for (let from = at; ; ) {
    const record = recordAt(log, from, anywhere);
    if (!record || record.kind > 2 !== from > at) return null;
    parts.push(log.subarray(from + HEAD, Math.min(record.end, from + HEAD + 12)));
    from = record.end;
    if (record.kind === 2 || record.kind === 3) continue;
    const start = Buffer.concat(parts);
    // A number has 56 bits.
    if (start.length < 12 || start[7] !== 0) return null;
    const number = start.readBigUInt64LE(0);
    return { end: from, number, next: number + BigInt(start.readUInt32LE(8)) };
  }
}

/// Where the write that failed at `at` was to end, by the last head of it that
/// is there; one more where another was to follow.
function wasToEnd(/** @type {Buffer} */ log, /** @type {number} */ at) {
  let from = at;
  for (let record = recordAt(log, from, true); record?.kind === 2 || record?.kind === 3; record = recordAt(log, from, true)) {
    from = record.end;
    if (from + HEAD > log.length) return from + HEAD;
    if (log[from + 6] !== 3 && log[from + 6] !== 4) return from;
  }
  return from + HEAD + log.readUInt16LE(from + 4) + Number(log[from + 6] === 2 || log[from + 6] === 3);
}

/// Where from `first` on the beginning of a write that failed says its number
/// (`follows`), or the log ends within that; -1 where none does. Of those before
/// it no more may be there than their heads, each right behind the other.
function failedAt(/** @type {Buffer} */ log, /** @type {number} */ first, /** @type {bigint | null} */ next) {
  for (let at = first, to = first; at <= to; at++) {
    if (at + HEAD + 8 > log.length || follows(log, at, next)) return at;
    if (log[at + 6] === 1 || log[at + 6] === 2) to = at + HEAD + 7;
  }
  return -1;
}

/// Whether nothing stands in `log` from `from` on but a write that failed, and
/// the beginnings of others within what that was to take. Else something that
/// was stored may be damaged there, or stand whole behind a broken one.
async function isFailed(/** @type {Buffer} */ log, /** @type {number} */ from, /** @type {bigint | null} */ next) {
  // The end of a block is filled up, where no head has room.
  const left = BLOCK - (from % BLOCK);
  const first = left < HEAD ? from + left : from;
  // Too little to say what it was to be, and for any whole one.
  if (log.length - first < HEAD + 12) return true;
  // All of one that is there was stored, whatever it looks like now.
  if (wasToEnd(log, first) <= log.length || isTurned(log, first)) return false;
  // The first part of one may have been too short for its number.
  const isShort = log.readUInt16LE(first + 4) < 8 && recordAt(log, first)?.kind === 2;
  if (!isShort && failedAt(log, first, next) < 0) return false;
  for (let at = first; at < log.length; at++) {
    if ((follows(log, at, next) || log.readUInt16LE(Math.min(at + 4, log.length - 2)) < 8) && writeAt(log, at, true)) return false;
    if ((at - first) % TURN === TURN - 1) await turn();
  }
  return true;
}

/**
 * How much of a log is right: up to the last whole write that LevelDB reads,
 * all of it where nothing is wrong. `back`: something stored went behind that,
 * or may have. `next`: nothing but zeros is behind that, and the number the
 * next write would have; the newer log tells whether one was there.
 * @param {Buffer} log
 * @returns {Promise<{ until: number, back: boolean, next?: bigint }>}
 */
export async function readingOf(log) {
  let until = 0;
  let next = /** @type {bigint | null} */ (null);
  let zeros = false;
  let turned = TURN;
  for (let at = 0; at < log.length; ) {
    // LevelDB reads on over zeros up to a block's end, as the power leaves
    // them, and says nothing where they took the place of what was stored.
    const left = BLOCK - (at % BLOCK);
    if (left < HEAD || isZeros(log.subarray(at, at + left))) {
      zeros ||= left >= HEAD;
      at += left;
      continue;
    }
    const write = writeAt(log, at);
    if (!write || (zeros && write.number !== next)) return { until, back: zeros || !(await isFailed(log, until, next)) };
    [at, until, next, zeros] = [write.end, write.end, write.next, false];
    if (at > turned) {
      turned = at + TURN;
      await turn();
    }
  }
  // LevelDB would write on behind zeros at the end, where it reads nothing
  // itself, but for those that fill a block up. Something was to stand there:
  // nothing else makes a log longer.
  return zeros ? { until, back: true, ...(next !== null && { next }) } : { until: log.length, back: false };
}

/// How much of the list of tables is right; null where it is damaged but for
/// an end that was cut off or is zeros, or nothing is left of it. Its records
/// have no numbers.
function rightOf(/** @type {Buffer} */ list) {
  let good = 0;
  let inside = false;
  let at = 0;
  while (at < list.length) {
    const left = BLOCK - (at % BLOCK);
    if (left < HEAD || (!inside && isZeros(list.subarray(at, at + left)))) {
      at += left;
      // Not behind zeros at the end: LevelDB would write on there.
      if (!inside && left < HEAD) good = Math.min(at, list.length);
      continue;
    }
    const record = recordAt(list, at);
    if (!record || record.kind > 2 !== inside) return isCutShort(list, at, inside) ? good || null : null;
    at = record.end;
    inside = record.kind === 2 || record.kind === 3;
    if (!inside) good = at;
  }
  return good || null;
}

/// Whether the log simply ends within the record at `at`.
function isCutShort(/** @type {Buffer} */ log, /** @type {number} */ at, /** @type {boolean} */ inside) {
  if (log.length - at < HEAD || isZeros(log.subarray(at))) return true;
  const kind = log[at + 6];
  const end = at + HEAD + log.readUInt16LE(at + 4);
  const block = at + BLOCK - (at % BLOCK);
  if (kind < 1 || kind > 4 || kind > 2 !== inside || end <= log.length || isTurned(log, at)) return false;
  return kind === 2 || kind === 3 ? end === block : end <= block;
}

/// The parts of the record that begins at `at`, one behind the other; null
/// where it isn't whole.
function payloadAt(/** @type {Buffer} */ log, /** @type {number} */ at) {
  const parts = [];
  for (let first = true; ; first = false) {
    const left = BLOCK - (at % BLOCK);
    if (left < HEAD) at += left;
    const record = recordAt(log, at);
    if (!record || record.kind > 2 === first) return null;
    parts.push(log.subarray(at + HEAD, record.end));
    at = record.end;
    if (record.kind === 1 || record.kind === 4) return { payload: Buffer.concat(parts), end: at };
  }
}

/// Written through to the disk. Whatever goes wrong, it isn't known to be there
/// then, and nothing may count on it.
async function sync(/** @type {string} */ file) {
  const handle = await open(file, "r+");
  try {
    await handle.sync();
  } finally {
    await handle.close();
  }
}
/// The names in `folder`. Windows does that by itself, and lets nobody ask; nor
/// do some file systems, which say so.
async function syncFolder(/** @type {string} */ folder) {
  if (process.platform === "win32") return;
  const handle = await open(folder, "r");
  try {
    await handle.sync().catch((error) => {
      if (error.code !== "EINVAL" && error.code !== "ENOTSUP") throw error;
    });
  } finally {
    await handle.close();
  }
}

/**
 * Whether a process has the database in `folder` open; null where none is seen
 * to, but this system doesn't tell for certain. LevelDB holds a lock on its file LOCK as long as it does.
 * @param {string} folder
 * @returns {Promise<boolean | null>}
 */
export async function isOpen(folder, locks = () => readFile("/proc/locks", "utf8")) {
  const lock = path.join(folder, "LOCK");
  try {
    if (process.platform === "win32") {
      // Chromium lets anybody open the file, and locks its bytes: it is empty,
      // but reading it fails meanwhile.
      const handle = await open(lock, "r");
      try {
        await handle.read(Buffer.alloc(1), 0, 1, 0);
      } finally {
        await handle.close();
      }
      // Chromium could come to do it otherwise, so they are to rest all the same.
      return null;
    }
    if (process.platform === "linux") {
      const { ino, dev } = await stat(lock, { bigint: true });
      // As the kernel puts a device's two numbers into one, and names them.
      const major = ((dev >> 8n) & 0xfffn) | ((dev >> 32n) & ~0xfffn);
      const minor = (dev & 0xffn) | ((dev >> 12n) & ~0xffn);
      const named = [major, minor].map((n) => n.toString(16).padStart(2, "0")).join(":");
      const its = (await locks()).split(/\s+/).filter((part) => part.endsWith(`:${ino}`));
      if (its.includes(`${named}:${ino}`)) return true;
      // Of a file with the same number on another disk; but Btrfs calls the
      // same disk by two names.
      return its.length > 0 ? null : false;
    }
    return (await isHeld(lock)) || null;
  } catch (error) {
    const { code } = /** @type {NodeJS.ErrnoException} */ (error);
    if (code === "ENOENT") return false;
    return process.platform === "win32" ? true : null;
  }
}

/// Whether a Mac's own `lsof` names a process that has `file` open. That it
/// names none is no proof: it may be slow, or not be allowed to see it.
export const isHeld = (/** @type {string} */ file, lsof = "/usr/sbin/lsof", ms = LSOF_MS) =>
  /** @type {Promise<boolean>} */ (
    new Promise((resolve) => execFile(lsof, ["-t", "--", file], { timeout: ms }, (_, out) => resolve(/^\d+$/m.test(String(out)))))
  );

/// `none` where a file isn't there. Any other error says nothing of that: a
/// virus scanner may have it, or the disk doesn't answer.
const orNone = (/** @type {any} */ none) => (/** @type {any} */ error) => {
  if (error?.code === "ENOENT" || error?.code === "ENOTDIR") return none;
  throw error;
};
const isThere = (/** @type {string} */ file) => access(file).then(() => true, orNone(false));
const namesIn = (/** @type {string} */ folder) => /** @type {Promise<string[]>} */ (readdir(folder).catch(orNone([])));

/// Keeps `from` a second time as `to`: what `changes` says of is copied, the
/// rest gets a second name. Where the file system knows none that is copied too,
/// or with `isNamed` nothing is kept.
async function keep(/** @type {string} */ from, /** @type {string} */ to, /** @type {(name: string) => boolean} */ changes, /** @type {boolean} */ isNamed) {
  await mkdir(to, { recursive: true });
  for (const entry of await readdir(from, { withFileTypes: true })) {
    const [a, b] = [path.join(from, entry.name), path.join(to, entry.name)];
    if (entry.isDirectory()) await keep(a, b, changes, isNamed);
    else if (entry.isFile() && entry.name !== "LOCK") {
      if (!changes(entry.name)) {
        const failed = await link(a, b).then(() => null, (error) => error);
        if (!failed) continue;
        if (isNamed) throw failed;
      }
      await copyFile(a, b);
      await sync(b);
    }
  }
  await syncFolder(to);
}

/// How long a copy counts as a recent one: until then none is made again of
/// what is healthy, or of what isn't understood for the same reason.
const RECENT_MS = 7 * DAY_MS;

/// Whether the copy in `to` has what `folder` says is stored, `isWhole`: and the
/// tables too. `isCut`: a mending cut short may have cut some of it since.
async function holds(/** @type {string} */ to, /** @type {string} */ folder, /** @type {boolean} */ isWhole, /** @type {boolean} */ isCut) {
  if (!(await isThere(path.join(to, WHOLE))) || (isWhole && (await isThere(path.join(to, PART))))) return false;
  for (const file of await says(folder)) {
    const now = await readFile(file);
    const copy = await readFile(path.join(to, path.basename(folder), path.basename(file))).catch(orNone(null));
    if (!(isCut ? copy?.subarray(0, now.length) : copy)?.equals(now)) return false;
  }
  return true;
}

/// Keeps the database `name` a second time, before it is changed or may be
/// deleted. Answers where. `isWhole`: the tables too, whatever that takes; else
/// only where a second name does for them. Where there is no room, a copy that
/// nobody needs makes some.
async function keepAll(/** @type {string} */ profile, /** @type {string} */ all, /** @type {string} */ name, /** @type {boolean} */ isWhole, why = "") {
  const once = () => (isWhole ? keepOnce(profile, all, name, "whole", why) : keepOnce(profile, all, name, "named", why).catch(() => keepOnce(profile, all, name, "part", why)));
  try {
    return await once();
  } catch (error) {
    if (!isFull(error) || !(await dropRead(profile, name))) throw error;
    return once();
  }
}

/// Deletes the copies of the database `name` from before the account was last
/// read, but the one with what went and the person hasn't read of; whether any
/// went.
async function dropRead(/** @type {string} */ profile, /** @type {string} */ name) {
  const { back } = await stateOf(profile, name);
  let isAny = false;
  for (const copy of await copiesNamed(profile, name)) if ((await sinceOf(copy)) && (await madeAt(copy)) !== back) isAny = (await drop(copy)) || isAny;
  return isAny;
}

/// The same once: all of it is there then, or nothing. "named": only where each
/// table can have a second name. "part": without them. Of the copies from before
/// one stays.
async function keepOnce(/** @type {string} */ profile, /** @type {string} */ all, /** @type {string} */ name, /** @type {"whole" | "named" | "part"} */ how, /** @type {string} */ why) {
  const folder = path.join(all, name);
  let to = path.join(profile, FOLDER, name);
  for (let n = 1; ; n++) {
    // One that is to go would take what is put there with it.
    if (!(await isThere(`${to}${GONE}`))) {
      if (!(await isThere(path.join(to, WHOLE)))) break;
      // From a mending cut short.
      if (await holds(to, folder, how === "whole", !why)) {
        // What becomes of the account is open again.
        await rm(path.join(to, SINCE), { force: true });
        return to;
      }
    }
    to = path.join(profile, FOLDER, `${name}.${n}`);
  }
  const making = `${to}.new`;
  await rm(making, { recursive: true, force: true });
  await rm(to, { recursive: true, force: true });
  try {
    if (how !== "part") {
      await keep(folder, path.join(making, name), await writtenIn(folder), how === "named");
      // Large values are files of their own.
      const files = filesOf(name);
      if (await isThere(path.join(all, files))) await keep(path.join(all, files), path.join(making, files), () => false, how === "named");
    } else {
      await mkdir(path.join(making, name), { recursive: true });
      for (const file of await says(folder)) {
        const copy = path.join(making, name, path.basename(file));
        await copyFile(file, copy);
        await sync(copy);
      }
      await syncFolder(path.join(making, name));
      await note(path.join(making, PART));
    }
    await leaveOut(making);
    if (why) await note(path.join(making, WHY), why);
    await sync(path.join(making, TAG));
    await note(path.join(making, WHOLE));
    await rename(making, to);
    await syncFolder(path.dirname(to));
    await thinOut(profile, name, to);
    return to;
  } catch (error) {
    await rm(making, { recursive: true, force: true }).catch(() => undefined);
    throw error;
  }
}

/// How many copies of one database there are at most.
const COPIES = 2;

/// Deletes the copies of the database `name` that are too many beside `latest`,
/// which is whole. One from before the account was last read stays, the oldest,
/// as only that may have what is gone since; else the newest.
async function thinOut(/** @type {string} */ profile, /** @type {string} */ name, /** @type {string} */ latest) {
  const others = [];
  for (const copy of await copiesNamed(profile, name)) {
    const made = copy === latest ? null : await madeAt(copy);
    if (made !== null) others.push({ copy, made, isRead: !!(await sinceOf(copy)) });
  }
  others.sort((a, b) => Number(a.isRead) - Number(b.isRead) || (a.isRead ? b.made - a.made : a.made - b.made));
  for (const { copy } of others.slice(COPIES - 1)) await drop(copy);
}

/// Whether a copy of the database `name` was made for the same reason `why` not
/// long ago.
async function isKeptLately(/** @type {string} */ profile, /** @type {string} */ name, /** @type {string} */ why, /** @type {number} */ now) {
  for (const copy of await copiesNamed(profile, name)) {
    const made = await madeAt(copy);
    if (made !== null && Math.abs(now - made) < RECENT_MS && (await whyOf(copy)) === why) return true;
  }
  return false;
}
const whyOf = (/** @type {string} */ copy) => /** @type {Promise<string>} */ (readFile(path.join(copy, WHY), "utf8").catch(orNone("")));

/// Keeps `copy` out of backups, where the system has a mark for that.
async function leaveOut(/** @type {string} */ copy) {
  await writeFile(path.join(copy, TAG), TAG_SAYS);
  if (process.platform !== "darwin") return;
  // The mark goes with the folder as it is renamed.
  await new Promise((resolve) => execFile("/usr/bin/tmutil", ["addexclusion", copy], { timeout: TMUTIL_MS }, resolve));
}

/// The files in `folder` that say what is stored there.
const says = async (/** @type {string} */ folder) =>
  (await readdir(folder)).filter((name) => name === "CURRENT" || /^MANIFEST-\d+$|^\d+\.log$/.test(name)).map((name) => path.join(folder, name));

/// Which files of the database in `folder` may be written in place, so that a
/// copy of it needs its own. LevelDB gives a table the next number and writes
/// over a file that has it, before it deletes those it doesn't name. That number
/// comes from the list of tables as it is once cut, but is always
/// behind the newest log. A large value never gets the number of a file that is
/// there (mend.spec.ts shows both).
async function writtenIn(/** @type {string} */ folder) {
  const current = (await readFile(path.join(folder, "CURRENT"), "latin1").catch(orNone(""))).trim();
  const list = /^MANIFEST-\d+$/.test(current) ? await readFile(path.join(folder, current)).catch(orNone(null)) : null;
  const right = list && rightOf(list);
  const named = right ? listed(list.subarray(0, right)) : null;
  const tables = new Set([...(named?.tables.keys() ?? [])].map((at) => Number(at.split("/")[1])));
  const newest = Math.max(0, ...(await readdir(folder)).filter((name) => /^\d+\.log$/.test(name)).map((name) => parseInt(name)));
  return (/** @type {string} */ name) => !/^\d+\.(ldb|sst)$/.test(name) || !(tables.has(parseInt(name)) || parseInt(name) < newest);
}

/// What every table ends with.
const TABLE_ENDS = Buffer.from("57fb808b247547db", "hex");

/// What the list of tables says is stored: each table's size by its level and
/// number, and the numbers of the oldest log still needed and of one before it
/// that is, too. Null where it says
/// something not known here.
function listed(/** @type {Buffer} */ list) {
  const tables = /** @type {Map<string, number>} */ (new Map());
  let log = 0;
  let before = 0;
  for (let at = 0; at < list.length; ) {
    const edit = payloadAt(list, at);
    if (!edit) {
      at += BLOCK - (at % BLOCK);
      continue;
    }
    at = edit.end;
    const { payload } = edit;
    let read = 0;
    const number = () => {
      let is = 0;
      for (let times = 1; read < payload.length; times *= 128) {
        const byte = payload[read++];
        is += (byte & 127) * times;
        if (byte < 128) return is;
      }
      return NaN;
    };
    const skip = () => {
      const long = number();
      read += long;
    };
    while (read < payload.length) {
      const what = number();
      if (what === 1) skip();
      else if (what === 2) log = number();
      else if (what === 9) before = number();
      else if (what === 3 || what === 4) number();
      else if (what === 5) {
        number();
        skip();
      } else if (what === 6) tables.delete(`${number()}/${number()}`);
      else if (what === 7) {
        tables.set(`${number()}/${number()}`, number());
        skip();
        skip();
      } else return null;
    }
    if (read !== payload.length) return null;
  }
  return { tables, log, before };
}

/// The first file that `list` names and `folder` hasn't as it was written: only
/// its size and its end are looked at, as reading all would take too long at
/// each start. Null where all are there.
async function missing(/** @type {string} */ folder, /** @type {Buffer} */ list) {
  const says = listed(list);
  if (!says) return "what the list of tables names";
  const file = (/** @type {string | number} */ number) => String(number).padStart(6, "0");
  if (says.log && !(await isThere(path.join(folder, `${file(says.log)}.log`)))) return `${file(says.log)}.log`;
  for (const [at, size] of says.tables) {
    const name = file(at.split("/")[1]);
    const handle = (await open(path.join(folder, `${name}.ldb`), "r").catch(orNone(null))) ?? (await open(path.join(folder, `${name}.sst`), "r").catch(orNone(null)));
    if (!handle) return `${name}.ldb`;
    try {
      const end = Buffer.alloc(TABLE_ENDS.length);
      if ((await handle.stat()).size !== size || size < end.length) return `${name}.ldb`;
      if ((await handle.read(end, 0, end.length, size - end.length)).bytesRead < end.length) throw unread();
      if (!end.equals(TABLE_ENDS)) return `${name}.ldb`;
    } finally {
      await handle.close();
    }
  }
  return null;
}

/// Of a file that couldn't be read to its end: no damage, but the system's no.
const unread = () => Object.assign(new Error("not read to its end"), { code: "EIO" });

/** @typedef {{ file: string, size: number, mtimeMs: number, until: number }} Cut */

/** What `damaged` read of a file, to end after `until`. */
const cutOf = (/** @type {Omit<Cut, "until">} */ { file, size, mtimeMs }, /** @type {number} */ until) => ({ file, size, mtimeMs, until });

/**
 * What is to be cut of the logs in `folder`, and whether something stored goes
 * with it, or may have (`back`); nothing where all is right. The list of its
 * tables is such a log too. Null where something is damaged otherwise, or
 * missing. What it read is noted in `read`.
 * @returns {Promise<{ cuts: Cut[], back: boolean } | null>}
 */
async function damaged(/** @type {string} */ folder, /** @type {(text: string) => void} */ say, /** @type {string[]} */ read = []) {
  const current = (await readFile(path.join(folder, "CURRENT"), "latin1").catch(orNone(""))).trim();
  // Not as LevelDB leaves it: nothing here is understood.
  const names = await readdir(folder);
  read.push(current, ...names);
  if (!/^MANIFEST-\d+$/.test(current) || !names.includes(current)) {
    // Begun, and nothing stored yet.
    if (names.every((name) => name.startsWith("LO"))) return { cuts: [], back: false };
    say(`moose: what ${path.basename(folder)} is made of isn't as it should be: left as it is`);
    return null;
  }
  const look = async (/** @type {string} */ name) => {
    const file = path.join(folder, name);
    const { mtimeMs, size } = await stat(file);
    const bytes = await readFile(file);
    if (bytes.length < size) throw unread();
    read.push(createHash("sha256").update(bytes).digest("base64"));
    return { file, bytes, size: bytes.length, mtimeMs };
  };
  const list = await look(current);
  const right = rightOf(list.bytes);
  const lacks = right === null ? current : await missing(folder, list.bytes.subarray(0, right));
  if (lacks) {
    say(`moose: ${lacks} in ${path.basename(folder)} is missing or damaged: left as it is`);
    return null;
  }
  const { log: least = 0, before = 0 } = listed(list.bytes) ?? {};
  // LevelDB deletes the others without a look.
  const live = names.filter((name) => /^\d+\.log$/.test(name) && (parseInt(name) >= least || parseInt(name) === before)).sort((a, b) => parseInt(a) - parseInt(b));
  const cuts = /** @type {Cut[]} */ (right === list.size ? [] : [cutOf(list, /** @type {number} */ (right))]);
  let back = false;
  let next = /** @type {bigint | undefined} */ (undefined);
  for (const name of live) {
    const log = await look(name);
    // Goes on where the one before ended: nothing was where that has zeros.
    if (next !== undefined && writeAt(log.bytes, 0)?.number === next) back = false;
    // Nothing is kept behind something that is missing, however whole: one
    // change of the page is several writes.
    /** @type {Awaited<ReturnType<typeof readingOf>>} */
    const is = back ? { until: 0, back } : await readingOf(log.bytes);
    if (is.until < log.size) cuts.push(cutOf(log, is.until));
    ({ back, next } = { next: undefined, ...is });
  }
  return { cuts, back };
}

/**
 * Mends the databases of `profile`, where they need it and nothing has them
 * open. Never throws. Answers for each server by the name of its database
 * (`nameOf`), as one that can't be mended is nothing to the others.
 *
 * `mended`: how many logs were cut; `whole`: nothing damaged was left as it
 * is, else it is kept a second time.
 * `full`: there is no room to keep them a second time, so nothing was changed,
 * and nothing may be opened; `takes`: how many bytes that needs, where known.
 * `later`: something has them open, wrote to them, or they read otherwise from
 * one time to the next; nothing more was changed, and nothing may be opened
 * either. `unread`: the same where the system couldn't read or write something,
 * or the mending went wrong and so did keeping all of it. `anyway` has the names of those the person
 * wants opened all the same after any of these.
 * `only`: the name of the one to look at. `keeps`: the run before met a full
 * disk, after which Chromium may delete also what reads as whole here. So that
 * is kept a second time as well (`copied`), where `leaves` bytes stay free.
 * Where it can't be told what is there, `ANY` has the answer for all.
 * @param {string} profile
 * @param {{ say?: (text: string) => void, opened?: (folder: string) => Promise<boolean | null>, wait?: number, anyway?: Set<string>, only?: string, keeps?: boolean, leaves?: number } & When} [how]
 * @returns {Promise<Map<string, Mended>>}
 */
export async function mendDatabases(profile, { say = console.warn, opened = isOpen, wait = LET_GO_MS, anyway = new Set(), only, keeps = false, leaves = LEAVES, now } = {}) {
  await dropOld(profile, { now }).catch((error) => say(`moose: the copies kept here couldn't be looked at: ${error?.code ?? String(error)}`));
  const said = /** @type {Map<string, Mended>} */ (new Map());
  const names = /** @type {Set<string>} */ (new Set());
  let no = /** @type {Mended | null} */ (null);
  try {
    for (const name of await namesIn(path.join(profile, "IndexedDB"))) names.add(name);
  } catch (error) {
    say(`moose: what is stored here couldn't be looked at: ${/** @type {NodeJS.ErrnoException} */ (error)?.code ?? String(error)}`);
    no = refused(error);
    said.set(ANY, no);
    if (only) names.add(only);
  }
  for (const name of names) {
    if (!name.endsWith(".indexeddb.leveldb") || (only && name !== only)) continue;
    said.set(name, no && !anyway.has(name) ? no : await mendOne(profile, name, { say, opened, wait, anyway: anyway.has(name), keeps, leaves, now }));
  }
  return said;
}

/// In place of a database's name: all of those not named.
export const ANY = "*";
/// The time by this computer's clock; `home`: by the page's own server's, which
/// then counts instead.
/** @typedef {{ now?: number, home?: number }} When */

/** @typedef {{ mended: number, whole?: boolean, copied?: boolean } | { error: "full", takes?: number } | { error: "later" | "unread" }} Mended */

const LATER = /** @type {const} */ ({ error: "later" });

/// What to answer where `error` came of the files: something else has one open,
/// for which Windows says that it isn't allowed, or writes to it, so that a file went
/// as it was read; a full disk; or the system's no.
export const refused = (/** @type {unknown} */ error) =>
  isFull(error)
    ? /** @type {const} */ ({ error: "full" })
    : (process.platform === "win32" ? ["EBUSY", "ENOENT", "EPERM", "EACCES"] : ["EBUSY", "ENOENT"]).includes(/** @type {NodeJS.ErrnoException} */ (error)?.code ?? "")
      ? LATER
      : /** @type {const} */ ({ error: "unread" });

const isFull = (/** @type {unknown} */ error) => ["ENOSPC", "EDQUOT"].includes(/** @type {NodeJS.ErrnoException} */ (error)?.code ?? "");

/// Where Chromium has the large values of the database in `folder`.
const filesOf = (/** @type {string} */ folder) => folder.replace(/\.leveldb$/, ".blob");

/** Whether nothing has `folder` open, or lets go of it in time. */
async function rests(/** @type {string} */ folder, /** @type {typeof isOpen} */ opened, /** @type {number} */ wait) {
  // By the clock, as asking may take longer than the pauses.
  const until = performance.now() + wait;
  let is = await opened(folder);
  while (is && performance.now() < until) {
    await new Promise((resolve) => setTimeout(resolve, 100));
    is = await opened(folder);
  }
  if (is === null) await new Promise((resolve) => setTimeout(resolve, REST_MS));
  return !is;
}

/// Written to the disk before anything else goes on.
async function note(/** @type {string} */ file, says = "") {
  await writeFile(file, says);
  await sync(file);
  await syncFolder(path.dirname(file));
}

/**
 * What is to be done or said yet of a database here.
 * `out`: its account was signed out or deleted here, or shut out from
 * elsewhere, noted before anything of it goes: the mark of its sign-in. The page
 * deletes one that is found with it all the same. True where what is noted can't
 * be read: then the page asks the person. `back`: something that was stored went as this was
 * mended, or may have, and the person hasn't read of it yet; when the copy
 * that has it was made.
 * @typedef {{ out?: string | true, back?: number }} State
 */

/** @returns {Promise<State>} */
async function stateOf(/** @type {string} */ profile, /** @type {string} */ name) {
  const says = await readFile(path.join(profile, STATES, name), "utf8").catch(orNone("{}"));
  try {
    return JSON.parse(says) ?? {};
  } catch {
    // Not as it is written here: it may have said that the account left.
    return { out: true };
  }
}

/// Has `state` be all that is known of the database `name`. The one from before
/// or this, whatever ends the app; that nothing is needs no room.
async function setState(/** @type {string} */ profile, /** @type {string} */ name, /** @type {State} */ state) {
  const file = path.join(profile, STATES, name);
  const says = JSON.stringify(state);
  if (says === "{}") {
    if (!(await isThere(file))) return;
    await rm(file, { force: true });
  } else {
    await mkdir(path.dirname(file), { recursive: true });
    return noteWhole(file, says).catch(async (error) => {
      if (!isFull(error)) throw error;
      // An account that left would be opened again.
      await rm(path.join(profile, STATES, SPARE)).catch(() => Promise.reject(error));
      return noteWhole(file, says);
    });
  }
  await syncFolder(path.dirname(file));
}

/// Keeps a little room for such a note, for when the disk is full.
export async function keepSpare(/** @type {string} */ profile) {
  const file = path.join(profile, STATES, SPARE);
  // One that a full disk cut short gives none.
  if ((await stat(file).catch(orNone(null)))?.size === SPARE_BYTES) return;
  await mkdir(path.dirname(file), { recursive: true });
  await noteWhole(file, Buffer.alloc(SPARE_BYTES, 1)).catch(async (error) => {
    await rm(`${file}.new`, { force: true });
    throw error;
  });
}

/// As `note`: what was there or `says`, whatever ends the app.
async function noteWhole(/** @type {string} */ file, /** @type {string | Buffer} */ says) {
  await writeFile(`${file}.new`, says);
  await sync(`${file}.new`);
  await rename(`${file}.new`, file);
  await syncFolder(path.dirname(file));
}

/// How much is to be free yet once whole databases were kept a second time:
/// else that copy would fill the disk again.
const LEAVES = 100_000_000;

/// How many bytes the files that say what is stored in `folder` have.
async function saysBytes(/** @type {string} */ folder) {
  let size = 0;
  for (const file of await says(folder)) size += (await stat(file)).size;
  return size;
}

/// How many bytes a second copy of all of `folders`, the database's own first,
/// takes: each file is written again, or only what may be written in place where a second name does for the rest.
async function takenBy(/** @type {string} */ profile, /** @type {string[]} */ folders) {
  const tried = path.join(profile, FOLDER, "named");
  await mkdir(path.dirname(tried), { recursive: true });
  await rm(tried, { force: true });
  const names = await link(path.join(folders[0], "CURRENT"), tried).then(() => true, () => false);
  await rm(tried, { force: true });
  const isWritten = await writtenIn(folders[0]);
  let size = 0;
  for (const folder of folders)
    for (const each of await readdir(folder, { recursive: true, withFileTypes: true }).catch(() => []))
      if (each.isFile() && !(names && (folder !== folders[0] || !isWritten(each.name)))) size += (await stat(path.join(each.parentPath, each.name))).size;
  return size;
}
/// Whether the disk has room for that.
async function hasRoomFor(/** @type {string} */ profile, /** @type {string[]} */ folders, /** @type {number} */ leaves) {
  const { bavail, bsize } = await statfs(profile);
  // Unknown on some; then the copy itself finds out.
  return !(bavail >= 0 && bsize > 0) || bavail * bsize - (await takenBy(profile, folders)) >= leaves;
}

/// Keeps the database `name` a second time though nothing in it is damaged;
/// whether it did. Never in the way of the opening: that would be worse than
/// having no copy.
async function keepWhole(
  /** @type {string} */ profile,
  /** @type {string} */ all,
  /** @type {string} */ name,
  /** @type {{ say: (text: string) => void, opened: (folder: string) => Promise<boolean | null>, wait: number, leaves: number, now: number }} */ { say, opened, wait, leaves, now },
) {
  const folder = path.join(all, name);
  try {
    // One of an account that is signed out would be of what is to go.
    if (!(await isThere(path.join(folder, "CURRENT"))) || (await stateOf(profile, name)).out || (await isKeptLately(profile, name, HEALTHY, now))) return false;
    if (!(await rests(folder, opened, wait))) return false;
    if (!(await hasRoomFor(profile, [folder, filesOf(folder)], leaves))) {
      say(`moose: ${name} isn't kept a second time after a full disk: there is too little room`);
      await rmdir(path.join(profile, FOLDER)).catch(() => undefined);
      return false;
    }
    await keepOnce(profile, all, name, "whole", HEALTHY);
    return true;
  } catch (error) {
    say(`moose: ${name} couldn't be kept a second time after a full disk: ${/** @type {NodeJS.ErrnoException} */ (error)?.code ?? String(error)}`);
    return false;
  }
}

/// Keeps in `copy` what Chromium says of the database in `folder` by now.
async function keepTold(/** @type {string} */ folder, /** @type {string} */ copy, /** @type {string} */ when) {
  for (const name of [TOLD, `${TOLD}.old`]) await copyFile(path.join(folder, name), path.join(copy, `${name}.${when}`)).catch(() => undefined);
}

/// What the page at `origin` is to be told at each start: what is known of its
/// database (`State`).
export const toldOf = (/** @type {string} */ profile, /** @type {string} */ origin) => stateOf(profile, nameOf(origin));

/// What `mendDatabases` does, for the database `name`.
async function mendOne(
  /** @type {string} */ profile,
  /** @type {string} */ name,
  /** @type {{ say: (text: string) => void, opened: (folder: string) => Promise<boolean | null>, wait: number, anyway: boolean, keeps: boolean, leaves: number, now?: number }} */ { say, opened, wait, anyway, keeps, leaves, now = Date.now() },
) {
  let mended = 0;
  const all = path.join(profile, "IndexedDB");
  const folder = path.join(all, name);
  const isRight = async () => (await damaged(folder, () => {}))?.cuts.length === 0;
  /** Why some of it stays damaged.
   * @type {"not understood" | "in the way" | null} */
  let stays = null;
  /** What to answer where it is in the way. @type {Mended} */
  let no = LATER;
  /** What of it isn't understood. */
  let why = "";
  let isFullNow = false;
  /** Whether the copy needs the tables, too, whatever that takes. */
  let isWhole = false;
  /** What was noted before this noted that something goes; null where it didn't. @type {State | null} */
  let was = null;
  try {
    if (await isRight()) return { mended, whole: true, ...(keeps && (await keepWhole(profile, all, name, { say, opened, wait, leaves, now })) && { copied: true }) };
    if (!(await rests(folder, opened, wait))) {
      // Perhaps it was only in the middle of a write.
      if (await isRight()) return { mended, whole: true };
      say(`moose: ${name} is damaged, and something has it open: left as it is`);
      stays = "in the way";
    }
    // Looked at again: who had it open may have written to it.
    // And twice: a disk that answers otherwise the second time has told of no
    // damage that is there.
    const look = async () => {
      const read = /** @type {string[]} */ ([]);
      why = "";
      const is = await damaged(folder, (text) => (why = text), read);
      return { is, all: JSON.stringify([is, why, read]) };
    };
    let { is, all: first } = stays ? { is: { cuts: [], back: false }, all: "" } : await look();
    if (!stays && (!is || is.cuts.length > 0)) {
      const second = await look();
      is = second.is;
      if (second.all !== first) {
        say(`moose: ${name} reads otherwise from one time to the next: left as it is`);
        [is, why, stays] = [{ cuts: [], back: false }, "", "in the way"];
      } else if (why) say(why);
    }
    if (!is) stays = "not understood";
    const cuts = inTurn(is?.cuts ?? []);
    // Where the list of tables goes back, LevelDB deletes those it no longer names.
    isWhole = cuts.some(({ file }) => !file.endsWith(".log"));
    const to = cuts.length > 0 ? await keepAll(profile, all, name, isWhole) : "";
    // Before the cut: the page is told of it at whichever start is the next.
    if (is?.back) {
      was = await stateOf(profile, name);
      await setState(profile, name, { ...was, back: (await madeAt(to)) ?? now });
    }
    for (const { file, size, mtimeMs, until } of cuts) {
      const is = await stat(file);
      if (is.size !== size || is.mtimeMs !== mtimeMs || (await opened(folder))) {
        say(`moose: ${name} is written to: left as it is`);
        stays = "in the way";
        break;
      }
      await truncate(file, until);
      mended += 1;
      await sync(file);
      say(`moose: ${path.basename(file)} of ${name} ends after its last whole write: ${size - until} of its ${size} bytes go`);
    }
  } catch (error) {
    const code = /** @type {NodeJS.ErrnoException} */ (error)?.code;
    say(`moose: ${name} couldn't be mended: ${code ?? String(error)}`);
    if (isFull(error)) isFullNow = true;
    // The system's no may be another a moment later; a mistake in here isn't.
    stays = code ? "in the way" : "not understood";
    no = refused(error);
  }
  // Nothing went after all.
  if (was && mended === 0) await setState(profile, name, was).catch(() => undefined);
  const full = async () => {
    const takes = await (isWhole ? takenBy(profile, [folder, filesOf(folder)]) : saysBytes(folder)).catch(() => undefined);
    await rmdir(path.join(profile, FOLDER)).catch(() => undefined);
    return /** @type {const} */ ({ error: "full", ...(takes !== undefined && { takes }) });
  };
  if (isFullNow && !anyway) return full();
  if (!stays) return { mended, whole: true };
  if (stays === "in the way" && !anyway) return no;
  // It is opened as it is, which may be the end of it.
  try {
    if (!anyway && !(await rests(folder, opened, wait))) return LATER;
    isWhole = true;
    if (!why || !(await isKeptLately(profile, name, why, now))) await keepAll(profile, all, name, isWhole, why);
  } catch (error) {
    say(`moose: ${name} couldn't be kept a second time: ${/** @type {NodeJS.ErrnoException} */ (error)?.code ?? String(error)}`);
    if (!anyway) return isFull(error) ? full() : refused(error);
  }
  return { mended, whole: false };
}

/// `cuts`, which has the list of tables first and then the logs from the oldest,
/// in the order they are made in: the newest first, and that list last. What is
/// behind a damage goes before that does, so whoever finds only some of them
/// made still finds the damage and goes on. The other way it would take a log
/// whose beginning is gone for whole.
export const inTurn = (/** @type {Cut[]} */ cuts) => [...cuts].reverse();

/// The name Chromium gives the database of the pages at `origin`.
export function nameOf(/** @type {string} */ origin) {
  const { protocol, hostname, port } = new URL(origin);
  return `${protocol.slice(0, -1)}_${hostname.replaceAll(":", "_")}_${port || 0}.indexeddb.leveldb`;
}

/// Deletes `copy`; whether all of it went. If not, a mark beside it says that
/// it is to go: it holds what opens the account.
async function drop(/** @type {string} */ copy) {
  const mark = () => open(`${copy}${GONE}`, "w").then((file) => file.close());
  await mark().catch(() => undefined);
  try {
    await rm(copy, { recursive: true, force: true, maxRetries: 3 });
  } catch {
    // There may be room for it by now.
    await mark().catch(() => undefined);
    return false;
  }
  await rm(`${copy}${GONE}`, { force: true }).catch(() => undefined);
  return true;
}

/// When `copy` was made; null where it isn't a whole one.
const madeAt = (/** @type {string} */ copy) => /** @type {Promise<number | null>} */ (stat(path.join(copy, WHOLE)).then(({ mtimeMs }) => Math.round(mtimeMs), orNone(null)));

/**
 * That the account was read since a copy was made. How much time went by since
 * is counted from look to look (`counted`): `here` by this computer's clock,
 * `home` by the server's, which alone counts once it is known.
 * @typedef {{ at: number, ms: number }} Count
 * @typedef {{ here: Count, home?: Count }} Since
 */

/** @returns {Promise<Since | null>} */
async function sinceOf(/** @type {string} */ copy) {
  const says = await readFile(path.join(copy, SINCE), "utf8").catch(orNone("null"));
  try {
    const is = JSON.parse(says);
    const counts = (/** @type {any} */ count) => Number.isFinite(count?.at) && Number.isFinite(count.ms);
    return counts(is?.here) && (is.home === undefined || counts(is.home)) ? is : null;
  } catch {
    return null;
  }
}

/// `was` with the time that went by up to `now`. A clock that went back took
/// nothing away, and one that jumped ahead gave `STEP_MS` at most.
const counted = (/** @type {Count | undefined} */ was, /** @type {number} */ now) => ({ at: now, ms: was ? was.ms + Math.min(Math.max(now - was.at, 0), STEP_MS) : 0 });
const countOf = (/** @type {Since} */ { here, home }) => home ?? here;

/**
 * Whether nobody needs a copy any more. This alone decides it, but for one too
 * many (`thinOut`), and what isn't known keeps it. It may go where the person
 * has it deleted, signs out or is shut out, or the account's keys were changed
 * (`asked`); or where the account was read, and `KEPT_MS` were counted since.
 */
export const mayGo = (/** @type {{ asked: boolean, since: Since | null }} */ { asked, since }) => asked || (!!since && countOf(since).ms >= KEPT_MS);

/// Notes in each copy of the database `name` that the account was read, once.
async function noteRead(/** @type {string} */ profile, /** @type {string} */ name, /** @type {number} */ now) {
  for (const copy of await copiesNamed(profile, name)) {
    if ((await madeAt(copy)) !== null && !(await sinceOf(copy))) await noteWhole(path.join(copy, SINCE), JSON.stringify({ here: counted(undefined, now) }));
  }
}

/// `since` with the time that went by, itself where it was looked at just before.
export function aged(/** @type {Since} */ since, /** @type {{ now: number, home?: number }} */ { now, home }) {
  const [clock, at] = home === undefined ? [/** @type {const} */ ("here"), now] : [/** @type {const} */ ("home"), home];
  const gap = at - (since[clock]?.at ?? -Infinity);
  if (gap >= 0 && gap < LOOKS_MS) return since;
  return /** @type {Since} */ ({ ...since, [clock]: counted(since[clock], at) });
}

/// Looks at each copy of the database `name`, and deletes those that may go.
/// `asked`: as for `mayGo`. Answers whether one that is to go is still there.
async function sweep(/** @type {string} */ profile, /** @type {string} */ name, /** @type {{ now: number, home?: number }} */ when, asked = false) {
  let isLeft = false;
  for (const copy of [...(await copiesNamed(profile, name)), ...(asked ? await goingOf(profile, name) : [])]) {
    try {
      const since = asked ? null : await sinceOf(copy);
      const is = since && aged(since, when);
      if (is !== since) await noteWhole(path.join(copy, SINCE), JSON.stringify(is));
      if (mayGo({ asked, since: is }) && !(await drop(copy))) isLeft = true;
    } catch {
      // It isn't known whether it may.
    }
  }
  return isLeft;
}

/// The database that something in `Mended` is a copy of.
const ofWhich = (/** @type {string} */ copy) => /^.*?\.indexeddb\.leveldb(?=\.|$)/.exec(copy)?.[0];

/// Deletes the copies in `profile` that nobody needs any more (`mayGo`), and
/// what is to go and couldn't before.
export async function dropOld(/** @type {string} */ profile, /** @type {When} */ { now = Date.now() } = {}) {
  const at = path.join(profile, FOLDER);
  const all = await namesIn(at);
  for (const name of all) {
    if (name.endsWith(GONE)) await drop(path.join(at, name.slice(0, -GONE.length)));
    // Cut short as it was made.
    else if (name.endsWith(".new")) await rm(path.join(at, name), { recursive: true, force: true }).catch(() => undefined);
  }
  for (const name of new Set(all.map(ofWhich))) if (name) await sweep(profile, name, { now }).catch(() => undefined);
  if (all.length > 0) await rmdir(at).catch(() => undefined);
}

/// The copies of the database `name`, but those that are to go.
async function copiesNamed(/** @type {string} */ profile, /** @type {string} */ name) {
  const all = await namesIn(path.join(profile, FOLDER));
  return all.filter((each) => ofWhich(each) === name && !each.endsWith(GONE) && !each.endsWith(".new") && !all.includes(each + GONE)).map((each) => path.join(profile, FOLDER, each));
}

/// Those that are to go and are still there.
async function goingOf(/** @type {string} */ profile, /** @type {string} */ name) {
  const all = await namesIn(path.join(profile, FOLDER));
  return all.filter((each) => ofWhich(each) === name && all.includes(each + GONE)).map((each) => path.join(profile, FOLDER, each));
}

/// Where the copies of what the page at `origin` stored are, and when the
/// newest was `made`; null where none is. `until`: before when not all of them
/// go by themselves, where that is known. `healthy`: none is of anything
/// damaged. `going`: one is to go and couldn't be deleted.
export async function keptOf(/** @type {string} */ profile, /** @type {string} */ origin) {
  const name = nameOf(origin);
  let newest = 0;
  let until = 0;
  let healthy = true;
  for (const copy of await copiesNamed(profile, name)) {
    const made = await madeAt(copy);
    if (made === null) continue;
    newest = Math.max(newest, made);
    healthy &&= (await whyOf(copy)) === HEALTHY;
    const since = await sinceOf(copy);
    until = Math.max(until, since ? countOf(since).at + KEPT_MS - countOf(since).ms : Infinity);
  }
  const going = (await goingOf(profile, name)).length > 0;
  if (newest === 0 && !going) return null;
  return { kept: path.join(profile, FOLDER), ...(newest > 0 && { made: newest, ...(until < Infinity && { until }), ...(healthy && { healthy }) }), ...(going && { going }) };
}

/// What the page at `origin` says of the second copy of its databases; another
/// server's stays until its own does.
/// "over": the account opened, its messages too, or one that was signed out was
/// found and is deleted again.
/// "told": the person has read that something went, `back`: as this start or an
/// earlier one said it (`State`). What went since is still to be said.
/// "lost": the account can't be read.
/// "new": the same, and what is there is nobody's: it is deleted next, or a new
/// account stored. To be waited for before that.
/// "leaves": the account, whose sign-in has the mark `sign`, is to go. Noted
/// before anything of it goes, and nothing is deleted yet. "stays": it isn't, after all.
/// "gone": the account of the mark `sign` is signed out, deleted or shut out here,
/// or was found again after that. Noted first, beside the databases, as what is stored in
/// them may be damaged just then.
/// "drop": they have the copies deleted and nothing else, or changed the
/// account's keys: it counts as signed in as before.
/// "time": what `home` the server's clock says.
/// Answers with "lost" and "new" where the copies are, if there are any, and
/// with "gone" and "drop" if one couldn't be deleted: that is tried
/// again at each start.
export async function tellMended(/** @type {string} */ profile, /** @type {string} */ origin, /** @type {"over" | "told" | "lost" | "new" | "leaves" | "stays" | "gone" | "drop" | "time"} */ what, /** @type {When & { back?: number, sign?: string }} */ { now = Date.now(), home, back: read, sign } = {}) {
  const name = nameOf(origin);
  const at = path.join(profile, FOLDER);
  if ((what === "leaves" || what === "gone") && !sign) throw new Error("Whose account that is wasn't said.");
  if (what === "leaves" || what === "stays") {
    const { out, ...more } = await stateOf(profile, name).catch((error) => {
      if (what === "stays") throw error;
      return /** @type {State} */ ({});
    });
    if (what === "leaves") await setState(profile, name, { ...more, out: sign });
    else if (out) await setState(profile, name, more);
    return null;
  }
  if (what === "gone" || what === "drop") {
    const out = /** @type {State} */ ({ out: sign });
    // A full disk may have room for it only once the copies are gone.
    const noted = what === "drop" || (await setState(profile, name, out).then(() => true, () => false));
    const isLeft = await sweep(profile, name, { now }, true);
    if (!noted) await setState(profile, name, out);
    // Only once nothing is left in it.
    await rmdir(at).catch(() => undefined);
    return isLeft ? at : null;
  }
  if (what === "time") {
    if (home !== undefined && Number.isFinite(home)) await sweep(profile, name, { now, home });
    return null;
  }
  if (what === "over") await noteRead(profile, name, now);
  if (what === "told") {
    const { back, ...more } = await stateOf(profile, name);
    if (back && back === read) await setState(profile, name, more);
  }
  if (what === "new") await setState(profile, name, {});
  if (what !== "lost" && what !== "new") return null;
  let kept = null;
  for (const copy of await copiesNamed(profile, name)) {
    // One cut short holds nothing.
    if ((await madeAt(copy)) === null) continue;
    kept = at;
    await keepTold(path.join(profile, "IndexedDB", name), copy, "lost");
  }
  return kept;
}
