// @ts-check
// Updates that install themselves (docs/adr/0019-updates-that-install-themselves.md).
// A release is taken only from the project's releases page, signed with a
// key the app carries, newer than what runs, and once this computer has
// seen it there, unchanged, for three days: time in which a release that
// shouldn't have been can be taken back. The Android app's native side has
// a Java twin (android/native/.../Releases.java; change both).

import { createHash } from "node:crypto";
import { closeSync, createReadStream, existsSync, fsyncSync, openSync, renameSync, writeSync } from "node:fs";
import { chmod, copyFile, mkdir, open, readdir, readFile, rename, rm, stat, statfs, writeFile } from "node:fs/promises";
import path from "node:path";
import { TRY } from "./trial.js";
import { isNewer } from "./update.js";
import { listOf, signedBy, withinLimit } from "./webcheck.js";

const DAY_MS = 24 * 3600_000;
/// Taken off the wait, so that a look a little early on the last day doesn't
/// cost another.
const EARLY_MS = 2 * 3600_000;
/// More than come out in the time one waits.
const KEPT = 20;
/// Far more than an installer has (about 110 MB), and room to grow.
const LARGEST = 400_000_000;
/// How long it may take to come, on a slow line too: 110 MB at 5 kB a second.
/// One that stands still is given up long before (main.js `askFor`).
export const FILE_MS = 6 * 3600_000;

/** A release that waits: the SHA-256 of its list of files, and how long it was seen there, last at `at`.
 * @typedef {{ version: string, sums: string, urgent: boolean, waited: number, at: number }} Waiting */
/** A file that is here and checked, ready to be put in place.
 * @typedef {{ version: string, sums: string, file: string, hash: string }} Ready */
/** What is kept from one look to the next. `auto` is null until the person has chosen; `trying` is written before a version is put in place, `hidden` whether the app was in the tray then. `asked`: the version with which the person was last asked for `auto`; `offered`: the one they were last asked when to install. `late`: the version that came to nothing as the app started (trial.js) or was cut short, and how often; 0.17.1 passes over it.
 * @typedef {{ auto: boolean | null, waiting: Waiting[], ready: Ready | null, trying: string | null, hidden: boolean, failed: string | null, asked: string | null, offered: string | null, late: { version: string, times: number } | null }} Kept */
/** What the releases page says of one version: its list, "gone", or null for no answer that counts.
 * @typedef {{ sums: string, urgent: boolean } | "gone" | null} Said */

/** @returns {Kept} */
export const nothingKept = () => ({ auto: null, waiting: [], ready: null, trying: null, hidden: false, failed: null, asked: null, offered: null, late: null });

/// So often a version is tried as the app starts, which holds that back; then the person is asked.
const STARTS = 2;
/** Whether the version that is ready had its tries at the app's start. @param {Kept} kept */
export const triedOften = ({ ready, late }) => !!ready && late?.version === ready.version && late.times >= STARTS;
/** Whether it isn't tried by itself at all any more: it was cut short once more after that, and may be what takes the computer down. @param {Kept} kept */
export const cutAgain = ({ ready, late }) => !!ready && late?.version === ready.version && late.times > STARTS;

/** The versions that wait after a look at `now`. Every one is asked for: one
 * taken back goes, one whose files changed waits from the start, and one
 * without an answer gets no time for it. Between two looks at most a day
 * counts, so no clock set forward makes a release due at once.
 * @param {Waiting[]} waiting
 * @param {{ now: number, current: string, newest: string, ask: (version: string) => Promise<Said> }} at
 */
export async function look(waiting, { now, current, newest, ask }) {
  /** @type {Waiting[]} */
  const kept = [];
  for (const one of waiting) {
    if (!isNewer(one.version, current)) continue;
    const said = await ask(one.version);
    if (said === "gone") continue;
    if (!said) kept.push(one);
    else if (said.sums !== one.sums) kept.push({ version: one.version, ...said, waited: 0, at: now });
    else kept.push({ ...one, waited: one.waited + Math.min(Math.max(now - one.at, 0), DAY_MS), at: now });
  }
  if (isNewer(newest, current) && !kept.some((one) => one.version === newest)) {
    const said = await ask(newest);
    if (said && said !== "gone") kept.push({ version: newest, ...said, waited: 0, at: now });
  }
  return kept.sort((a, b) => (isNewer(a.version, b.version) ? -1 : 1)).slice(0, KEPT);
}

/** The newest version that has waited long enough and is newer than the last
 * that failed.
 * @param {Waiting[]} waiting
 * @param {string | null} failed
 */
export function due(waiting, failed) {
  const its = waiting.filter(({ version, urgent, waited }) => waited >= (urgent ? 1 : 3) * DAY_MS - EARLY_MS && (!failed || isNewer(version, failed)));
  return its.reduce((/** @type {Waiting | null} */ best, one) => (best && isNewer(best.version, one.version) ? best : one), null);
}

/** What the person is to be told or asked about updates, or null. `failed`:
 * the version that couldn't be installed. `asks`: each one is installed only
 * once they said when; else only one that came to nothing at the app's start.
 * @param {Kept} kept
 * @param {{ failed: string | null, asks: boolean }} now
 * @returns {{ what: "failed" | "choose" | "tell" | "ready", version: string } | null}
 */
export function toSay(kept, { failed, asks }) {
  const { auto, waiting, ready, asked, offered } = kept;
  if (failed) return { what: "failed", version: failed };
  const newest = waiting[0]?.version;
  if (auto === null) return newest && newest !== asked ? { what: "choose", version: newest } : null;
  if (!auto) return newest ? { what: "tell", version: newest } : null;
  return (asks || triedOften(kept)) && ready && ready.version !== offered ? { what: "ready", version: ready.version } : null;
}

/** The first of `folders` whose drive hasn't `bytes` free, or null. One that can't be asked counts as having them. */
export async function withoutRoom(/** @type {string[]} */ folders, /** @type {number} */ bytes) {
  for (const folder of folders) {
    const room = await statfs(folder).then(
      ({ bavail, bsize }) => bavail * bsize,
      () => Infinity,
    );
    if (room < bytes) return folder;
  }
  return null;
}

/** The folder it names has no room for an update. */
export class NoRoom extends Error {
  constructor(/** @type {string} */ folder) {
    super(`no room in ${folder}`);
    this.folder = folder;
  }
}

/** The arguments the app starts again with: its switches (--no-sandbox, say), without a link it was opened with. */
export const argsAgain = (/** @type {string[]} */ argv) => [...argv.slice(1).filter((one) => one.startsWith("--") && one !== UPDATED_ARG), UPDATED_ARG];

/** The file of a release that updates this app, or null where the app only
 * tells of new versions: from a .deb (root's), on macOS (unsigned there),
 * and on other processors than releases are built for.
 * @param {{ platform: string, arch: string, appImage?: string, appDir?: string, resources: string }} here
 */
export function ownFile({ platform, arch, appImage, appDir, resources }) {
  if (arch !== "x64") return null;
  if (platform === "win32") return "moose-windows-x64.exe";
  // Both are set by the AppImage's own start; another program's may have been handed on.
  if (platform === "linux" && appImage && appDir && resources.startsWith(`${appDir}${path.sep}`)) return "moose-linux-x64.AppImage";
  return null;
}

/** The app's own updates, kept in `dir`. `get` fetches a file of a release,
 * giving its parts to `take`, and answers the status; it fails once `ended`.
 */
export class Installs {
  /** @type {Kept} */
  kept = nothingKept();
  #busy = false;
  /// The hash of the version that was to be put in place when the app last ended.
  /** @type {string | null} */
  #tried = null;
  /// Ends with what is under way.
  #done = Promise.resolve();
  /// Ends what is under way before it is done.
  #ending = new AbortController();
  /// The version whose file is on its way, and the one the person waits for.
  /** @type {string | null} */
  #coming = null;
  /** @type {string | null} */
  #asked = null;

  /** @param {{
   *   dir: string, name: string, current: string,
   *   signers: () => Promise<string>,
   *   newest: () => Promise<string | null>,
   *   get: (version: string, file: string, take: (part: Uint8Array) => void, ended: AbortSignal) => Promise<number>,
   *   now?: () => number,
   *   room?: (folder: string) => Promise<string | null>,
   * }} io */
  constructor(io) {
    this.io = { now: Date.now, room: (/** @type {string} */ folder) => withoutRoom([folder], LARGEST), ...io };
    this.#state = path.join(io.dir, "updates.json");
  }
  #state;

  /** Reads what was kept, and works out how the last try went: true where a
   * version was to be put in place and isn't what runs. Never throws: with
   * a full disk, or a folder it can't write to, the app opens all the same.
   * `own`: the AppImage that runs. As long as it is the old one the try was
   * only cut short, by a power cut or a disk that hung: that says nothing
   * about the version, which stays ready. One that doesn't start is marked by
   * `failed`. On Windows nothing tells the two apart. */
  async open(/** @type {string | undefined} */ own = undefined) {
    try {
      this.kept = readKept(JSON.parse(await readFile(this.#state, "utf8")));
    } catch (error) {
      if (/** @type {NodeJS.ErrnoException} */ (error).code !== "ENOENT") console.error(`couldn't read what is known of updates: ${error}`);
    }
    const { trying, ready } = this.kept;
    const cut = trying !== null && isNewer(trying, this.io.current);
    const short = cut && own !== undefined && ready?.version === trying && (await sha256Of(own).catch(() => null)) !== ready.hash;
    const failed = cut && !short;
    if (short) this.#cameToNothing(trying);
    if (trying !== null) {
      this.kept.trying = null;
      if (failed) this.kept.failed = trying;
    }
    this.#tried = failed && ready?.version === trying ? ready.hash : null;
    if (ready && (failed || !isNewer(ready.version, this.io.current))) this.kept.ready = null;
    // First, as that is what makes room on a full disk.
    await this.#clear(true);
    if (trying !== null || ready !== this.kept.ready) await this.#save().catch((error) => console.error(`couldn't keep what is known of updates: ${error}`));
    return failed;
  }

  /** Whether the version that `open` took for failed is in place at `file` all the same: this start of the old one began just before it was. */
  async placed(/** @type {string} */ file) {
    return this.#tried !== null && (await sha256Of(file).catch(() => null)) === this.#tried;
  }

  /// One after another, as each writes the same file first.
  #saving = Promise.resolve();
  #save() {
    const saved = this.#saving.then(async () => {
      await mkdir(this.io.dir, { recursive: true });
      await writeFile(`${this.#state}.tmp`, JSON.stringify(this.kept), { flush: true });
      await rename(`${this.#state}.tmp`, this.#state);
    });
    this.#saving = saved.catch(() => {});
    return saved;
  }

  /** The person opened the app while a version is put in place: it comes back with its window. */
  async opened() {
    if (this.kept.trying === null || !this.kept.hidden) return;
    this.kept.hidden = false;
    await this.#save();
  }

  /** Removes every file but the one that is ready, and at the app's start what was left of a try (trial.js), which else may be under way. */
  async #clear(start = false) {
    const keep = this.kept.ready?.file;
    for (const name of await readdir(this.io.dir).catch(() => [])) {
      if (name !== "updates.json" && name !== keep && (start || !name.startsWith(TRY))) await rm(path.join(this.io.dir, name), { force: true, recursive: true }).catch(() => {});
    }
  }

  async setAuto(/** @type {boolean} */ on) {
    this.kept.auto = on;
    await this.#save();
  }

  /** The person was asked with `version`: `asked` for the choice, `offered` when to install it. */
  async answered(/** @type {"asked" | "offered"} */ what, /** @type {string | null} */ version) {
    this.kept[what] = version;
    await this.#save();
  }

  /** What the page says of `version`. Only a list signed for a release, and
   * a RELEASE in it that names this very version, counts.
   * @returns {Promise<Said>}
   */
  async #ask(/** @type {string} */ version) {
    const signed = await this.#signed(version);
    if (!signed || signed === "gone") return signed;
    return { sums: signed.sums, urgent: signed.urgent };
  }

  async #signed(/** @type {string} */ version) {
    const file = async (/** @type {string} */ name) => {
      /** @type {Uint8Array[]} */
      const parts = [];
      const status = await this.io.get(version, name, withinLimit((part) => parts.push(part)), this.#ending.signal);
      return { status, bytes: Buffer.concat(parts) };
    };
    try {
      const [sums, signature, about] = [await file("SHA256SUMS"), await file("SHA256SUMS.sig"), await file("RELEASE")];
      if ([sums, signature, about].some(({ status }) => status === 404 || status === 410)) return "gone";
      if ([sums, signature, about].some(({ status }) => status !== 200)) return null;
      // Files that aren't signed as they should be are no release at all.
      if (!signedBy(await this.io.signers(), sums.bytes, signature.bytes.toString("utf8"))) return "gone";
      const listed = listOf(sums.bytes.toString("utf8"));
      const lines = about.bytes.toString("utf8").split("\n");
      if (listed?.get("RELEASE") !== sha256(about.bytes) || lines[0] !== `Moose v${version}`) return "gone";
      return { sums: sha256(sums.bytes), urgent: lines.includes("urgent yes"), hash: listed.get(this.io.name) ?? null };
    } catch (error) {
      console.error(`couldn't look at version ${version}: ${error}`);
      return null;
    }
  }

  /** Looks for newer releases, and with the person's yes fetches the one that
   * is due; `now` is the version the person asked for in the menu, which is
   * fetched without the wait, and no other in its place; a look under way is
   * waited for then, and the download of another version ended. Whether one is ready. Throws where the releases page can't be asked, or the disk has no
   * room (NoRoom).
   */
  async look(/** @type {string | null} */ now = null) {
    while (this.#busy) {
      if (!now) return this.kept.ready !== null;
      this.#asked = now;
      if (this.#coming && this.#coming !== now) this.#ending.abort();
      await this.#done;
    }
    this.#asked = null;
    const done = this.#begin();
    try {
      const newest = await this.io.newest();
      if (!newest) throw new Error("the releases page names no version");
      const { current } = this.io;
      const waiting = await look(this.kept.waiting, { now: this.io.now(), current, newest, ask: (version) => this.#ask(version) });
      this.kept.waiting = waiting;
      const { ready } = this.kept;
      // Taken back or changed since it was fetched.
      if (ready && !waiting.some((one) => one.version === ready.version && one.sums === ready.sums)) this.kept.ready = null;
      await this.#save();
      const next = now ? waiting.find((one) => one.version === now) : this.kept.auto ? due(waiting, this.kept.failed) : null;
      if (next && next.version !== this.kept.ready?.version && (!this.#asked || this.#asked === next.version)) {
        this.#coming = next.version;
        await this.#fetch(next).finally(() => (this.#coming = null));
      }
      await this.#clear();
      return this.kept.ready !== null;
    } finally {
      done();
    }
  }

  /** Whether something is under way: a look made now does nothing. */
  get busy() {
    return this.#busy;
  }

  #begin() {
    let over = () => {};
    this.#busy = true;
    this.#ending = new AbortController();
    this.#done = new Promise((resolve) => (over = resolve));
    return () => {
      this.#busy = false;
      over();
    };
  }

  async #fetch(/** @type {Waiting} */ { version, sums }) {
    const signed = await this.#signed(version);
    if (!signed || signed === "gone" || signed.sums !== sums || !signed.hash) throw new Error(`version ${version} isn't there to be fetched`);
    const full = await this.io.room(this.io.dir);
    if (full) throw new NoRoom(full);
    const file = `${version}-${this.io.name}`;
    const to = path.join(this.io.dir, file);
    const hash = createHash("sha256");
    let size = 0;
    const into = openSync(to, "w", 0o700);
    try {
      const status = await this.io.get(version, this.io.name, (part) => {
        size += part.length;
        if (size > LARGEST) throw new Error("too large");
        hash.update(part);
        writeSync(into, part);
      }, this.#ending.signal);
      if (status !== 200) throw new Error(`answered ${status}`);
      if (hash.digest("hex") !== signed.hash) throw new Error("isn't the file that was signed");
      fsyncSync(into);
    } catch (error) {
      closeSync(into);
      await rm(to, { force: true });
      throw new Error(`couldn't fetch version ${version}: ${error}`);
    }
    closeSync(into);
    this.kept.ready = { version, sums, file, hash: signed.hash };
    await this.#save();
  }

  /** The file to put in place now, or null. It must still be offered as it
   * was, and be the file that was fetched. It is marked as tried first, so
   * that one that fails isn't tried at each start.
   * @param {() => boolean} hidden whether the app is in the tray, to come back there
   * @param {number} within how long to wait for the page's answer
   * @param {() => boolean} still whether it may still be done after that
   * @param {boolean} first whether the person asked for it: a look or a download under way, which can take hours, is ended for it
   */
  async take(hidden, within = 60_000, still = () => true, first = false) {
    while (first && this.#busy) {
      this.#ending.abort();
      await this.#done;
    }
    const { ready } = this.kept;
    if (!ready || this.#busy) return null;
    const done = this.#begin();
    try {
      const said = await Promise.race([this.#ask(ready.version), new Promise((late) => setTimeout(late, within, null).unref())]);
      if (!said) return null;
      const at = path.join(this.io.dir, ready.file);
      if (said === "gone" || said.sums !== ready.sums || (await sha256Of(at)) !== ready.hash) {
        this.kept.ready = null;
        await this.#save();
        await this.#clear();
        return null;
      }
      if (!still()) return null;
      this.kept.trying = ready.version;
      this.kept.hidden = hidden();
      await this.#save();
      return at;
    } finally {
      done();
    }
  }

  /** The version taken isn't put in place now, and stays ready. `late`: it came to nothing as the app started. */
  async putOff(late = false) {
    const { trying } = this.kept;
    if (late && trying) this.#cameToNothing(trying);
    this.kept.trying = null;
    await this.#save();
  }

  #cameToNothing(/** @type {string} */ version) {
    const times = (this.kept.late?.version === version ? this.kept.late.times : 0) + 1;
    this.kept.late = { version, times };
    // Whatever they said of it before, they are asked about it now.
    if (times === STARTS) this.kept.offered = null;
  }

  /** The version taken couldn't be put in place. */
  async failed() {
    this.kept.failed = this.kept.trying;
    this.kept.trying = null;
    this.kept.ready = null;
    await this.#save();
  }
}

/** Where the new AppImage is until it has shown that it runs. */
export const besideOf = (/** @type {string} */ appImage) => `${appImage}.new`;

/** The new version doesn't start on this computer. */
export class WontStart extends Error {}

/** Puts the AppImage at `from` in the place of the one at `to`, whole or not at
 * all, and only once `starts` says of the copy beside it that it runs here
 * (WontStart if not): until then the old one is as it was, whatever happens.
 * `may` says whether it still may after that, which takes some seconds. Where
 * it answers true, nothing else runs between that and the end. `ended` gives
 * the copy up, which a slow or dead disk may hold for as long as it likes.
 * @param {string} from
 * @param {string} to
 * @param {() => Promise<boolean>} may
 * @param {(beside: string) => Promise<boolean>} starts
 * @param {Promise<unknown>} ended
 */
export async function replaceAppImage(from, to, may = async () => true, starts = async () => true, ended = new Promise(() => {})) {
  const beside = besideOf(to);
  const copy = async () => {
    const { mode } = await stat(to);
    await copyFile(from, beside);
    await chmod(beside, mode | 0o100);
    const file = await open(beside, "r+");
    await file.sync().finally(() => file.close());
    return true;
  };
  try {
    const copied = copy();
    if (!(await Promise.race([copied, ended.then(() => false)]))) {
      // What is still written goes once it is, or as the app starts again.
      void copied.catch(() => {}).then(() => rm(beside, { force: true })).catch(() => {});
      return false;
    }
    if (!(await starts(beside))) throw new WontStart("the new version doesn't start here");
    const goes = await may();
    if (goes) renameSync(beside, to);
    else await rm(beside, { force: true });
    return goes;
  } catch (error) {
    await rm(beside, { force: true }).catch(() => {});
    throw error;
  }
}

/** The start of the app right after an update, back in the tray if it was there. */
export const UPDATED_ARG = "--updated";

const sha256 = (/** @type {Uint8Array} */ bytes) => createHash("sha256").update(bytes).digest("hex");

/** @returns {Promise<string | null>} */
async function sha256Of(/** @type {string} */ file) {
  if (!existsSync(file)) return null;
  const hash = createHash("sha256");
  for await (const part of createReadStream(file)) hash.update(part);
  return hash.digest("hex");
}

/** What was kept, with anything that can't be read left out. @returns {Kept} */
function readKept(/** @type {any} */ said) {
  const version = (/** @type {unknown} */ v) => typeof v === "string" && isNewer(v, "0.0.0");
  const hash = (/** @type {unknown} */ v) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
  const count = (/** @type {unknown} */ v) => Number.isSafeInteger(v) && Number(v) >= 0;
  const waiting = (Array.isArray(said?.waiting) ? said.waiting : []).filter(
    (/** @type {any} */ one) => version(one?.version) && hash(one.sums) && typeof one.urgent === "boolean" && count(one.waited) && count(one.at),
  );
  const { ready } = said ?? {};
  const whole = version(ready?.version) && hash(ready.sums) && hash(ready.hash) && typeof ready.file === "string" && path.basename(ready.file) === ready.file;
  return {
    auto: typeof said?.auto === "boolean" ? said.auto : null,
    waiting,
    ready: whole ? ready : null,
    trying: version(said?.trying) ? said.trying : null,
    hidden: said?.hidden === true,
    failed: version(said?.failed) ? said.failed : null,
    asked: version(said?.asked) ? said.asked : null,
    offered: version(said?.offered) ? said.offered : null,
    late: version(said?.late?.version) && count(said.late.times) ? { version: said.late.version, times: said.late.times } : null,
  };
}
