// The app's window itself: what the person does and sees
// around the page.

import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";
import { _electron as electron, expect, test, type ElectronApplication, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";
import { keys } from "./website.js";

const SERVER = `http://localhost:${PORT + 4}`;
let server: Server;

test.beforeAll(async () => {
  // The app's own pages come from its files; this one only has to be there.
  server = createServer((_request, response) => response.writeHead(404).end());
  await new Promise<void>((done) => server.listen(PORT + 4, done));
});
test.afterAll(() => void server.close());

/// A settings folder with `state` in it, as an earlier run left it.
function home(state: object = {}) {
  const dir = mkdtempSync(path.join(tmpdir(), "moose-window-"));
  mkdirSync(path.join(dir, "Moose"));
  writeFileSync(path.join(dir, "Moose", "state.json"), JSON.stringify({ servers: [SERVER], ...state }));
  return dir;
}

async function launch(dir: string, args: string[] = []): Promise<{ app: ElectronApplication; page: Page }> {
  const app = await electron.launch({ args: [...args, "."], cwd: path.resolve(import.meta.dirname, ".."), env: { ...process.env, XDG_CONFIG_HOME: dir } });
  const page = await app.firstWindow();
  await page.waitForURL((url) => url.protocol !== "about:", { waitUntil: "domcontentloaded" });
  return { app, page };
}

const seen = (app: ElectronApplication) => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isVisible());

test("a page that asks for the front, as when a notification is clicked, comes back from the tray", async () => {
  const { app, page } = await launch(home({ closeToTray: true }));
  await expect.poll(() => seen(app)).toBe(true);
  await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].close());
  expect(await seen(app)).toBe(false);
  await page.evaluate(() => window.focus());
  await expect.poll(() => seen(app)).toBe(true);
  await app.close();
});

test("a page whose process ended is loaded anew, and asked about when it goes on so", async () => {
  const { app, page } = await launch(home());
  await expect.poll(() => seen(app)).toBe(true);
  await app.evaluate(({ dialog }) => {
    const asked: string[] = [];
    Object.assign(globalThis, { asked });
    dialog.showMessageBox = (async (_over: unknown, { message }: { message: string }) => {
      asked.push(message);
      return { response: 0, checkboxChecked: false };
    }) as typeof dialog.showMessageBox;
  });
  const asked = () => app.evaluate(() => (globalThis as unknown as { asked: string[] }).asked);
  /// Whether the page ends and one that draws takes its place.
  const endsAndComesBack = async () => {
    const before = await app.evaluate(({ BrowserWindow }) => {
      const contents = BrowserWindow.getAllWindows()[0].webContents;
      const id = contents.getOSProcessId();
      process.kill(id, "SIGKILL");
      return id;
    });
    await expect
      .poll(() =>
        app.evaluate(async ({ BrowserWindow }, old) => {
          const contents = BrowserWindow.getAllWindows()[0].webContents;
          if (contents.isCrashed() || contents.getOSProcessId() === old) return "";
          return contents.executeJavaScript("document.body?.innerText.length > 0 ? location.origin : ''");
        }, before),
      )
      .toBe(new URL(page.url()).origin);
  };
  await endsAndComesBack();
  expect(await asked()).toEqual([]);
  await endsAndComesBack();
  expect(await asked()).toEqual(["Moose stopped working"]);
  await app.close();
});

test("a page that hangs is asked about while it does, and opened anew at the person's word", async () => {
  const { app, page } = await launch(home());
  await expect.poll(() => seen(app)).toBe(true);
  await app.evaluate(({ dialog }) => {
    const asked: string[] = [];
    Object.assign(globalThis, { asked });
    // The first is left open until the page is there again; the second is answered with "Open Again".
    dialog.showMessageBox = ((_over: unknown, { message, signal }: { message: string; signal: AbortSignal }) => {
      asked.push(message);
      if (asked.length > 1) return Promise.resolve({ response: 0, checkboxChecked: false });
      return new Promise((done) => signal.addEventListener("abort", () => (asked.push("gone"), done({ response: 1, checkboxChecked: false }))));
    }) as unknown as typeof dialog.showMessageBox;
  });
  const asked = () => app.evaluate(() => (globalThis as unknown as { asked: string[] }).asked);
  // Chromium's own word for it, which it keeps back where a debugger is attached, as here.
  const says = (what: "unresponsive" | "responsive") => app.evaluate(({ BrowserWindow }, what) => void BrowserWindow.getAllWindows()[0].webContents.emit(what), what);
  await says("unresponsive");
  await says("responsive");
  expect(await asked()).toEqual(["Moose isn't responding", "gone"]);
  const id = () => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].webContents.getOSProcessId());
  const before = await id();
  page.evaluate(() => void setTimeout(() => { for (;;); })).catch(() => {});
  await page.waitForTimeout(500);
  await says("unresponsive");
  await expect.poll(async () => ![0, before].includes(await id())).toBe(true);
  const text = () => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].webContents.executeJavaScript("document.body?.innerText.length > 0"));
  await expect.poll(text).toBe(true);
  expect(await asked()).toEqual(["Moose isn't responding", "gone", "Moose isn't responding"]);
  await app.close();
});

test("a window whose screen is gone comes back to one that is there", async () => {
  const { app } = await launch(home({ closeToTray: true }));
  await expect.poll(() => seen(app)).toBe(true);
  const at = () => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].getPosition());
  await app.evaluate(({ BrowserWindow }) => {
    const window = BrowserWindow.getAllWindows()[0];
    window.setPosition(9000, 9000);
    window.close();
  });
  await expect.poll(at).toEqual([9000, 9000]);
  await app.evaluate(({ app }) => app.emit("second-instance", {}, []));
  await expect.poll(at).toEqual([0, 0]);
  expect(await seen(app)).toBe(true);
  await app.close();
});

test("a file that couldn't be saved whole is told of, and nothing is deleted for it", async () => {
  const dir = home();
  const { app } = await launch(dir);
  await expect.poll(() => seen(app)).toBe(true);
  // What is there may be the part, or a file the person saved meanwhile.
  const there = path.join(dir, "part.pdf");
  writeFileSync(there, "half");
  const told = await app.evaluate(async ({ dialog, session }, file) => {
    const told: string[] = [];
    dialog.showMessageBox = (async ({ message, detail }: { message: string; detail: string }) => (told.push(message, detail), { response: 0, checkboxChecked: false })) as unknown as typeof dialog.showMessageBox;
    const { EventEmitter } = process.getBuiltinModule("node:events");
    for (const [saved, state] of [[file, "interrupted"], [file, "completed"], ["", "cancelled"]]) {
      const item = Object.assign(new EventEmitter(), { setSaveDialogOptions() {}, getFilename: () => "file.pdf", getSavePath: () => saved });
      (session.defaultSession as unknown as NodeJS.EventEmitter).emit("will-download", {}, item);
      item.emit("done", {}, state);
    }
    while (told.length < 2) await new Promise((later) => setTimeout(later, 20));
    // Nothing more.
    await new Promise((later) => setTimeout(later, 500));
    return told;
  }, there);
  expect(told).toEqual(["part.pdf wasn't saved", expect.stringContaining(`may be left in ${dir}.`)]);
  expect(readFileSync(there, "utf8")).toBe("half");
  await app.close();
});

test("the window an account moves in goes when its page ends", async () => {
  const { app } = await launch(home());
  await expect.poll(() => seen(app)).toBe(true);
  const windows = () => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().length);
  await app.evaluate(({ BrowserWindow }) => {
    const [window] = BrowserWindow.getAllWindows();
    const moving = new BrowserWindow({ show: false });
    (window.webContents as unknown as NodeJS.EventEmitter).emit("did-create-window", moving, { url: "http://localhost/" });
    void moving.loadURL("about:blank").then(() => moving.webContents.forcefullyCrashRenderer());
  });
  await expect.poll(windows).toBe(1);
  expect(await seen(app)).toBe(true);
  await app.close();
});

test("what the app says to a terminal that was closed is no error of its own", async () => {
  const { app } = await launch(home());
  await expect.poll(() => seen(app)).toBe(true);
  // As Node tells of a write to a pipe nobody reads any more.
  await app.evaluate(() => void [process.stdout, process.stderr].map((out) => out.emit("error", new Error("write EPIPE"))));
  await app.close();
});

test("an app that can't write its own folder says so instead of ending without a word", async () => {
  test.skip(process.platform === "win32" || process.getuid?.() === 0, "needs a folder that can't be written");
  const dir = home();
  chmodSync(path.join(dir, "Moose"), 0o555);
  const heard = path.join(dir, "heard.cjs");
  writeFileSync(heard, 'const { dialog } = require("electron"); dialog.showErrorBox = (title, text) => console.log(`${title}: ${text}`);');
  const cwd = path.resolve(import.meta.dirname, "..");
  const { stdout } = spawnSync(path.join(cwd, "node_modules/electron/dist/electron"), ["--no-sandbox", "-r", heard, "."], { cwd, env: { ...process.env, XDG_CONFIG_HOME: dir }, encoding: "utf8", timeout: 20_000 });
  expect(stdout).toContain(`Moose couldn't start: It can't write to its own folder, ${path.join(dir, "Moose")}.`);
});

test("a page that ended twice in the tray is there again once the window is opened", async () => {
  const { app } = await launch(home({ closeToTray: true }));
  await expect.poll(() => seen(app)).toBe(true);
  await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].close());
  const page = () =>
    app.evaluate(({ BrowserWindow }) => {
      const contents = BrowserWindow.getAllWindows()[0].webContents;
      return contents.isCrashed() ? 0 : contents.getOSProcessId();
    });
  const first = await page();
  await app.evaluate((_electron, id) => void process.kill(id, "SIGKILL"), first);
  await expect.poll(async () => ![0, first].includes(await page())).toBe(true);
  await app.evaluate((_electron, id) => void process.kill(id, "SIGKILL"), await page());
  await expect.poll(page).toBe(0);
  await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].show());
  await expect.poll(page).not.toBe(0);
  await app.close();
});

test("the window goes with the theme chosen in the page, also from its next start on", async () => {
  const dir = home();
  const first = await launch(dir);
  const theme = (app: ElectronApplication) =>
    app.evaluate(({ BrowserWindow, nativeTheme }) => [nativeTheme.themeSource, BrowserWindow.getAllWindows()[0].getBackgroundColor().toLowerCase()]);
  const canvas = readFileSync(path.resolve(import.meta.dirname, "../../web/src/tokens.css"), "utf8").match(/--canvas: light-dark\((#\w+), (#\w+)\)/)!;
  await first.page.evaluate(() => localStorage.setItem("moose.appearance", JSON.stringify({ theme: "dark" })));
  await first.page.reload();
  await expect.poll(() => theme(first.app)).toEqual(["dark", canvas[2]]);
  await first.app.close();

  const again = await launch(dir);
  expect(await theme(again.app)).toEqual(["dark", canvas[2]]);
  await again.page.evaluate(() => (document.documentElement.dataset.theme = "light"));
  await expect.poll(() => theme(again.app)).toEqual(["light", canvas[1]]);
  await again.page.evaluate(() => delete document.documentElement.dataset.theme);
  await expect.poll(() => again.app.evaluate(({ nativeTheme }) => nativeTheme.themeSource)).toBe("system");
  await again.app.close();
});

test("the number of unread messages goes with the page that counted them", async () => {
  const dir = home();
  const { app, page } = await launch(dir);
  await app.evaluate(({ app }) => {
    const counts: number[] = [];
    Object.assign(globalThis, { counts });
    app.setBadgeCount = (count) => counts.push(count!) > 0;
  });
  const last = () => app.evaluate(() => (globalThis as unknown as { counts: number[] }).counts.at(-1));
  await page.evaluate(() => (window as unknown as { mooseDesktop: { setBadge(n: number): void } }).mooseDesktop.setBadge(3));
  await expect.poll(last).toBe(3);
  await app.evaluate(({ BrowserWindow }) => void BrowserWindow.getAllWindows()[0].loadURL("moose-app://setup/index.html"));
  await expect.poll(last).toBe(0);
  await app.close();
});

/// The app as the AppImage `own`, with `newOne` checked and ready to take its
/// place; `more`: what else it knows of updates.
function updatable(newOne: string, more: object, auto = false) {
  const dir = home();
  const signing = keys();
  const [own, release, updates] = [path.join(dir, "Moose.AppImage"), path.join(dir, "release"), path.join(dir, "Moose", "updates")];
  for (const folder of [release, updates]) mkdirSync(folder);
  const hash = (text: string) => createHash("sha256").update(text).digest("hex");
  const about = `Moose v9.9.9\ncommit ${"a".repeat(40)}\ndate 2027-01-20\n`;
  const sums = `${hash(about)}  RELEASE\n${hash(newOne)}  moose-linux-x64.AppImage\n`;
  for (const [name, text] of Object.entries({ RELEASE: about, SHA256SUMS: sums, "SHA256SUMS.sig": signing.sign(sums), "release-signers": signing.signers })) writeFileSync(path.join(release, name), text);
  signing.remove();
  writeFileSync(own, "the old one", { mode: 0o755 });
  writeFileSync(path.join(updates, "new.AppImage"), newOne);
  const one = { version: "9.9.9", sums: hash(sums) };
  writeFileSync(path.join(updates, "updates.json"), JSON.stringify({ ...more, auto, asked: "9.9.9", offered: "9.9.9", waiting: [{ ...one, urgent: false, waited: 0, at: Date.now() }], ready: { ...one, file: "new.AppImage", hash: hash(newOne) } }));
  Object.assign(process.env, { MOOSE_TEST_APPIMAGE: own, MOOSE_TEST_RELEASE: release });
  return { dir, own, kept: () => JSON.parse(readFileSync(path.join(updates, "updates.json"), "utf8")) };
}

/// The same once it is open, and what it did since: `restart` is the person's word for the update.
/// `auto`: by itself, as it starts; `answer`: the button pressed at each question.
async function updating(newOne: string, { auto = false, answer = 0, more = {} } = {}) {
  const { dir, own, kept } = updatable(newOne, more, auto);
  const open = async () => {
    process.env.MOOSE_TEST_ANSWER = `${answer}`;
    const opened = await launch(dir, ["-r", "./tests/update-start.cjs"]).finally(() => delete process.env.MOOSE_TEST_ANSWER);
    await expect.poll(() => seen(opened.app)).toBe(true);
    return opened;
  };
  let { app, page } = await open();
  // What it says of a version that is out is no matter here.
  if (!auto) await app.evaluate(() => void (globalThis as unknown as { did: string[] }).did.splice(0));
  const did = () => app.evaluate(() => (globalThis as unknown as { did: string[] }).did);
  const copied = async () => {
    await expect.poll(() => app.evaluate(() => "copied" in globalThis)).toBe(true);
    await app.evaluate(() => {
      const { copied } = globalThis as unknown as { copied?: () => void };
      delete (globalThis as { copied?: unknown }).copied;
      copied!();
    });
  };
  const restart = () =>
    app.evaluate(({ Menu }) => {
      const file = Menu.getApplicationMenu()!.items.find((i) => i.label === "File")!;
      file.submenu!.items.find((i) => i.label === "Restart to Update to 9.9.9")!.click();
    });
  /// Its next start, as the person makes it.
  const next = async (ended = false) => {
    if (!ended) await app.evaluate(({ app }) => app.exit());
    ({ app, page } = await open());
    return app;
  };
  return { app, page, own, did, copied, restart, kept, next };
}
/// A version that starts once, before it takes the old one's place.
const RUNS = `#!/bin/sh\nfor one; do case "$one" in --try=*) printf 9.9.9 > "\${one#--try=}/ran";; esac; done\n`;

test("a new version that doesn't start here takes nothing's place, and the person is told", async () => {
  const { app, own, did, copied, restart } = await updating("#!/bin/sh\nexit 1\n");
  await restart();
  await copied();
  await expect.poll(did, { timeout: 10_000 }).toEqual(["Moose 9.9.9 doesn't start on this computer"]);
  expect([readFileSync(own, "utf8"), existsSync(`${own}.new`)]).toEqual(["the old one", false]);
  await app.evaluate(({ app }) => app.exit());
});

test("one whose start ended without a word stays ready, as something else may have taken it over", async () => {
  const { app, own, did, copied, restart, kept } = await updating("#!/bin/sh\nexit 0\n");
  await restart();
  await copied();
  await expect.poll(did, { timeout: 10_000 }).toEqual(["Moose 9.9.9 wasn't installed"]);
  expect([readFileSync(own, "utf8"), existsSync(`${own}.new`)]).toEqual(["the old one", false]);
  expect([kept().failed, kept().trying, kept().ready.version]).toEqual([null, null, "9.9.9"]);
  await app.evaluate(({ app }) => app.exit());
});

for (const [what, script, least] of [
  ["hangs", "sleep 100", 14_000],
  ["is kept from starting by something else", "exit 0", 0],
] as const) {
  test(`a new version that ${what} as the app starts is tried at two starts, for seconds only, and then the person is asked once`, async () => {
    const starts = path.join(mkdtempSync(path.join(tmpdir(), "moose-starts-")), "starts");
    const since = Date.now();
    const { own, did, kept, next } = await updating(`#!/bin/sh\necho >> ${starts}\n${script}\n`, { auto: true, answer: 1 });
    expect(Date.now() - since).toBeGreaterThan(least);
    expect(Date.now() - since).toBeLessThan(30_000);
    expect([readFileSync(own, "utf8"), existsSync(`${own}.new`), await did()]).toEqual(["the old one", false, []]);
    expect([kept().failed, kept().trying, kept().ready.version, kept().late]).toEqual([null, null, "9.9.9", { version: "9.9.9", times: 1 }]);
    let app = await next();
    await expect.poll(did).toEqual(["Moose 9.9.9 is ready"]);
    expect(await app.evaluate(() => (globalThis as unknown as { buttons: string[][] }).buttons)).toEqual([["Restart to Update", "Later"]]);
    await expect.poll(() => kept().offered).toBe("9.9.9");
    const third = Date.now();
    app = await next();
    expect(Date.now() - third).toBeLessThan(8_000);
    await new Promise((later) => setTimeout(later, 2_000));
    expect([await did(), readFileSync(starts, "utf8").length, kept().failed, kept().ready.version]).toEqual([[], 2, null, "9.9.9"]);
    await app.evaluate(({ app }) => app.exit());
  });
}

test("the old version, started just as the new one took its place, gives way to it", async () => {
  const { dir, own } = updatable(RUNS, { trying: "9.9.9" });
  writeFileSync(own, RUNS);
  const app = await electron.launch({ args: ["-r", "./tests/update-start.cjs", ".", LINK], cwd: root, env: { ...process.env, XDG_CONFIG_HOME: dir } });
  await expect.poll(() => app.evaluate(() => (globalThis as unknown as { did: string[] }).did)).toEqual([`opens again with ${LINK}`, "ends"]);
  expect(readFileSync(own, "utf8")).toBe(RUNS);
  await app.evaluate(({ app }) => app.exit());
});

test("a version too slow for the app's start gets in once the person says so, and a link opened meanwhile isn't lost", async () => {
  const slow = RUNS.replace("\n", "\nsleep 20\n");
  const { app, own, did, copied } = await updating(slow, { auto: true, more: { late: { version: "9.9.9", times: 1 } } });
  await expect.poll(did).toEqual(["Moose 9.9.9 is ready"]);
  await copied();
  await expect.poll(did, { timeout: 40_000 }).toEqual(["Moose 9.9.9 is ready", "opens again", "ends"]);
  expect(readFileSync(own, "utf8")).toBe(slow);
  await app.evaluate(({ app }, link) => {
    app.emit("will-quit", { preventDefault() {} });
    app.emit("second-instance", {}, ["moose"]);
    app.emit("quit", {}, 0);
    app.emit("second-instance", {}, ["moose", link]);
    app.emit("quit", {}, 0);
  }, LINK);
  expect((await did()).slice(3)).toEqual([`opens again with ${LINK}`]);
  await app.evaluate(({ app }) => app.exit());
});

for (const slowly of [false, true]) {
  test(`the app ends at once while ${slowly ? "the disk doesn't say how much room it has for an update" : "the releases page doesn't answer"}`, async () => {
    process.env.MOOSE_TEST_SILENT = "1";
    const { app, restart, kept } = await updating(RUNS).finally(() => delete process.env.MOOSE_TEST_SILENT);
    if (slowly) {
      await app.evaluate(() => {
        process.getBuiltinModule("node:fs").promises.statfs = () => new Promise<never>(() => {});
        process.getBuiltinModule("node:module").syncBuiltinESMExports();
      });
    }
    await restart();
    const closed = app.waitForEvent("close");
    const since = Date.now();
    await app.evaluate(({ app }) => {
      app.quit = (globalThis as unknown as { quit: () => void }).quit;
      setTimeout(app.quit, 100);
    });
    await closed;
    expect(Date.now() - since).toBeLessThan(5_000);
    expect([kept().failed ?? null, kept().trying ?? null, kept().ready.version]).toEqual([null, null, "9.9.9"]);
  });
}

for (const where of ["as it looks for room for an update", "in the middle of an update's copy"]) {
  test(`a disk that stops answering ${where} doesn't keep the app from ending, and the old version stays`, async () => {
    test.skip(process.platform === "win32", "needs a file that never answers");
    const { app, own, restart, kept, next, did } = await updating(RUNS);
    const dir = path.dirname(own);
    // Reading it waits in the system itself, as for a disk that is gone.
    const [never, relaunched] = [path.join(dir, "never"), path.join(dir, "relaunched")];
    execFileSync("mkfifo", [never]);
    await app.evaluate(({ app }, { never, relaunched, copies }) => {
      const { appendFileSync, writeFileSync, promises } = process.getBuiltinModule("node:fs");
      const { readFile } = promises;
      if (copies) promises.copyFile = (async (_from: string, to: string) => (writeFileSync(to, "half"), readFile(never))) as unknown as typeof promises.copyFile;
      else promises.statfs = (() => readFile(never)) as unknown as typeof promises.statfs;
      process.getBuiltinModule("node:module").syncBuiltinESMExports();
      app.relaunch = (how) => appendFileSync(relaunched, `${how?.args?.at(-1)}\n`);
      app.quit = (globalThis as unknown as { quit: () => void }).quit;
    }, { never, relaunched, copies: where.includes("copy") });
    await restart();
    if (where.includes("copy")) await expect.poll(() => existsSync(`${own}.new`) && readFileSync(`${own}.new`, "utf8")).toBe("half");
    else await new Promise((later) => setTimeout(later, 1_000));
    const closed = app.waitForEvent("close");
    const since = Date.now();
    await app.evaluate(({ app }, link) => {
      setTimeout(app.quit, 100);
      setTimeout(() => app.emit("second-instance", {}, ["moose", link]), 2_000);
    }, LINK);
    await closed;
    expect(Date.now() - since).toBeLessThan(15_000);
    expect([readFileSync(own, "utf8"), readFileSync(relaunched, "utf8")]).toEqual(["the old one", `${LINK}\n`]);
    expect([kept().failed ?? null, kept().trying ?? null, kept().ready.version]).toEqual([null, null, "9.9.9"]);
    const again = await next(true);
    expect([await did(), existsSync(`${own}.new`)]).toEqual([[], false]);
    await again.evaluate(({ app }) => app.exit());
  });
}

test("a choice made just before the app ends is kept", async () => {
  const dir = home({ closeToTray: false });
  const { app } = await launch(dir);
  await expect.poll(() => seen(app)).toBe(true);
  const closed = app.waitForEvent("close");
  await app.evaluate(({ app, Menu }) => {
    const all = Menu.getApplicationMenu()!.items.flatMap((i) => i.submenu?.items ?? []);
    all.find((i) => i.label.startsWith("Keep Running"))!.click();
    app.quit();
  });
  await closed;
  expect(JSON.parse(readFileSync(path.join(dir, "Moose", "state.json"), "utf8")).closeToTray).toBe(true);
});

test("a message that couldn't be sent doesn't hold back the question about a version no start tries any more", async () => {
  process.env.MOOSE_TEST_BUSY = "1";
  const { app, did } = await updating("#!/bin/sh\nexit 0\n", { auto: true, answer: 1, more: { late: { version: "9.9.9", times: 1 } } }).finally(() => delete process.env.MOOSE_TEST_BUSY);
  await expect.poll(did).toEqual(["Moose 9.9.9 is ready"]);
  await app.evaluate(({ app }) => app.exit());
});

const LINK = "moose://a.example/invite#x";
test("opened as it ends, the app opens again, once and with the last link", async () => {
  const { app } = await launch(home());
  await expect.poll(() => seen(app)).toBe(true);
  const again = await app.evaluate(({ app }, link) => {
    const again: { args?: string[] }[] = [];
    app.quit = () => {};
    app.relaunch = (how) => void again.push(how ?? {});
    app.emit("second-instance", {}, ["moose"]);
    const before = again.length;
    app.emit("will-quit", { preventDefault() {} });
    app.emit("second-instance", {}, ["moose"]);
    app.emit("second-instance", {}, ["moose", "moose://b.example/invite#y"]);
    app.emit("second-instance", {}, ["moose", link]);
    app.emit("second-instance", {}, ["moose"]);
    app.emit("quit", {}, 0);
    return { before, args: again.map(({ args }) => args) };
  }, LINK);
  expect([again.before, again.args.length]).toEqual([0, 1]);
  expect(again.args[0]).not.toContain("--hidden");
  expect(again.args[0]!.at(-1)).toBe(LINK);
  await app.evaluate(({ app }) => app.exit());
});

test("a call that begins while an update is copied into place goes on, and none can begin once it goes ahead", async () => {
  const { app, page, own, did, copied, restart } = await updating(RUNS);
  // Stands for the button that begins a call.
  await page.evaluate(() => {
    const { mooseDesktop } = window as unknown as { mooseDesktop: { restartable(can: boolean, busy: boolean): void } };
    mooseDesktop.restartable(true, false);
    const call = Object.assign(document.createElement("button"), { textContent: "Call", onclick: () => mooseDesktop.restartable(false, true) });
    call.style.cssText = "position: fixed; inset: 0; z-index: 9999";
    document.body.append(call);
    Object.assign(window, { hangUp: () => mooseDesktop.restartable(true, false), calls: 0 });
    call.addEventListener("click", () => (window as unknown as { calls: number }).calls++);
  });
  const calls = () => page.evaluate(() => (window as unknown as { calls: number }).calls);
  await restart();
  await expect.poll(() => app.evaluate(() => "copied" in globalThis)).toBe(true);
  await page.mouse.click(200, 200);
  await copied();
  await page.waitForTimeout(3_000);
  expect([await did(), readFileSync(own, "utf8"), await calls()]).toEqual([[], "the old one", 1]);
  // The page is the person's again.
  await page.mouse.click(200, 200);
  expect(await calls()).toBe(2);
  // After the call it asks, and goes ahead.
  await page.evaluate(() => (window as unknown as { hangUp(): void }).hangUp());
  await copied();
  await expect.poll(did, { timeout: 10_000 }).toEqual(["Moose 9.9.9 is ready", "opens again", "ends"]);
  expect(readFileSync(own, "utf8")).toBe(RUNS);
  await page.mouse.click(200, 200);
  expect(await calls()).toBe(2);
  await app.evaluate(({ app }) => app.exit());
});

for (const [when, more, arg] of [
  ["at login", [], "--hidden"],
  ["again in the tray after an update", ["-r", "./tests/updated-start.cjs"], "--updated"],
] as const) {
  test(`opened by the person while it starts ${when}, it shows its window`, async () => {
    const dir = home();
    mkdirSync(path.join(dir, "Moose", "updates"));
    writeFileSync(path.join(dir, "Moose", "updates", "updates.json"), JSON.stringify({ auto: true, hidden: true }));
    const args = ["-r", "./tests/slow-start.cjs", ...more];
    const env = { ...process.env, XDG_CONFIG_HOME: dir } as Record<string, string>;
    const cwd = path.resolve(import.meta.dirname, "..");
    const starting = electron.launch({ args: [...args, ".", arg], cwd, env });
    // The first has the app by then, and still starts.
    await expect.poll(() => readdirSync(path.join(dir, "Moose")).includes("SingletonLock"), { timeout: 30_000 }).toBe(true);
    spawnSync(path.join(cwd, "node_modules/electron/dist/electron"), ["--no-sandbox", "."], { cwd, env, timeout: 10_000 });
    const app = await starting;
    await app.firstWindow();
    await expect.poll(() => seen(app)).toBe(true);
    await app.close();
  });
}

test("a click on its icon while it still starts opens no window before its settings are read", async () => {
  const cwd = path.resolve(import.meta.dirname, "..");
  const app = await electron.launch({ args: ["-r", "./tests/slow-start.cjs", "."], cwd, env: { ...process.env, XDG_CONFIG_HOME: home() } });
  // As macOS tells it.
  const windows = await app.evaluate(({ app, BrowserWindow }) => (app.emit("activate", {}, false), BrowserWindow.getAllWindows().length));
  expect(windows).toBe(0);
  const page = await app.firstWindow();
  await page.waitForURL(`${SERVER}/**`, { waitUntil: "domcontentloaded" });
  // Not within the call: as its window comes up it can be gone before that is answered.
  const closed = app.waitForEvent("close");
  await app.evaluate(({ app }) => void setTimeout(() => app.exit(), 100));
  await closed;
});

// The start of a new version before it is put in place, and what keeps the
// app from being the only one: both end, or begin, without this test's hands.
const program = createRequire(import.meta.url)("electron") as unknown as string;
const root = path.resolve(import.meta.dirname, "..");
const run = (dir: string, args: string[]) =>
  spawnSync(program, ["--no-sandbox", ...args], { cwd: root, encoding: "utf8", timeout: 60_000, env: { ...process.env, XDG_CONFIG_HOME: dir } });

test("a start to try a version shows nothing, changes nothing and ends", async () => {
  const dir = home({ width: 700 });
  const state = path.join(dir, "Moose", "state.json");
  const [was, files] = [readFileSync(state, "utf8"), readdirSync(path.join(dir, "Moose"))];
  // Beside the app that runs, as when it updates itself.
  const { app } = await launch(dir);
  await expect.poll(() => seen(app)).toBe(true);
  const tried = mkdtempSync(path.join(tmpdir(), "moose-try-"));
  expect(run(dir, [".", `--try=${tried}`]).status).toBe(0);
  expect(readFileSync(path.join(tried, "ran"), "utf8")).toBe(JSON.parse(readFileSync(path.join(root, "package.json"), "utf8")).version);
  expect(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().length)).toBe(1);
  await app.evaluate(({ app }) => app.exit());
  // With no other running it still touches nothing of the person's.
  const alone = home({ width: 700 });
  expect(run(alone, [".", `--try=${tried}`]).status).toBe(0);
  expect([readFileSync(path.join(alone, "Moose", "state.json"), "utf8"), readdirSync(path.join(alone, "Moose"))]).toEqual([was, files]);
});

test("a version whose page can't be shown doesn't say that it runs", () => {
  const tried = mkdtempSync(path.join(tmpdir(), "moose-try-"));
  for (const what of ["no-page.cjs", "page-ends.cjs"]) {
    expect(run(home(), ["-r", `./tests/${what}`, ".", `--try=${tried}`]).status, what).toBe(1);
    expect(existsSync(path.join(tried, "ran")), what).toBe(false);
  }
});

test("a version that can't say that it runs ends all the same, without a word on the screen", () => {
  const tried = mkdtempSync(path.join(tmpdir(), "moose-try-"));
  mkdirSync(path.join(tried, "ran"));
  expect(run(home(), [".", `--try=${tried}`]).status).toBe(1);
});

test("what the page asks for again comes from the server, however long it may be kept", async () => {
  let asked = 0;
  const kept = createServer((request, response) => {
    if (request.url !== "/.well-known/moose/server") return response.writeHead(404).end();
    response.writeHead(200, { "cache-control": "max-age=3600" }).end(String(++asked));
  });
  await new Promise<void>((done) => kept.listen(0, done));
  const { app, page } = await launch(home({ servers: [`http://localhost:${(kept.address() as { port: number }).port}`] }));
  const ask = () => page.evaluate(() => fetch("/.well-known/moose/server", { cache: "no-store" }).then((r) => r.text()));
  try {
    const first = Number(await ask());
    expect(Number(await ask())).toBeGreaterThan(first);
  } finally {
    await app.close();
    kept.close();
  }
});

test("a download the page gives up or leaves lets its connection go", async () => {
  // Six are all that a server gets over HTTP/1.1.
  const open = new Set<string>();
  const slow = createServer((request, response) => {
    const { url = "" } = request;
    if (url === "/v1/small") return response.end("ok");
    if (!url.startsWith("/v1/media/")) return response.writeHead(404).end();
    open.add(url);
    response.writeHead(200, { "content-type": "application/octet-stream" }).write("a");
    const drip = setInterval(() => response.write(Buffer.alloc(16_384)), 100);
    response.on("close", () => (clearInterval(drip), open.delete(url)));
  });
  await new Promise<void>((done) => slow.listen(0, done));
  const { app, page } = await launch(home({ servers: [`http://localhost:${(slow.address() as { port: number }).port}`] }));
  const begin = (from: number, abort: boolean) =>
    page.evaluate(
      ([from, abort]) =>
        Promise.all(
          Array.from({ length: 6 }, async (_, i) => {
            const given = new AbortController();
            const response = await fetch(`/v1/media/${(from as number) + i}`, { signal: given.signal });
            await response.body!.getReader().read();
            if (abort) given.abort();
          }),
        ),
      [from, abort] as const,
    );
  try {
    await begin(0, true);
    expect(await page.evaluate(() => fetch("/v1/small", { signal: AbortSignal.timeout(5_000) }).then((r) => r.text()))).toBe("ok");
    await expect.poll(() => open.size).toBe(0);
    await begin(6, false);
    expect(open.size).toBe(6);
    await app.evaluate(({ BrowserWindow }) => void BrowserWindow.getAllWindows()[0].loadURL("moose-app://setup/index.html"));
    await expect.poll(() => open.size).toBe(0);
  } finally {
    await app.evaluate(({ app }) => app.exit());
    slow.closeAllConnections();
    slow.close();
  }
});

test("an empty folder in the place of the app's mark doesn't keep it from opening", async () => {
  test.skip(process.platform !== "linux", "other systems keep that otherwise");
  const dir = home();
  mkdirSync(path.join(dir, "Moose", "SingletonLock"));
  const { app } = await launch(dir);
  await expect.poll(() => seen(app)).toBe(true);
  await app.evaluate(({ app }) => app.exit());
});

test("the mark of an app that was open under another name of this computer doesn't either", async () => {
  test.skip(process.platform !== "linux", "other systems keep that otherwise");
  const dir = home();
  symlinkSync("another-computer-123", path.join(dir, "Moose", "SingletonLock"));
  const { app } = await launch(dir);
  await expect.poll(() => seen(app)).toBe(true);
  await app.evaluate(({ app }) => app.exit());
});

test("a file of someone's there is named, and stays", () => {
  test.skip(process.platform !== "linux", "other systems keep that otherwise");
  const dir = home();
  const lock = path.join(dir, "Moose", "SingletonLock");
  writeFileSync(lock, "mine");
  process.env.MOOSE_TEST_SAID = path.join(dir, "said");
  expect(run(dir, ["-r", "./tests/lock-start.cjs", "."]).status).toBe(0);
  expect(readFileSync(process.env.MOOSE_TEST_SAID, "utf8")).toContain(lock);
  expect(readFileSync(lock, "utf8")).toBe("mine");
});
