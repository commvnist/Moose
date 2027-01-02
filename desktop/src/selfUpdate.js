// @ts-check
// When an update installs itself (install.js says which). An AppImage does
// it as the app starts, before it has a window; while it is in the tray and
// nobody would notice; or as the person asks for it in the menu. On Windows
// the installer runs where the person sees it, once they said when. Never as
// the computer shuts down, which would cut it off half-way. The questions
// and the choice are the app's own, so that no page can answer them.

import { spawn } from "node:child_process";
import { once } from "node:events";
import { rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { app, BrowserWindow, dialog, powerMonitor } from "electron";
import { argsAgain, besideOf, cutAgain, NoRoom, replaceAppImage, toSay, triedOften, UPDATED_ARG, WontStart, withoutRoom } from "./install.js";
import { APP } from "./name.js";
import { starts } from "./trial.js";

const DAY_MS = 24 * 3600_000;
const HIDDEN_MS = 10 * 60_000;
/// How often it looks whether a call has ended, for what waits for that.
const FREE_MS = 1_000;
/// How long the app's start waits for the word that a version is still offered.
const START_MS = 5_000;
/// And for the new version to start, as nothing is on the screen meanwhile:
/// the app does in a second or a few. Else it is tried later, for longer.
const START_TRIAL_MS = 15_000;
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
 * `window`: the app's, while the person has it open; `busy`: whether it is in a call or has something on its way, as a message that failed is until the person looks after it; `inCall`: whether in a call; `hold`: has its pages begin nothing new, a call least of all, and tell first what they began, until what it answers is called; `tell`: says once that a version is out.
 * @param {import("./install.js").Installs} installs
 * @param {{ window: () => BrowserWindow | null, busy: () => boolean, inCall: () => boolean, restartable: () => boolean, changed: () => void, hold: () => Promise<() => void>, tell: (version: string) => void, download: () => void, quit: () => void }} on
 */
export function selfUpdate(installs, on) {
  let askedAt = 0;
  let leaving = false;
  let fetching = false;
  let asking = false;
  /// The version that couldn't be installed, until the person was told.
  /** @type {string | null} */
  let failed = null;
  /// That version was tried, and doesn't start here.
  let wontStart = false;
  /// The version whose start came to nothing here, though it may be none of its own fault: not tried again by itself in this run of the app.
  /** @type {string | null} */
  let untried = null;
  /// The person ends the app while a version is being put in place: that is given up, and is no fault of the version's.
  let ending = new AbortController();
  /// Ends with the try to put one in place that is under way.
  /** @type {Promise<unknown> | null} */
  let applying = null;
  /// The folder without room for the update, until the person was told; `kept`: for the one that is ready, not for a download.
  /** @type {{ folder: string, kept: boolean } | null} */
  let full = null;
  let toldFull = false;
  /// The version the person asked for that came during a call, until they were asked again.
  /** @type {string | null} */
  let wanted = null;
  let unseenSince = Date.now();
  /// The person asked for a version, and has no answer yet: it comes also from the tray.
  let theirs = false;
  /// What they asked for while the app was about to end, for where it doesn't.
  /** @type {(() => void) | null} */
  let later = null;
  /// Why what the person asked for couldn't be, until they were told.
  /** @type {{ message: string, detail: string } | null} */
  let notice = null;
  let waiting = false;

  /// The app stays: what was asked for meanwhile has its turn.
  function stays() {
    leaving = false;
    const next = later;
    later = null;
    if (!ending.signal.aborted) next?.();
  }

  /// Tells once what it waits for is over. By itself also not before nothing is
  /// heard any more: the page's own word that a call ended comes while its last
  /// sound still plays.
  function tellOnceFree() {
    if (waiting) return;
    waiting = true;
    setTimeout(() => {
      waiting = false;
      tell();
    }, FREE_MS).unref();
  }

  /// Puts the version that is ready in place and ends the app, which opens
  /// again as the new one. False where it isn't offered as it was, or not
  /// `still` to be done; true also where the person is told why not.
  /// `starting`: the app is, and shows nothing before this is over.
  function apply(/** @type {() => boolean} */ hidden, { starting = false, still = /** @type {() => boolean} */ (() => true), asked = false } = {}) {
    if (leaving) return Promise.resolve(true);
    ending = new AbortController();
    const done = applied(hidden, starting, () => !ending.signal.aborted && still(), asked).finally(() => (applying = null));
    applying = done;
    return done;
  }

  async function applied(/** @type {() => boolean} */ hidden, /** @type {boolean} */ starting, /** @type {() => boolean} */ still, /** @type {boolean} */ asked) {
    leaving = true;
    // What takes long isn't waited for once the app ends: a releases page or a disk may never answer.
    const ended = once(ending.signal, "abort").then(() => null);
    let release = () => {};
    /// Asked at the last moment: from its true on until the app ends no page can begin a call.
    const goes = async () => {
      // A call that began meanwhile isn't made deaf to its buttons first.
      if (!still()) return false;
      release = await on.hold();
      return still();
    };
    try {
      const own = process.env.APPIMAGE ?? "";
      const folders = WINDOWS ? [tmpdir(), path.dirname(process.execPath)] : [path.dirname(own), app.getPath("userData")];
      const folder = await Promise.race([withoutRoom(folders, ROOM_GB * 1e9), ended]);
      full = folder ? { folder, kept: true } : null;
      const file = full || ending.signal.aborted ? null : await Promise.race([installs.take(hidden, starting ? START_MS : 30_000, still, asked), ended]);
      if (!file) {
        // Marked as tried just before the app was told to end.
        if (ending.signal.aborted && installs.kept.trying) await installs.putOff();
        stays();
        const none = full !== null;
        if (asked) sayFull();
        else if (none) tell();
        return none;
      }
      let gone;
      let late = false;
      if (WINDOWS) {
        gone = await goes();
        // The app's own installer: it waits for the app's end, installs for this person alone, and opens it again.
        if (gone) {
          const running = spawn(file, [UPDATED_ARG, ...(SILENT_ON_WINDOWS ? ["/S"] : []), "--force-run"], { detached: true, stdio: "ignore" });
          await once(running, "spawn");
          running.unref();
        }
      } else {
        const version = installs.kept.trying ?? "";
        const args = argsAgain(process.argv).filter((one) => one !== UPDATED_ARG);
        let runs = false;
        // One that was given up, or got no fair try, says nothing about the version: it stays ready.
        gone = await replaceAppImage(file, own, async () => runs && goes(), async (beside) => {
          if (ending.signal.aborted) return true;
          const how = await starts(beside, { version, dir: installs.io.dir, args, within: starting ? START_TRIAL_MS : undefined, ended: ending.signal });
          runs = how === "runs";
          if (ending.signal.aborted) return true;
          if (how === "untried") untried = version;
          late = starting && (how === "late" || how === "untried");
          return how !== "fails" && (how !== "late" || starting);
        }, ended);
        if (gone) app.relaunch({ execPath: own, args: argsAgain(process.argv) });
      }
      if (gone) on.quit();
      else {
        release();
        await installs.putOff(late).catch((error) => console.error(`couldn't keep that the update waits: ${error}`));
        stays();
        return false;
      }
    } catch (error) {
      release();
      console.error(`couldn't install the update: ${error}`);
      failed = installs.kept.trying;
      wontStart = error instanceof WontStart;
      await installs.failed().catch(() => {});
      on.changed();
      stays();
      tell();
    }
    return true;
  }

  /// The same at the person's word; `otherwise` says why it couldn't be. A call
  /// isn't ended for it, nor one that begins meanwhile: they are asked again after that.
  /// What was on its way as they asked doesn't hold it back: a message that failed always is.
  async function applyNow(/** @type {string} */ version, /** @type {() => void} */ otherwise) {
    // By itself it may yet give way, as to a window that was opened.
    if (leaving) return void (later = () => void applyNow(version, otherwise));
    let met = false;
    const before = on.busy();
    const still = () => !(met ||= on.inCall() || (!before && on.busy()));
    untried = null;
    if (still() && (await apply(() => false, { still, asked: true }))) return;
    on.changed();
    if (untried) return notNow(`${APP} ${version} wasn't installed`, `Something on this computer kept it from being tried first. You still have ${app.getVersion()}, which works as before. Try again later.`);
    if (!met || installs.kept.ready?.version !== version) return otherwise();
    wanted = version;
    tell();
  }

  const noRoom = (/** @type {string} */ where) => ({
    message: `Not enough room to update ${APP}`,
    detail: `The new version needs ${ROOM_GB === 1 ? "1 GB" : "500 MB"} free where this folder is: ${where}. Nothing was changed.`,
  });

  /// To the person who asked for the version, also from the tray.
  function sayFull() {
    if (!full) return;
    const { message, detail } = noRoom(full.folder);
    full = null;
    notNow(message, detail);
    void answered("offered", null);
  }

  /// All that is said comes from here, one thing after the other: never in a
  /// call, and over the window, only while the person has it open. The answer
  /// to what they asked for comes also from the tray, and while something is on
  /// its way.
  function tell() {
    if (asking || leaving || ending.signal.aborted) return;
    // One that no start of the app tries any more has no other way in, and a message that failed may stay for good.
    const only = !full && !WINDOWS && triedOften(installs.kept) && toSay(installs.kept, { failed, asks: ASKS })?.what === "ready";
    if (theirs || notice || wanted || failed || only ? on.inCall() : on.busy()) return tellOnceFree();
    const over = on.window();
    if (notice) {
      const say = notice;
      notice = null;
      return ask(over, { type: "info", buttons: ["OK"], ...say }, () => {});
    }
    if (!over && !theirs) return;
    if (over && full) {
      const where = full.folder;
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
    if (!over && what !== "failed" && version !== wanted) return;
    if (what === "tell") return on.tell(version);
    if (what === "failed") {
      return ask(over, {
        type: "warning",
        buttons: wontStart ? ["OK"] : ["Open the Download Page", "Dismiss"],
        message: wontStart ? `${APP} ${version} doesn't start on this computer` : `${APP} ${version} couldn't be installed`,
        detail: wontStart
          ? `It was tried before anything was replaced, so you still have ${app.getVersion()}, which works as before. ${APP} goes on to the next version by itself once there is one.`
          : `You still have ${app.getVersion()}, which works as before. You can get the new version from the download page.`,
      }, (answer) => {
        failed = null;
        if (answer === 0 && !wontStart) on.download();
      });
    }
    if (what === "hides" || what === "missing") {
      const { hides } = installs.kept;
      const whom = `Ask people you know who use ${APP}, or its maintainers elsewhere than on the releases page.`;
      return ask(over, {
        type: "warning",
        buttons: ["OK"],
        message: what === "hides" ? `${APP} ${version} hides another release. Don't install it` : `${APP} ${version}, which runs here, isn't among the releases that everybody gets`,
        detail: what === "hides"
          ? `Each version names all before it, and this one doesn't go on from what this app saw: number ${hides?.number} is ${hides?.here} here and ${hides?.there} there. One of the two is false. ${whom}`
          : `Either it was taken back, and then a newer version mends this, or it was made for this computer alone. ${whom}`,
      }, () => installs.told(what).catch((error) => console.error(`couldn't keep that it was told: ${error}`)));
    }
    if (what === "ready") {
      const often = !WINDOWS && triedOften(installs.kept);
      return ask(over, {
        type: "question",
        // Without the person's yes to updates, a start installs none.
        buttons: often ? ["Restart to Update", "Later"] : ["Install Now", installs.kept.auto ? "At the Next Start" : "Later"],
        message: `${APP} ${version} is ready`,
        detail: often
          ? `It couldn't be tried while ${APP} started, so it isn't tried then any more. ${APP} can try it now, which may take a minute, and then opens again as the new version. If it doesn't start, you keep ${app.getVersion()}.`
          : `${APP} closes, installs it and opens again. This takes about a minute.`,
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
  function ask(/** @type {BrowserWindow | null} */ over, /** @type {import("electron").MessageBoxOptions & { buttons: string[] }} */ options, /** @type {(answer: number) => unknown} */ then) {
    asking = true;
    // What is still being fetched for them has its answer yet to come.
    theirs &&= fetching;
    const last = options.buttons.length - 1;
    const all = { ...options, defaultId: last, cancelId: last, noLink: true };
    void (over ? dialog.showMessageBox(over, all) : dialog.showMessageBox(all))
      .finally(() => (asking = false))
      .then(({ response }) => then(response))
      // What came meanwhile; anything else has its time at the next look.
      .then(() => void ((notice || wanted || failed || full) && tell()))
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
        if (!full?.kept) full = null;
      }
      return true;
    } catch (error) {
      console.error(`couldn't look for updates: ${error}`);
      // By itself it tries again each hour, and says so once.
      if (error instanceof NoRoom && (now || !toldFull)) {
        full = { folder: error.folder, kept: false };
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
    if (!version) return;
    notice = null;
    theirs = true;
    await applyNow(version, () =>
      notNow(`${APP} ${version} wasn't installed`, installs.kept.ready ? "Check your connection and try again later." : "It isn't offered any more. Nothing was changed."),
    );
  }

  /// The version the menu named, without the wait.
  async function now(/** @type {string} */ version) {
    fetching = theirs = true;
    const before = on.busy();
    // Of an earlier try: it may go well by now.
    full = notice = null;
    on.changed();
    await look(version);
    fetching = false;
    on.changed();
    // The one that was ready is being installed: this one, if that comes to nothing.
    if (leaving) return void (later = () => void now(version));
    if (full) return sayFull();
    const without = () => notNow(`${APP} couldn't get version ${version}`, "Check your connection and try again later.");
    if (installs.kept.ready?.version !== version) return without();
    // It can have taken hours, and a call may have begun since, or something been sent.
    if (!on.inCall() && (before || !on.busy())) return applyNow(version, without);
    wanted = version;
    tell();
  }

  function notNow(/** @type {string} */ message, /** @type {string} */ detail) {
    notice = { message, detail };
    tell();
  }

  return {
    /** Before the first window: how the last update went, and the one that is
     * ready, while `may`. Whatever goes wrong with updates, the app opens. */
    async start(/** @type {() => boolean} */ may, /** @type {() => boolean} */ hidden) {
      let before = false;
      try {
        const own = process.env.APPIMAGE;
        const cut = await installs.open(WINDOWS ? undefined : own);
        if (cut && !WINDOWS && own && (await installs.placed(own))) {
          leaving = true;
          // As the person started it, with its window and its link.
          app.relaunch({ execPath: own, args: process.argv.slice(1).filter((one) => one !== UPDATED_ARG) });
          on.quit();
          return { hidden: false, leaving };
        }
        if (cut) failed = installs.kept.failed;
        // Left where the computer went off as a version was tried, or the app ended as one was copied.
        if (!WINDOWS && own) await rm(besideOf(own), { force: true }).catch(() => {});
        before = installs.kept.hidden;
        const { auto, ready, offered } = installs.kept;
        // On Windows, the one the person left for this start.
        const agreed = auto && ready && (ASKS ? ready.version === offered : !triedOften(installs.kept));
        // Opened at login, there is nobody to see the installer: asked again once they are there.
        if (agreed && ASKS && hidden()) await answered("offered", null);
        else if (agreed && may()) await apply(hidden, { starting: true, still: may });
      } catch (error) {
        console.error(`couldn't look after updates: ${error}`);
      }
      if (leaving) return { hidden: before, leaving };
      setInterval(() => {
        if (seen()) unseenSince = Date.now();
        // The computer in use is no matter; asleep, it would be cut off.
        else if (!ASKS && installs.kept.auto && installs.kept.ready && installs.kept.ready.version !== untried && !cutAgain(installs.kept) && Date.now() - unseenSince >= HIDDEN_MS && on.restartable()) {
          // If it can't be now, not again before as long.
          unseenSince = Date.now();
          void apply(() => true, { still: () => !seen() && on.restartable() });
        }
      }, 60_000);
      powerMonitor.on("resume", () => (unseenSince = Date.now()));
      return { hidden: before, leaving };
    },
    async check() {
      if (!leaving && Math.abs(Date.now() - askedAt) >= DAY_MS) await look();
      tell();
    },
    tell,
    /** The app is to end: what gives a try up that is under way and answers once it is over, or null. */
    ends() {
      if (!applying || WINDOWS) return null;
      ending.abort();
      return applying;
    },
    /** The person opened the app again, also while it ends for an update. */
    opened: () => void installs.opened().catch((error) => console.error(`couldn't keep that the app was opened: ${error}`)),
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
