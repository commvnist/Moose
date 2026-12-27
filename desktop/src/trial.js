// @ts-check
// A new AppImage is started once before it takes the old one's place
// (docs/adr/0019-updates-that-install-themselves.md): beside it, unseen, and
// in an empty folder of its own, so that it can change nothing of what the
// person has. Only one that got as far as a page to show is put in place.

import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { setTimeout as later } from "node:timers/promises";
import path from "node:path";

/** Followed by the folder in which the app says that it runs. Every later version must go on knowing it. */
export const TRY_ARG = "--try=";
/** The file in that folder with the version that ran. */
export const RAN = "ran";
/// The app starts in a second; a computer that is just waking up may take many.
const LONGEST_MS = 60_000;
/// How long it may take to end by itself afterwards, and then once it is told to.
const END_MS = 5_000;
const TOLD_MS = 3_000;

/** The folder this start of the app is to be tried in, or null. */
export const triedIn = (/** @type {string[]} */ argv) => argv.find((one) => one.startsWith(TRY_ARG))?.slice(TRY_ARG.length) || null;

/** Whether the app at `file` starts here as `version`. Nothing of it is left afterwards.
 * @param {string} file
 * @param {{ version: string, dir: string, args?: string[], within?: number, ended?: AbortSignal }} how `dir`: where its folder is made; `ended`: gives it up
 */
export async function starts(file, { version, dir, args = [], within = LONGEST_MS, ended }) {
  const home = await mkdtemp(path.join(dir, "try-"));
  // The system's key store isn't asked: it may want a password for a program it doesn't know.
  const running = spawn(file, [...args, "--password-store=basic", `${TRY_ARG}${home}`], { detached: true, stdio: "ignore" });
  let over = false;
  running.once("error", () => (over = true));
  running.once("exit", () => (over = true));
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
  const said = async () => (await readFile(path.join(home, RAN), "utf8").catch(() => "")) === version;
  try {
    const last = performance.now() + within;
    let ran = false;
    while (!ran && !over && !ended?.aborted && performance.now() < last) {
      await later(100);
      ran = await said();
    }
    for (const end = performance.now() + END_MS; ran && !over && performance.now() < end; ) await later(50);
    return ran || (over && (await said()));
  } finally {
    // Told first: what holds an AppImage's files open takes them away again then.
    all("SIGTERM");
    for (const end = performance.now() + TOLD_MS; all(0) && performance.now() < end; ) await later(50);
    kill();
    process.off("exit", kill);
    await rm(home, { force: true, recursive: true, maxRetries: 5 }).catch(() => {});
  }
}
