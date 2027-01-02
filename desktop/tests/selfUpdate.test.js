// @ts-check
// What the app asks and does about its updates on Windows, over a stand-in
// for Electron: the installer is a script here that notes how it was started.

import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import files from "node:fs/promises";
import { registerHooks, syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";
import { after, test } from "node:test";

/** What the app showed, and what the next questions are answered with. */
const shown = /** @type {any[]} */ ([]);
const answers = /** @type {number[]} */ ([]);
Object.assign(globalThis, {
  electron: {
    app: { getVersion: () => "1.0.0", relaunch: () => {} },
    BrowserWindow: { getAllWindows: () => [] },
    dialog: {
      showMessageBox: async (/** @type {any[]} */ ...given) => {
        const options = given.at(-1);
        shown.push(options);
        return { response: answers.shift() ?? options.cancelId };
      },
    },
    powerMonitor: { on: () => {} },
  },
});
registerHooks({
  resolve: (name, context, next) => (name === "electron" ? { url: "stand-in:electron", shortCircuit: true } : next(name, context)),
  load: (url, context, next) =>
    url === "stand-in:electron"
      ? { format: "module", shortCircuit: true, source: "export const { app, BrowserWindow, dialog, powerMonitor } = globalThis.electron;" }
      : next(url, context),
});
const system = Object.getOwnPropertyDescriptor(process, "platform");
Object.defineProperty(process, "platform", { ...system, value: "win32" });
const { selfUpdate } = await import("../src/selfUpdate.js");
const { NoRoom } = await import("../src/install.js");
Object.defineProperty(process, "platform", /** @type {PropertyDescriptor} */ (system));
const every = globalThis.setInterval;
globalThis.setInterval = /** @type {any} */ (() => 0);

const dir = mkdtempSync(path.join(tmpdir(), "moose-self-update-"));
after(() => {
  globalThis.setInterval = every;
  rmSync(dir, { recursive: true, force: true });
});
/** Once nothing is under way any more: no disk is asked, and no program about to start. */
const settled = async () => {
  for (let quiet = 0; quiet < 5; ) {
    await new Promise((done) => setImmediate(done));
    quiet = process.getActiveResourcesInfo().some((what) => /^FSReq|^ProcessWrap/.test(what)) ? 0 : quiet + 1;
  }
};
/** Once the app has seen that a call has ended, for which it looks every second. */
const calmed = async () => {
  await settled();
  await new Promise((done) => setTimeout(done, 1_050));
  await settled();
};
/** What the installer was started with, once it has noted that. */
const startedWith = async (/** @type {string} */ file) => {
  for (;;) {
    const said = existsSync(file) ? readFileSync(file, "utf8") : "";
    if (said.endsWith("\n")) return said.trim();
    await new Promise((done) => setTimeout(done, 20));
  }
};

/** The app with 1.1.0 fetched and `more` kept; `offered`: whether it still is. */
function ready(more = {}, offered = true) {
  shown.length = 0;
  const started = path.join(dir, `started-${Math.random()}`);
  const installer = path.join(dir, "installer");
  writeFileSync(installer, `#!/bin/sh\necho "$@" > "${started}"\n`);
  chmodSync(installer, 0o755);
  const looked = /** @type {(string | null)[]} */ ([]);
  const kept = { auto: true, waiting: [{ version: "1.2.0" }, { version: "1.1.0" }], ready: { version: "1.1.0" }, trying: null, hidden: false, failed: null, asked: null, offered: null, ...more };
  const installs = {
    kept,
    open: async () => false,
    look: async (/** @type {string | null} */ now) => void looked.push(now),
    take: async () => (offered ? installer : null),
    answered: async (/** @type {"asked" | "offered"} */ what, /** @type {string | null} */ version) => void (kept[what] = /** @type {any} */ (version)),
    told: async (/** @type {"hides" | "missing"} */ what) => void (/** @type {any} */ (kept)[what].told = true),
    failed: async () => {},
    putOff: async () => void (state.putOff += 1),
  };
  const state = { quit: false, putOff: 0, held: false, hold: () => {}, window: /** @type {any} */ ({}), busy: false, call: /** @type {boolean | null} */ (null), told: /** @type {string[]} */ ([]) };
  const updates = selfUpdate(/** @type {any} */ (installs), {
    window: () => state.window,
    busy: () => state.busy,
    inCall: () => state.call ?? state.busy,
    restartable: () => true,
    changed: () => {},
    hold: async () => {
      state.held = true;
      state.hold();
      return () => void (state.held = false);
    },
    tell: (version) => void state.told.push(version),
    download: () => {},
    quit: () => void (state.quit = true),
  });
  return { updates, installs, kept, state, looked, started };
}

test("on Windows the installer runs in sight, and only at the start the person chose", async () => {
  const first = ready();
  assert.deepEqual(await first.updates.start(() => true, () => false), { hidden: false, leaving: false });
  first.updates.tell();
  await settled();
  assert.deepEqual([shown.length, shown[0].message, shown[0].buttons], [1, "Moose 1.1.0 is ready", ["Install Now", "At the Next Start"]]);
  assert.equal(first.kept.offered, "1.1.0");
  first.updates.tell();
  assert.equal(shown.length, 1, "asked once");
  assert.equal(first.state.quit, false);

  const next = ready({ offered: "1.1.0" });
  assert.equal((await next.updates.start(() => true, () => false)).leaving, true);
  await settled();
  assert.equal(next.state.quit, true);
  assert.equal(await startedWith(next.started), "--updated --force-run", "with its window");
});

test("opened at login, it asks again once somebody is there", async () => {
  const { updates, kept, state, started } = ready({ offered: "1.1.0" });
  state.window = null;
  assert.equal((await updates.start(() => true, () => true)).leaving, false);
  assert.equal(kept.offered, null);
  assert.equal(existsSync(started), false);
  state.window = {};
  answers.push(0);
  updates.tell();
  await settled();
  assert.equal(shown[0].message, "Moose 1.1.0 is ready");
  assert.equal(state.quit, true);
});

test("where the version that is ready can't be had, no other is taken in its place", async () => {
  const { updates, state, looked } = ready({}, false);
  answers.push(0);
  updates.tell();
  await settled();
  assert.deepEqual(looked, []);
  assert.equal(state.quit, false);
  assert.equal(shown[1].message, "Moose 1.1.0 wasn't installed");
  // The menu's entry for a version that waits names it, and fetches that one.
  const waits = ready({ ready: null });
  const entry = waits.updates.items()[0];
  assert.equal(entry.label, "Install Version 1.2.0 Now");
  /** @type {any} */ (entry).click();
  await settled();
  assert.deepEqual(waits.looked, ["1.2.0"]);
  assert.equal(waits.state.quit, false);
});

test("without room to download one, it names the folder: each time it was asked for, else once", async () => {
  const { updates, installs } = ready({ ready: null });
  installs.look = async () => {
    throw new NoRoom("/full");
  };
  await updates.check();
  await settled();
  await updates.check();
  await settled();
  assert.equal(shown.length, 1);
  assert.match(shown[0].detail, /where this folder is: \/full\./);
  /** @type {any} */ (updates.items()[0]).click();
  await settled();
  assert.deepEqual(shown.map(({ message }) => message), ["Not enough room to update Moose", "Not enough room to update Moose"]);
});

test("a version that was asked for and came during a call waits for its end, and asks", async () => {
  for (const [auto, second] of /** @type {const} */ ([[true, "At the Next Start"], [false, "Later"]])) {
    const { updates, installs, kept, state } = ready({ ready: null, auto });
    installs.look = async (now) => void (kept.ready = { version: /** @type {string} */ (now) });
    /** @type {any} */ (updates.items()[0]).click();
    state.busy = true;
    await settled();
    assert.deepEqual([state.quit, shown], [false, []]);
    answers.push(0);
    state.busy = false;
    await calmed();
    assert.deepEqual([shown.length, shown[0].message, shown[0].buttons], [1, "Moose 1.2.0 is ready", ["Install Now", second]]);
    assert.equal(state.quit, true);
  }
});

test("a call that begins while an update is about to install goes on, and it asks after that", async () => {
  for (const which of ["ready", "waits"]) {
    const { updates, installs, kept, state } = ready(which === "ready" ? {} : { ready: null });
    installs.look = async (now) => void (kept.ready = { version: /** @type {string} */ (now) });
    Object.assign(installs, {
      take: async (/** @type {unknown} */ _hidden, /** @type {unknown} */ _within, /** @type {() => boolean} */ still) => {
        state.busy = true;
        return still() ? "/none" : null;
      },
    });
    /** @type {any} */ (updates.items()[0]).click();
    await calmed();
    assert.deepEqual([state.quit, shown], [false, []], which);
    state.busy = false;
    await calmed();
    assert.deepEqual(shown.map(({ message }) => message), [`Moose ${which === "ready" ? "1.1.0" : "1.2.0"} is ready`]);
  }
});

test("a call that begins at the last moment before the installer runs goes on", async () => {
  const { updates, state, started } = ready();
  // Told by the page as it is asked to hold still.
  state.hold = () => (state.busy = true);
  /** @type {any} */ (updates.items()[0]).click();
  await settled();
  assert.deepEqual([state.quit, state.held, state.putOff, existsSync(started)], [false, false, 1, false]);
  // Then nothing begins: the page is held until the app has ended.
  state.hold = () => {};
  state.busy = false;
  answers.push(0);
  await calmed();
  await settled();
  assert.deepEqual(shown.map(({ message }) => message), ["Moose 1.1.0 is ready"]);
  assert.deepEqual([state.quit, state.held], [true, true]);
  await startedWith(started);
});

test("why a version asked for didn't come is said after a call, not over it", async () => {
  for (const [error, message] of /** @type {const} */ ([[new NoRoom("/full"), "Not enough room to update Moose"], [new Error("away"), "Moose couldn't get version 1.2.0"]])) {
    const { updates, installs, state } = ready({ ready: null });
    installs.look = async () => {
      state.busy = true;
      throw error;
    };
    /** @type {any} */ (updates.items()[0]).click();
    await calmed();
    assert.equal(shown.length, 0);
    state.busy = false;
    await calmed();
    assert.deepEqual(shown.map((one) => one.message), [message]);
  }
});

test("what meets a call waits for its end, said once and one thing after the other", async () => {
  // Asked for three times in a call, which goes on: it is asked again after that, once.
  const away = ready();
  away.state.busy = true;
  for (let i = 0; i < 3; i++) /** @type {any} */ (away.updates.items()[0]).click();
  await calmed();
  assert.deepEqual([shown.length, away.state.quit], [0, false]);
  away.state.busy = false;
  await calmed();
  assert.deepEqual([shown.map(({ message }) => message), away.state.quit], [["Moose 1.1.0 is ready"], false]);

  // It came during a call that ends in the tray, where they are asked too, once.
  const { updates, installs, kept, state } = ready({ ready: null });
  installs.look = async (now) => void (kept.ready = { version: /** @type {string} */ (now) });
  state.busy = true;
  /** @type {any} */ (updates.items()[0]).click();
  await settled();
  state.window = null;
  updates.tell();
  await calmed();
  assert.equal(shown.length, 0);
  state.busy = false;
  await calmed();
  assert.deepEqual(shown.map(({ message }) => message), ["Moose 1.2.0 is ready"]);
  state.window = {};
  kept.offered = /** @type {any} */ ("1.2.0");
  updates.tell();
  await calmed();
  assert.equal(shown.length, 1);
});

test("that a version hides another, or the one that runs is missing, is told once, with both sums", async () => {
  const hides = { version: "1.2.0", number: 7, here: "a".repeat(64), there: "b".repeat(64), told: false };
  const { updates } = ready({ ready: null, hides, ran: { version: "1.0.0", sums: null }, missing: { since: 1, long: true, told: false } });
  for (let i = 0; i < 3; i++) {
    updates.tell();
    await settled();
  }
  assert.deepEqual(shown.map(({ message }) => message), ["Moose 1.2.0 hides another release. Don't install it", "Moose 1.0.0, which runs here, isn't among the releases that everybody gets"]);
  assert.ok(shown[0].detail.includes(hides.here) && shown[0].detail.includes(hides.there));
});

test("a message that failed or a file that waits holds nothing back that the person asked for", async () => {
  // Only a call does: these can lie there for good.
  const now = ready();
  Object.assign(now.state, { busy: true, call: false });
  /** @type {any} */ (now.updates.items()[0]).click();
  await settled();
  assert.deepEqual([now.state.quit, shown], [true, []]);

  // Also one that has to be fetched, in the window and from the tray. What is
  // sent since is asked about.
  for (const window of [{}, null])
    for (const since of [null, "look", "hold"]) {
      const { updates, installs, kept, state } = ready({ ready: null });
      const sends = () => (state.busy = true);
      Object.assign(state, { call: false, window, busy: !since });
      installs.look = async (version) => {
        kept.ready = { version: /** @type {string} */ (version) };
        if (since === "look") sends();
      };
      if (since === "hold") state.hold = sends;
      if (since) answers.push(0);
      /** @type {any} */ (updates.items()[0]).click();
      await calmed();
      assert.deepEqual([shown.map(({ buttons }) => buttons[0]), state.quit], [since ? ["Install Now"] : [], true], `${since} ${window}`);
    }

  // Why it couldn't be is said too; what nobody asked for waits.
  const { updates, state } = ready({}, false);
  Object.assign(state, { busy: true, call: false });
  updates.tell();
  await calmed();
  assert.deepEqual(shown, []);
  /** @type {any} */ (updates.items()[0]).click();
  await settled();
  assert.deepEqual([shown.map(({ message }) => message), state.quit], [["Moose 1.1.0 wasn't installed"], false]);
});

test("a call that began while the update was made ready is never held still", async () => {
  const { updates, installs, state } = ready();
  const { take } = installs;
  let holds = 0;
  state.hold = () => void holds++;
  installs.take = async () => {
    state.busy = true;
    return take();
  };
  /** @type {any} */ (updates.items()[0]).click();
  await settled();
  assert.deepEqual([holds, state.quit, state.putOff], [0, false, 1]);
});

test("another question meanwhile doesn't make it forget that the person waits for an answer", async () => {
  const { updates, installs, kept, state } = ready({ ready: null, auto: null });
  /** @type {() => void} */
  let came = () => {};
  installs.look = async (version) => {
    await new Promise((done) => (came = () => done(undefined)));
    kept.ready = { version: /** @type {string} */ (version) };
  };
  /** @type {any} */ (updates.items()[0]).click();
  updates.tell();
  await settled();
  assert.deepEqual(shown.map(({ message }) => message), ["Download updates by themselves?"]);
  Object.assign(state, { window: null, busy: true });
  came();
  await calmed();
  assert.equal(shown.length, 1);
  state.busy = false;
  await calmed();
  assert.deepEqual(shown.slice(1).map(({ message }) => message), ["Moose 1.2.0 is ready"]);
});

test("what is asked for while a try by itself is about to give way is done after it", async () => {
  const { updates, installs, state } = ready({ offered: "1.1.0" });
  const { take } = installs;
  let tries = 0;
  /** @type {() => void} */
  let givesWay = () => {};
  const asked = /** @type {Promise<void>} */ (new Promise((begun) => {
    installs.take = async () => {
      if (++tries > 1) return take();
      begun();
      await new Promise((done) => (givesWay = () => done(undefined)));
      return null;
    };
  }));
  const trying = updates.start(() => true, () => false);
  await asked;
  /** @type {any} */ (updates.items()[0]).click();
  assert.deepEqual([tries, state.quit], [1, false]);
  givesWay();
  await trying;
  await settled();
  assert.deepEqual([tries, state.quit, shown], [2, true, []]);
});

test("a look that goes well doesn't hide that there was no room to install", async () => {
  const { statfs } = files;
  const { updates, state, kept } = ready({ offered: "1.1.0" });
  state.window = null;
  files.statfs = /** @type {any} */ (async () => ({ bavail: 0, bsize: 4096 }));
  syncBuiltinESMExports();
  try {
    assert.equal((await updates.start(() => true, () => false)).leaving, false);
  } finally {
    files.statfs = statfs;
    syncBuiltinESMExports();
  }
  await updates.check();
  state.window = {};
  updates.tell();
  await settled();
  assert.deepEqual([shown.map(({ message }) => message), kept.offered], [["Not enough room to update Moose"], null]);
});

test("room made since is seen when the person asks for the version", async () => {
  const { updates, installs, kept, state } = ready({ ready: null });
  const { look } = installs;
  installs.look = async () => {
    throw new NoRoom("/full");
  };
  state.window = null;
  await updates.check();
  state.window = {};
  installs.look = async (now) => {
    kept.ready = { version: /** @type {string} */ (now) };
    return look(now);
  };
  /** @type {any} */ (updates.items()[0]).click();
  await settled();
  assert.deepEqual([shown, state.quit], [[], true]);
});

test("nor is it said later that there was none, once a look by itself went well", async () => {
  const { updates, installs, state } = ready({ ready: null });
  const { look } = installs;
  installs.look = async () => {
    throw new NoRoom("/full");
  };
  state.window = null;
  await updates.check();
  installs.look = look;
  await updates.check();
  state.window = {};
  updates.tell();
  await settled();
  assert.equal(shown.length, 0);
});

test("a look while another is under way doesn't put off the next", async () => {
  const { updates, installs, looked } = ready({ ready: null });
  const io = Object.assign(installs, { busy: true });
  await updates.check();
  io.busy = false;
  await updates.check();
  await updates.check();
  assert.deepEqual(looked, [null, null], "the second counts, and the third is for tomorrow");
});

test("a clock that was wrong and is put right doesn't keep it from looking", async () => {
  const { updates, looked } = ready({ ready: null });
  const now = Date.now;
  try {
    Date.now = () => now() + 400 * 24 * 3600_000;
    await updates.check();
  } finally {
    Date.now = now;
  }
  await updates.check();
  await updates.check();
  assert.deepEqual(looked, [null, null]);
});

test("asked for from the tray, it says there too that there is no room", async () => {
  const { updates, installs, state } = ready({ ready: null });
  installs.look = async () => {
    throw new NoRoom("/full");
  };
  state.window = null;
  /** @type {any} */ (updates.items()[0]).click();
  await settled();
  assert.deepEqual(shown.map(({ message }) => message), ["Not enough room to update Moose"]);
});

test("told only: each version once by the app's own notice, and nothing in a call", async () => {
  const { updates, state } = ready({ auto: false });
  state.busy = true;
  updates.tell();
  assert.deepEqual(state.told, []);
  state.busy = false;
  updates.tell();
  assert.deepEqual([state.told, shown], [["1.2.0"], []]);
});
