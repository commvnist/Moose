// @ts-check
// A new AppImage is started once before it takes the old one's place
// (docs/adr/0019-updates-that-install-themselves.md): beside it, unseen, and
// in an empty folder of its own, so that it can change nothing of what the
// person has. Only one that got as far as a page to show is put in place.

import { spawn } from "node:child_process";
import { writeFileSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { setTimeout as later } from "node:timers/promises";
import path from "node:path";

/** What the folders it is tried in begin with. */
export const TRY = "try-";
/** Followed by the folder in which the app says that it runs. Every later version must go on knowing it. */
export const TRY_ARG = "--try=";
/** The file in that folder with the version that ran. */
export const RAN = "ran";
/// The app starts in a second; a computer that is just waking up may take many.
const LONGEST_MS = 60_000;
/// After this it ends by itself, where whoever started it is gone.
const OWN_MS = LONGEST_MS + 15_000;
/// How long it may take to end by itself afterwards, and then once it is told to.
const END_MS = 5_000;
const TOLD_MS = 3_000;

/** The folder this start of the app is to be tried in, or null. */
export const triedIn = (/** @type {string[]} */ argv) => argv.find((one) => one.startsWith(TRY_ARG))?.slice(TRY_ARG.length) || null;

/** The app as it is started only to be tried: `ready` opens its first page, and calls `runs` once that can be shown, or `fails`. It ends in any case, with 0 only where it could say that it runs.
 * @param {string} folder
 * @param {{ version: string, ready: (runs: () => void, fails: (why: unknown) => void) => Promise<void>, end: (code: number) => void, within?: number }} own
 */
export async function tried(folder, { version, ready, end, within = OWN_MS }) {
  let over = false;
  const ends = (/** @type {number} */ code) => {
    if (over) return;
    over = true;
    clearTimeout(late);
    end(code);
  };
  const fails = (/** @type {unknown} */ why) => {
    if (!over) console.error(`doesn't run: ${why}`);
    ends(1);
  };
  const late = setTimeout(() => fails("it took too long"), within);
  const runs = () => {
    try {
      writeFileSync(path.join(folder, RAN), version);
      ends(0);
    } catch (error) {
      fails(error);
    }
  };
  await ready(runs, fails).catch(fails);
}

/// Another ended it, as the system does when the memory runs out or the person logs out.
const ENDED = ["SIGHUP", "SIGINT", "SIGKILL", "SIGTERM"];

/** How the app at `file` starts here as `version`: "runs", "fails", "late" where
 * it had said nothing in time, or "untried". That is where it ended as if
 * all were well without a word, which this app never does: something else took
 * the start over, or kept it from being one. Nothing of it is left afterwards.
 * @param {string} file
 * @param {{ version: string, dir: string, args?: string[], within?: number, ended?: AbortSignal }} how `dir`: where its folder is made; `ended`: gives it up
 * @returns {Promise<"runs" | "fails" | "late" | "untried">}
 */
export async function starts(file, { version, dir, args = [], within = LONGEST_MS, ended }) {
  const home = await mkdtemp(path.join(dir, TRY));
  // The system's key store isn't asked: it may want a password for a program
  // it doesn't know. Nor does AppImageLauncher, which takes over the start of
  // every AppImage, ask what to do with this one.
  const running = spawn(file, [...args, "--password-store=basic", `${TRY_ARG}${home}`], { detached: true, stdio: "ignore", env: { ...process.env, APPIMAGELAUNCHER_DISABLE: "1" } });
  let over = false;
  let ownFault = true;
  running.once("error", () => (over = true));
  running.once("exit", (code, signal) => {
    over = true;
    ownFault = code !== 0 && !ENDED.includes(signal ?? "");
  });
  /// To it and all it started, as it leads a group of its own. False once none of them is left.
  const all = (/** @type {NodeJS.Signals | 0} */ signal) => {
    try {
      return !!running.pid && process.kill(-running.pid, signal);
    } catch {
      return false;
    }
  };
  const kill = () => all("SIGKILL");
  process.once("exit", kill);
  const said = async () => await readFile(path.join(home, RAN), "utf8").catch(() => "");
  try {
    const last = performance.now() + within;
    let ran = "";
    while (!ran && !over && !ended?.aborted && performance.now() < last) {
      await later(100);
      ran = await said();
    }
    for (const end = performance.now() + END_MS; ran && !over && performance.now() < end; ) await later(50);
    if (over) ran = await said();
    if (ran === version) return "runs";
    if (ran || (over && ownFault)) return "fails";
    return over || ended?.aborted ? "untried" : "late";
  } finally {
    // Told first: what holds an AppImage's files open takes them away again then.
    all("SIGTERM");
    for (const end = performance.now() + TOLD_MS; all(0) && performance.now() < end; ) await later(50);
    kill();
    process.off("exit", kill);
    await rm(home, { force: true, recursive: true, maxRetries: 5 }).catch(() => {});
  }
}
