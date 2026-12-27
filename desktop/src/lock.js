// @ts-check
// Why the app can't be the only one, though no other runs: a start that ends
// for it would do so without a word. Chromium keeps in the app's folder that
// it is open (process_singleton_posix.cc): SingletonLock is a link that names
// the process, SingletonSocket one to where it listens. One of another
// computer, or of one that is gone, it replaces by itself; anything that is no
// link it takes for an app that runs.

import { lstatSync, readFileSync, readlinkSync, rmdirSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import path from "node:path";

/** Whether the app may write in `folder`. Only trying tells: Windows says yes
 * of any folder that isn't marked read-only, whatever its permissions. */
export function mayWrite(/** @type {string} */ folder) {
  const own = path.join(folder, `may-write-${process.pid}.tmp`);
  try {
    writeFileSync(own, "", { flag: "wx" });
  } catch {
    return false;
  }
  rmSync(own, { force: true });
  return true;
}

/** The sockets something listens at here, or null where the system doesn't say. */
const listening = () => {
  try {
    return readFileSync("/proc/net/unix", "utf8").split("\n").flatMap((line) => line.split(" ").at(-1) || []);
  } catch {
    return null;
  }
};

/** What stands in the place of the app's lock in `folder` and isn't one, or
 * null. `gone`: it was empty and no other instance runs for certain, so it was taken away.
 * @param {string} folder
 * @returns {{ thing: string, gone: boolean } | null}
 */
export function inLocksPlace(folder, sockets = listening()) {
  const thing = path.join(folder, "SingletonLock");
  let gone = false;
  try {
    const is = lstatSync(thing);
    if (is.isSymbolicLink()) return null;
    let at = "";
    try {
      at = readlinkSync(path.join(folder, "SingletonSocket"));
    } catch {
      // None was ever there, or it ended as it should.
    }
    if (sockets && !(at && sockets.includes(at))) {
      // A folder with something in it stays, as rmdir refuses that.
      if (is.isDirectory()) rmdirSync(thing), (gone = true);
      else if (is.isFile() && is.size === 0) unlinkSync(thing), (gone = true);
    }
  } catch (error) {
    if (/** @type {NodeJS.ErrnoException} */ (error).code === "ENOENT") return null;
    // It stays, and the person is told.
  }
  return { thing, gone };
}
