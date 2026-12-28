// LevelDB's logs as its own code writes and reads them, for the tests of the
// mending. A writer begins where the file ends (log_writer.cc).

import { readFileSync } from "node:fs";
import { checksum } from "../src/mend.js";

const BLOCK = 32_768;

/** `log`, and `records` behind it as LevelDB lays them. `skew`: how many bytes
 * more the writer takes for written than are there. */
export function laid(/** @type {Buffer} */ log, /** @type {Buffer[]} */ records, skew = 0) {
  const parts = [log];
  let at = log.length + skew;
  const add = (/** @type {Buffer} */ b) => (parts.push(b), (at += b.length));
  for (const record of records) {
    let left = record.length;
    let first = true;
    do {
      const room = BLOCK - (at % BLOCK);
      if (room < 7) {
        add(Buffer.alloc(room));
        continue;
      }
      const now = Math.min(left, room - 7);
      const part = Buffer.alloc(7 + now);
      record.copy(part, 7, record.length - left);
      left -= now;
      part.writeUInt16LE(now, 4);
      part[6] = first ? (left ? 2 : 1) : left ? 3 : 4;
      part.writeUInt32LE(checksum(part.subarray(6)), 0);
      add(part);
      first = false;
    } while (left || first);
  }
  return Buffer.concat(parts);
}

/** A write as LevelDB numbers it, of "number:changes:bytes". */
export function write(/** @type {string} */ text) {
  const [number, changes, bytes] = text.split(":").map(Number);
  const record = Buffer.alloc(bytes, number);
  record.writeBigUInt64LE(BigInt(number));
  record.writeUInt32LE(changes, 8);
  // The first is one that stores something.
  if (bytes > 12) record[12] = 1;
  return record;
}

/** A table: only its end is looked at. */
export const TABLE = Buffer.concat([Buffer.from("a table"), Buffer.from("57fb808b247547db", "hex")]);

const edit = (/** @type {number} */ size) => Buffer.concat([Buffer.from([5, 1, size]), Buffer.alloc(size, 5)]);

/** The list of tables as LevelDB begins it, naming one and the log, and then what changes nothing, of these sizes. */
export const listOf = (/** @type {number[]} */ sizes) =>
  laid(Buffer.alloc(0), [
    Buffer.from([1, 3, 97, 98, 99, 2, 7, 9, 0, 3, 8, 4, 0x80, 1, 7, 0, 4, 9, 1, 97, 1, 98, 6, 0, 4, 7, 0, 5, TABLE.length, 1, 97, 1, 98]),
    ...sizes.map(edit),
  ]);

/** A log made as a case says, behind what is in `log`. */
export function made(/** @type {string} */ how, /** @type {Buffer} */ log = Buffer.alloc(0)) {
  log = Buffer.from(log);
  let skew = 0;
  for (const step of how.split(";")) {
    const [word, ...numbers] = step.trim().split(" ");
    const n = numbers.map(Number);
    if (word !== "writes" && word !== "fails") skew = 0;
    if (word === "list") log = listOf(n);
    else if (word === "edits") log = laid(log, n.map(edit));
    else if (word === "writes") log = laid(log, numbers.map(write), skew);
    else if (word === "fails") {
      const [from, is] = [log.length + skew, laid(log, [write(numbers[0])], skew)];
      const got = Number(numbers[1]);
      // The part it failed in counts as written.
      const to = Math.min(from + is.length - log.length, (Math.floor((from + got) / BLOCK) + 1) * BLOCK);
      log = is.subarray(0, log.length + got);
      skew = to - log.length;
    } else if (word === "holds") {
      const [what, at, ...others] = numbers;
      const value = write(what);
      laid(Buffer.alloc(0), others.map(write)).copy(value, Number(at));
      log = laid(log, [value]);
    } else if (word === "cut") log = log.subarray(0, n[0]);
    else if (word === "drop") log = Buffer.concat([log.subarray(0, n[0]), log.subarray(n[1])]);
    else if (word === "fill") log.fill(n[2], n[0], n[1]);
    else if (word === "foreign") for (let at = n[0], x = n[2]; at < n[1]; at++) log[at] = x = (x * 48_271) % 2_147_483_647;
    else if (word === "copy") log.copy(log, n[0], n[1], n[1] + n[2]);
    else if (word === "turn") log[n[0]] ^= 1 << n[1];
    else if (word === "zeros") log = Buffer.concat([log, Buffer.alloc(n[0])]);
    else throw new Error(step);
  }
  return log;
}

/** What is in a column for each log, from the oldest. */
export const parted = (/** @type {string} */ column) => column.split("//").map((part) => part.trim());

export const linesOf = (/** @type {string} */ file) =>
  readFileSync(new URL(file, import.meta.url), "utf8")
    .split(/\r?\n/)
    .filter((line) => line && !line.startsWith("#"))
    .map((line) => line.split("|").map((part) => part.trim()));

/// What LevelDB makes of `log` as it opens it: the writes in it, and whether it
/// takes it for damaged. An end that isn't whole is none to it.
export function opened(/** @type {Buffer} */ log) {
  const all = /** @type {Buffer[]} */ ([]);
  const parts = /** @type {Buffer[]} */ ([]);
  for (let at = 0; ; ) {
    const block = at + BLOCK - (at % BLOCK);
    const end = Math.min(block, log.length);
    if (end - at < 7) {
      if (block > log.length) return { all, damaged: false };
      at = block;
      continue;
    }
    const [length, kind] = [log.readUInt16LE(at + 4), log[at + 6]];
    if (at + 7 + length > end) return { all, damaged: block <= log.length };
    if (!kind && !length) {
      if (parts.length > 0) return { all, damaged: true };
      at = block;
      continue;
    }
    if (checksum(log.subarray(at + 6, at + 7 + length)) !== log.readUInt32LE(at) || kind > 2 !== parts.length > 0) return { all, damaged: true };
    parts.push(log.subarray(at + 7, at + 7 + length));
    at += 7 + length;
    if (kind === 1 || kind === 4) all.push(Buffer.concat(parts.splice(0)));
  }
}
