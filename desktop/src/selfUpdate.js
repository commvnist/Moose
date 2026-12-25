// @ts-check
// When an update installs itself (install.js says which): as the app starts,
// before it has a window; while it is in the tray and nobody would notice;
// or as the person asks for it in the menu. Never as the computer shuts
// down, which would cut it off half-way. The question and the choice are
// the app's own, so that no page can answer them.

import { spawn } from "node:child_process";
import { once } from "node:events";
import { app, dialog, powerMonitor } from "electron";
import { replaceAppImage, UPDATED_ARG } from "./install.js";
import { APP } from "./name.js";

const DAY_MS = 24 * 3600_000;
const HIDDEN_MS = 10 * 60_000;
/// How long the app's start waits for the word that a version is still offered.
const START_MS = 5_000;

/**
 * @param {import("./install.js").Installs} installs
 * @param {{ window: () => import("electron").BrowserWindow | null, restartable: () => boolean, changed: () => void, download: () => void, quit: () => void }} on
 */
export function selfUpdate(installs, on) {
  let askedAt = 0;
  let leaving = false;
  let fetching = false;
  let asking = false;
  /// The version that couldn't be installed, until the person was told.
  /** @type {string | null} */
  let failed = null;
  let unseenSince = Date.now();

  /// Puts the version that is ready in place and ends the app, which opens
  /// again as the new one. False where nothing was done.
  async function apply(/** @type {boolean} */ hidden, within = 30_000) {
    if (leaving) return false;
    leaving = true;
    try {
      const file = await installs.take(hidden, within);
      if (!file) return (leaving = false);
      if (process.platform === "win32") {
        // The app's own installer: it waits for the app's end, installs for this person alone, and opens it again.
        const running = spawn(file, [UPDATED_ARG, "/S", "--force-run"], { detached: true, stdio: "ignore" });
        await once(running, "spawn");
        running.unref();
      } else {
        const own = /** @type {string} */ (process.env.APPIMAGE);
        await replaceAppImage(file, own);
        app.relaunch({ execPath: own, args: [UPDATED_ARG] });
      }
      on.quit();
      return true;
    } catch (error) {
      console.error(`couldn't install the update: ${error}`);
      failed = installs.kept.trying;
      await installs.failed().catch(() => {});
      on.changed();
      leaving = false;
      tell();
      return false;
    }
  }

  /// Over the window, and only while the person has it open: that a version
  /// couldn't be installed, or whether they want updates to install themselves.
  function tell() {
    const over = on.window();
    if (!over || asking || leaving) return;
    if (failed) {
      const version = failed;
      asking = true;
      void dialog
        .showMessageBox(over, {
          type: "warning",
          buttons: ["Open the Download Page", "Dismiss"],
          defaultId: 1,
          cancelId: 1,
          noLink: true,
          message: `${APP} ${version} couldn't be installed`,
          detail: `You still have ${app.getVersion()}, which works as before. You can get the new version from the download page.`,
        })
        .then(({ response }) => {
          failed = null;
          if (response === 0) on.download();
        })
        .finally(() => (asking = false));
    } else if (installs.kept.auto === null && installs.kept.waiting.length) {
      asking = true;
      void dialog
        .showMessageBox(over, {
          type: "question",
          buttons: ["Install Them", "Only Tell Me"],
          // It can come while the person types, so Enter changes nothing for good: the menu has the choice too.
          defaultId: 1,
          cancelId: 2,
          noLink: true,
          message: "Install updates by themselves?",
          detail: `${APP} ${installs.kept.waiting[0].version} is available. ${APP} can install new versions while you aren't using it, once they have been out for three days. You can change this in the File menu.`,
        })
        .then(({ response }) => (response === 2 ? undefined : choose(response === 0)))
        .finally(() => (asking = false));
    }
  }

  async function choose(/** @type {boolean} */ auto) {
    await installs.setAuto(auto).catch((error) => console.error(`couldn't keep the choice about updates: ${error}`));
    on.changed();
    if (auto) await look();
  }

  async function look(now = false) {
    try {
      await installs.look(now);
      askedAt = Date.now();
      return true;
    } catch (error) {
      console.error(`couldn't look for updates: ${error}`);
      return false;
    } finally {
      on.changed();
    }
  }

  /// Where it is no longer offered as it was, the newest one that is.
  async function restart() {
    if (!(await apply(false)) && !failed) await now();
  }

  async function now() {
    fetching = true;
    on.changed();
    const looked = await look(true);
    fetching = false;
    on.changed();
    if (looked && installs.kept.ready && (await apply(false))) return;
    if (failed) return;
    const over = on.window();
    const options = { type: /** @type {const} */ ("info"), message: `${APP} couldn't get the new version`, detail: "Check your connection and try again later." };
    void (over ? dialog.showMessageBox(over, options) : dialog.showMessageBox(options));
  }

  return {
    /** Before the first window: how the last update went, and the one that is
     * ready, if `may`. */
    async start(/** @type {boolean} */ may, /** @type {boolean} */ hidden) {
      const { version } = await installs.open().then((wrong) => ({ version: wrong ? installs.kept.failed : null }));
      failed = version;
      const before = installs.kept.hidden;
      if (may && installs.kept.auto && installs.kept.ready && (await apply(hidden, START_MS))) return { hidden: before, leaving: true };
      setInterval(() => {
        const seen = on.window() !== null;
        if (seen) unseenSince = Date.now();
        // The computer in use is no matter; asleep, it would be cut off.
        else if (installs.kept.auto && installs.kept.ready && Date.now() - unseenSince >= HIDDEN_MS && on.restartable()) void apply(true);
      }, 60_000);
      powerMonitor.on("resume", () => (unseenSince = Date.now()));
      return { hidden: before, leaving: false };
    },
    async check() {
      if (!leaving && Date.now() - askedAt >= DAY_MS) await look();
      tell();
    },
    tell,
    /** @returns {import("electron").MenuItemConstructorOptions[]} */
    items() {
      const { ready, waiting, auto } = installs.kept;
      const label = fetching
        ? { label: "Getting the New Version…", enabled: false }
        : ready
          ? { label: `Restart to Update to ${ready.version}`, click: () => void restart() }
          : waiting.length
            ? { label: `Install Version ${waiting[0].version} Now`, click: () => void now() }
            : null;
      return [
        ...(label ? [label] : []),
        { label: "Install Updates by Themselves", type: /** @type {const} */ ("checkbox"), checked: auto === true, click: (item) => void choose(item.checked) },
      ];
    },
  };
}
