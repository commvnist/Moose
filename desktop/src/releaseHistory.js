// @ts-check
// The list of all releases, which each of them brings as RELEASES, and what
// this computer remembers of it. So a release made for one victim alone shows:
// either the next one doesn't go on from it, or nobody else has it. The format
// is told in docs/releases.md. moose-host (crates/host/src/release/history.rs)
// and the Android app (ReleaseHistory.java) take and refuse the same: change all
// three. They are tested with one file, crates/host/src/release/kept/reader-cases.tsv.

import { createHash } from "node:crypto";
import { isNewer } from "./update.js";

/** A release and all before it, its own line the last. `hashes` are of each line, and of the one they begin with.
 * @typedef {{ lines: { version: string, sums: string }[], hashes: string[] }} History */
/** The number of the newest line that was seen, and the sums of some before it, the newest last.
 * @typedef {{ number: number, hashes: string[] }} Known */
/** The number of the line from which a release's list and what is known part, and the sums of both.
 * @typedef {{ number: number, here: string, there: string }} Fork */

export const LIST = "RELEASES";
const BEGIN = "Moose releases, oldest first: number, version, date, SHA-256 of its SHA256SUMS, SHA-256 of the line before";
/// So many of the newest lines are remembered. A release that was taken back
/// leaves one before it as the newest, and that one is no stranger.
const REMEMBERED = 20;
const LONGEST = 1_000_000;
const VERSION = "(?:(?:0|[1-9][0-9]{0,5})\\.){2}(?:0|[1-9][0-9]{0,5})";
const DAY = "[0-9]{4}-[0-9]{2}-[0-9]{2}";
const LINE = new RegExp(`^([1-9][0-9]*) (${VERSION}) ${DAY} ([0-9a-f]{64}) ([0-9a-f]{64})$`);
const SAYS = new RegExp(`^Moose v(${VERSION})$`);
const DATE = new RegExp(`^date (${DAY})$`);

/// Of a line with its end.
const hashOf = (/** @type {string} */ line) => createHash("sha256").update(`${line}\n`).digest("hex");

/** What a release brings of its history: its RELEASE, the list beside it, and
 * the SHA-256 of its SHA256SUMS. Null where one of them isn't as it should be.
 * @returns {History | null}
 */
export function readHistory(/** @type {string} */ about, /** @type {string} */ list, /** @type {string} */ sums) {
  if (list.length > LONGEST) return null;
  const [first, ...said] = about.split("\n");
  const version = SAYS.exec(first)?.[1];
  const dates = said.filter((line) => line.startsWith("date "));
  const day = dates.length === 1 && DATE.exec(dates[0])?.[1];
  const [begin, ...rest] = list.split("\n");
  // After the last line's end there is nothing.
  if (!version || !day || begin !== BEGIN || rest.pop() !== "") return null;
  /** @type {History} */
  const history = { lines: [], hashes: [hashOf(begin)] };
  for (const line of rest) {
    const [, number, its, sum, before] = LINE.exec(line) ?? [];
    if (!number || number !== String(history.hashes.length) || before !== history.hashes.at(-1)) return null;
    history.lines.push({ version: its, sums: sum });
    history.hashes.push(hashOf(line));
  }
  const end = `${rest.length} ${history.hashes.at(-1)}`;
  const ends = said.filter((line) => line.startsWith("log "));
  if (ends.length !== 1 || ends[0] !== `log ${end}`) return null;
  const own = `${rest.length + 1} ${version} ${day} ${sums} ${history.hashes.at(-1)}`;
  history.lines.push({ version, sums });
  history.hashes.push(hashOf(own));
  return history;
}

/** Where a release hides what is known: null if all of that is in its list, or
 * it is itself among what is known.
 * @returns {Fork | null}
 */
export function hidesIn(/** @type {History} */ { hashes }, /** @type {Known | null} */ known) {
  if (!known) return null;
  const last = hashes.length - 1;
  const number = Math.min(last, known.number);
  const here = known.hashes.at(number - known.number - 1);
  // From before all that is remembered.
  if (here === undefined) return { number: known.number, here: known.hashes.at(-1) ?? "", there: hashes[last] };
  return here === hashes[number] ? null : { number, here, there: hashes[number] };
}

/** What is known once a release was seen that goes on from what was.
 * @returns {Known}
 */
export function knownAfter(/** @type {History} */ { hashes }, /** @type {Known | null} */ known) {
  const number = hashes.length - 1;
  return known && known.number >= number ? known : { number, hashes: hashes.slice(-REMEMBERED) };
}

/** Whether a release is this one or one before it; without its `sums`, by its
 * version alone. One older than the list itself can't be told, and counts as one.
 */
export function isIn(/** @type {History} */ { lines }, /** @type {string} */ version, /** @type {string | null} */ sums) {
  return isNewer(lines[0].version, version) || lines.some((one) => one.version === version && (sums === null || one.sums === sums));
}
