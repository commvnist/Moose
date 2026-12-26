// @ts-check
// When an update installs itself (install.js says which). An AppImage does
// it as the app starts, before it has a window; while it is in the tray and
// nobody would notice; or as the person asks for it in the menu. On Windows
// the installer runs where the person sees it, once they said when. Never as
// the computer shuts down, which would cut it off half-way. The questions
// and the choice are the app's own, so that no page can answer them.

import { spawn } from "node:child_process";
import { once } from "node:events";
import { tmpdir } from "node:os";
import path from "node:path";
import { app, BrowserWindow, dialog, powerMonitor } from "electron";
import { argsAgain, NoRoom, replaceAppImage, toSay, UPDATED_ARG, withoutRoom } from "./install.js";
import { APP } from "./name.js";

const DAY_MS = 24 * 3600_000;
const HIDDEN_MS = 10 * 60_000;
/// How long the app's start waits for the word that a version is still offered.
const START_MS = 5_000;
const WINDOWS = process.platform === "win32";
/// Whether the Windows installer may run unseen, as an AppImage is replaced:
/// not before that was seen to work on Windows (docs/adr/0019).
const SILENT_ON_WINDOWS = false;
const ASKS = WINDOWS && !SILENT_ON_WINDOWS;
/// Room for the installer to unpack itself and for the app beside the old
/// one; for an AppImage, for the new one beside the old one.
const ROOM_GB = WINDOWS ? 1 : 0.5;

/// The account may be moving in a window of its own.
const seen = () => BrowserWindow.getAllWindows().some((one) => one.isVisible());

/**
 * `window`: the app's, while the person has it open; `busy`: whether it is in a call or sends something; `tell`: says once that a version is out.
 * @param {import("./install.js").Installs} installs
 * @param {{ window: () => BrowserWindow | null, busy: () => boolean, restartable: () => boolean, changed: () => void, tell: (version: string) => void, download: () => void, quit: () => void }} on
 */
export function selfUpdate(installs, on) {
  let askedAt = 0;
  let leaving = false;
  let fetching = false;
  let asking = false;
  /// The version that couldn't be installed, until the person was told.
  /** @type {string | null} */
  let failed = null;
  /// The folder without room for the update, until the person was told.
  /** @type {string | null} */
  let full = null;
  let toldFull = false;
  /// The version the person asked for that came during a call, until they were asked again.
  /** @type {string | null} */
  let wanted = null;
  let unseenSince = Date.now();

  /// Puts the version that is ready in place and ends the app, which opens
  /// again as the new one. False where it isn't offered as it was, or not
  /// `still` to be done; true also where the person is told why not.
  async function apply(/** @type {() => boolean} */ hidden, within = 30_000, still = () => true, asked = false) {
    if (leaving) return true;
    leaving = true;
    try {
      const own = process.env.APPIMAGE ?? "";
      full = await withoutRoom(WINDOWS ? [tmpdir(), path.dirname(process.execPath)] : [path.dirname(own)], ROOM_GB * 1e9);
      const file = full ? null : await installs.take(hidden, within, still, asked);
      if (!file) {
        leaving = false;
        const none = full !== null;
        if (asked) sayFull();
        else if (none) tell();
        return none;
      }
      if (WINDOWS) {
        // The app's own installer: it waits for the app's end, installs for this person alone, and opens it again.
        const running = spawn(file, [UPDATED_ARG, ...(SILENT_ON_WINDOWS ? ["/S"] : []), "--force-run"], { detached: true, stdio: "ignore" });
        await once(running, "spawn");
        running.unref();
      } else {
        await replaceAppImage(file, own);
        app.relaunch({ execPath: own, args: argsAgain(process.argv) });
      }
      on.quit();
    } catch (error) {
      console.error(`couldn't install the update: ${error}`);
      failed = installs.kept.trying;
      await installs.failed().catch(() => {});
      on.changed();
      leaving = false;
      tell();
    }
    return true;
  }

  /// The same at the person's word.
  const applyNow = () => apply(() => false, undefined, undefined, true);

  const noRoom = (/** @type {string} */ where) => ({
    message: `Not enough room to update ${APP}`,
    detail: `The new version needs ${ROOM_GB === 1 ? "1 GB" : "500 MB"} free where this folder is: ${where}. Nothing was changed.`,
  });

  /// To the person who asked for the version, also from the tray.
  function sayFull() {
    if (!full) return;
    const { message, detail } = noRoom(full);
    full = null;
    notNow(message, detail);
    void answered("offered", null);
  }

  /// Over the window, only while the person has it open, and never in a call.
  function tell() {
    const over = on.window();
    if (!over || asking || leaving || on.busy()) return;
    if (full) {
      const where = full;
      full = null;
      return ask(over, {
        type: "warning",
        buttons: ["OK"],
        ...noRoom(where),
      }, () => answered("offered", null));
    }
    const say = wanted && !failed && installs.kept.ready?.version === wanted ? { what: "ready", version: wanted } : toSay(installs.kept, { failed, asks: ASKS });
    if (!say) return;
    const { what, version } = say;
    if (what === "tell") return on.tell(version);
    if (what === "failed") {
      return ask(over, {
        type: "warning",
        buttons: ["Open the Download Page", "Dismiss"],
        message: `${APP} ${version} couldn't be installed`,
        detail: `You still have ${app.getVersion()}, which works as before. You can get the new version from the download page.`,
      }, (answer) => {
        failed = null;
        if (answer === 0) on.download();
      });
    }
    if (what === "ready") {
      return ask(over, {
        type: "question",
        // Without the person's yes to updates, a start installs none.
        buttons: ["Install Now", installs.kept.auto ? "At the Next Start" : "Later"],
        message: `${APP} ${version} is ready`,
        detail: `${APP} closes, installs it and opens again. This takes about a minute.`,
      }, async (answer) => {
        wanted = null;
        await answered("offered", version);
        if (answer === 0) await restart();
      });
    }
    ask(over, {
      type: "question",
      buttons: [ASKS ? "Download Them" : "Install Them", "Only Tell Me", "Later"],
      message: ASKS ? "Download updates by themselves?" : "Install updates by themselves?",
      detail: `${APP} ${version} is available. ${ASKS ? `${APP} can download new versions once they have been out for three days, and ask you when to install them.` : `${APP} can install new versions while you aren't using it, once they have been out for three days.`} You can change this in the File menu.`,
    }, async (answer) => {
      await answered("asked", version);
      if (answer !== 2) await choose(answer === 0);
    });
  }

  /// It can come while the person types, so Enter and Escape are the last button, which does the least.
  function ask(/** @type {BrowserWindow} */ over, /** @type {import("electron").MessageBoxOptions & { buttons: string[] }} */ options, /** @type {(answer: number) => unknown} */ then) {
    asking = true;
    const last = options.buttons.length - 1;
    void dialog
      .showMessageBox(over, { ...options, defaultId: last, cancelId: last, noLink: true })
      .finally(() => (asking = false))
      .then(({ response }) => then(response))
      .catch((error) => console.error(`couldn't go on with updates: ${error}`));
  }

  const answered = (/** @type {"asked" | "offered"} */ what, /** @type {string | null} */ version) =>
    installs.answered(what, version).catch((error) => console.error(`couldn't keep an answer about updates: ${error}`));

  async function choose(/** @type {boolean} */ auto) {
    await installs.setAuto(auto).catch((error) => console.error(`couldn't keep the choice about updates: ${error}`));
    on.changed();
    if (auto) await look();
    tell();
  }

  async function look(/** @type {string | null} */ now = null) {
    // One under way says for itself how it ended.
    const other = !now && installs.busy;
    try {
      await installs.look(now);
      if (!other) {
        askedAt = Date.now();
        full = null;
      }
      return true;
    } catch (error) {
      console.error(`couldn't look for updates: ${error}`);
      // By itself it tries again each hour, and says so once.
      if (error instanceof NoRoom && (now || !toldFull)) {
        full = error.folder;
        toldFull = true;
      }
      return false;
    } finally {
      on.changed();
    }
  }

  /// The version that is ready, and no other: one that came since hasn't waited.
  async function restart() {
    const version = installs.kept.ready?.version;
    if (version && !(await applyNow())) {
      on.changed();
      notNow(`${APP} ${version} wasn't installed`, installs.kept.ready ? "Check your connection and try again later." : "It isn't offered any more. Nothing was changed.");
    }
  }

  /// The version the menu named, without the wait.
  async function now(/** @type {string} */ version) {
    fetching = true;
    // Of an earlier look: there may be room by now.
    full = null;
    on.changed();
    await look(version);
    fetching = false;
    on.changed();
    // The one that was ready was chosen meanwhile.
    if (leaving) return;
    if (full) return sayFull();
    // It can have taken hours, and a call may have begun since.
    if (installs.kept.ready?.version === version && on.busy()) return void (wanted = version);
    if (installs.kept.ready?.version !== version || !(await applyNow())) notNow(`${APP} couldn't get version ${version}`, "Check your connection and try again later.");
  }

  function notNow(/** @type {string} */ message, /** @type {string} */ detail) {
    const over = on.window();
    const options = { type: /** @type {const} */ ("info"), message, detail };
    void (over ? dialog.showMessageBox(over, options) : dialog.showMessageBox(options));
  }

  return {
    /** Before the first window: how the last update went, and the one that is
     * ready, while `may`. Whatever goes wrong with updates, the app opens. */
    async start(/** @type {() => boolean} */ may, /** @type {() => boolean} */ hidden) {
      let before = false;
      try {
        if (await installs.open()) failed = installs.kept.failed;
        before = installs.kept.hidden;
        const { auto, ready, offered } = installs.kept;
        // On Windows, the one the person left for this start.
        const agreed = auto && ready && (!ASKS || ready.version === offered);
        // Opened at login, there is nobody to see the installer: asked again once they are there.
        if (agreed && ASKS && hidden()) await answered("offered", null);
        else if (agreed && may()) await apply(hidden, START_MS, may);
      } catch (error) {
        console.error(`couldn't look after updates: ${error}`);
      }
      if (leaving) return { hidden: before, leaving };
      setInterval(() => {
        if (seen()) unseenSince = Date.now();
        // The computer in use is no matter; asleep, it would be cut off.
        else if (!ASKS && installs.kept.auto && installs.kept.ready && Date.now() - unseenSince >= HIDDEN_MS && on.restartable()) {
          // If it can't be now, not again before as long.
          unseenSince = Date.now();
          void apply(() => true, undefined, () => !seen() && on.restartable());
        }
      }, 60_000);
      powerMonitor.on("resume", () => (unseenSince = Date.now()));
      return { hidden: before, leaving };
    },
    async check() {
      if (!leaving && Date.now() - askedAt >= DAY_MS) await look();
      tell();
    },
    tell,
    /** The person opened the app again, also while it ends for an update. */
    opened: () => void installs.opened().catch((error) => console.error(`couldn't keep that the app was opened: ${error}`)),
    /** The page is in no call any more, and sends nothing. */
    free() {
      if (wanted) tell();
    },
    /** @returns {import("electron").MenuItemConstructorOptions[]} */
    items() {
      const { ready, waiting, auto } = installs.kept;
      const label = fetching
        ? { label: "Getting the New Version…", enabled: false }
        : ready
          ? { label: WINDOWS ? `Install Version ${ready.version} Now` : `Restart to Update to ${ready.version}`, click: () => void restart() }
          : waiting.length
            ? { label: `Install Version ${waiting[0].version} Now`, click: () => void now(waiting[0].version) }
            : null;
      return [
        ...(label ? [label] : []),
        { label: ASKS ? "Download Updates by Themselves" : "Install Updates by Themselves", type: /** @type {const} */ ("checkbox"), checked: auto === true, click: (item) => void choose(item.checked) },
      ];
    },
  };
}
