// @ts-check
// The Moose desktop app. It shows the web app from its own files under
// the address of the server it talks to, so the page works exactly as on
// the website while its code comes from this package, never from a server
// (docs/adr/0001-technology-stack.md, "the end-to-end guarantee").
// Everything else (the API, other servers, the WebSocket) goes to the
// network unchanged.

import {
  app,
  BrowserWindow,
  desktopCapturer,
  dialog,
  globalShortcut,
  ipcMain,
  Menu,
  nativeTheme,
  net,
  powerMonitor,
  protocol,
  safeStorage,
  screen,
  session,
  shell,
  Tray,
  utilityProcess,
  webContents,
} from "electron";
import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readdir, readFile, rename, rm, statfs, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { setTimeout as later } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { APP } from "./name.js";
import { idleClock } from "./idle.js";
import { keyStore } from "./keys.js";
import { autostartEntry, LOGIN_ARG, refreshedEntry } from "./login.js";
import { inLocksPlace, mayWrite } from "./lock.js";
import { isAppOrigin, isAppPage, isAppRoot, isMovePage, linkFromAppLink, mayMove, mayNavigate, pageOf, serverToOpen } from "./setup/routes.js";
import { freeSpace } from "./space.js";
import { ANY, dropOld, keepSpare, keptOf, mendDatabases, nameOf, refused, tellMended, toldOf } from "./mend.js";
import { inSight, LEAST, sizeOn } from "./size.js";
import { patiently } from "./patience.js";
import { accelerator, mayCaptureScreen, mayCheck, mayRequest, pageOrigin } from "./permissions.js";
import { makePreview, pinnedFetch } from "./preview.js";
import { argsAgain, FILE_MS, Installs, ownFile, UPDATED_ARG } from "./install.js";
import { selfUpdate } from "./selfUpdate.js";
import { tried, triedIn } from "./trial.js";
import { isNewer, newerVersion, releaseFile, RELEASES, versionAt } from "./update.js";
import { visit } from "./visitor.js";
import { checkServer, LATE_MS, serverAt, WAY, WHOLE_MS, withinLimit } from "./webcheck.js";

const here = path.dirname(fileURLToPath(import.meta.url));
/// The app's id on Windows, the same as the installer's (electron-builder.yml
/// `appId`): its notifications show the installed shortcut's name and icon.
const WINDOWS_ID = "io.github.commvnist.moose";
const SETUP_URL = "moose-app://setup/index.html";

// A server's NEL and Report-To headers would have Chromium tell any address
// they name how requests went. Neither a session nor a request can refuse
// that, so it is off for the whole app, which has no use for it.
app.commandLine.appendSwitch("disable-features", "NetworkErrorLogging");

const TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".wasm": "application/wasm",
  ".svg": "image/svg+xml",
  ".json": "application/json",
  ".png": "image/png",
  ".woff2": "font/woff2",
};

/// `describePage` in a process of its own, ended after two seconds: this
/// one keeps every window and a call going, and the page is a stranger's.
/** @returns {Promise<import("./preview.js").PageDescription>} */
function describeApart(/** @type {string} */ html, /** @type {URL} */ url) {
  return new Promise((resolve, reject) => {
    const reader = utilityProcess.fork(path.join(here, "describe.js"), [], { serviceName: "Link previews" });
    const late = setTimeout(() => reader.kill(), 2000);
    reader.once("message", (found) => {
      resolve({ ...found, image: found.image && new URL(found.image) });
      reader.kill();
    });
    reader.once("exit", () => {
      clearTimeout(late);
      reject(new Error("the page couldn't be read in time"));
    });
    reader.postMessage({ html, url: url.href });
  });
}

/// The server's own headers for the app (crates/server/src/web.rs
/// `security_headers`, also in the Android app's AppWebViewClient): only
/// the app's files run, and connections may reach other servers, over TLS
/// when the page came over TLS.
function appHeaders(/** @type {URL} */ url) {
  const connect = url.protocol === "https:" ? "wss: https:" : "ws: wss: http: https:";
  return {
    "content-security-policy":
      "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; " +
      `connect-src 'self' ${connect}; img-src 'self' data: blob:; media-src blob:; style-src 'self'; ` +
      "font-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
    "x-content-type-options": "nosniff",
    "referrer-policy": "no-referrer",
    "permissions-policy":
      "publickey-credentials-create=(self), publickey-credentials-get=(self), microphone=(self), camera=(self), geolocation=()",
  };
}

/// The screen picker's: its thumbnails are data: images.
const PICKER_HEADERS = {
  "content-security-policy":
    "default-src 'none'; script-src 'self'; style-src 'self'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
  "x-content-type-options": "nosniff",
  "referrer-policy": "no-referrer",
};

/// The website check's.
const CHECK_HEADERS = {
  "content-security-policy":
    "default-src 'none'; script-src 'self'; style-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
  "x-content-type-options": "nosniff",
  "referrer-policy": "no-referrer",
};

/// The setup page's, which asks the server someone names whether it is one.
/// Its own policy (setup/index.html) says which addresses it may ask.
const SETUP_HEADERS = {
  ...CHECK_HEADERS,
  "content-security-policy":
    "default-src 'none'; script-src 'self'; style-src 'self'; connect-src https: http:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
};

/// The files under `dir`, by the path they are served at ("/assets/x.js").
/** @returns {Promise<Map<string, string>>} */
async function filesOf(/** @type {string} */ dir, prefix = "") {
  const files = new Map();
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      for (const [served, file] of await filesOf(full, `${prefix}/${entry.name}`)) files.set(served, file);
    } else if (entry.isFile()) {
      files.set(`${prefix}/${entry.name}`, full);
    }
  }
  return files;
}

async function respond(/** @type {string} */ file, /** @type {Record<string, string>} */ headers) {
  const type = TYPES[/** @type {keyof typeof TYPES} */ (path.extname(file))] ?? "application/octet-stream";
  return new Response(await readFile(file), { headers: { "content-type": type, "cache-control": "no-cache", ...headers } });
}

/// The servers whose page said that somebody is signed in, latest first: each
/// holds an account of this person's (its keys live under its origin).
/// The latest opens at start; File lists them all, and the setup page, which
/// also takes one off.
/** @type {string[]} */
let servers = [];
/// What the page of each said its community is called.
/** @type {Map<string, string>} */
const names = new Map();
/// Those where nobody is signed in any more: still on the list, for whoever
/// signs in again, and no longer among the other servers a page shows.
/** @type {Set<string>} */
let signedOut = new Set();
/// Those with something unread as their page was open last. No page but the
/// one shown runs, and no push reaches this app, so it hears of nothing later.
/** @type {Set<string>} */
let unreadAt = new Set();
/// Windows and Linux keep the app in the tray (a call goes on, and
/// notifications come) when its window closes; macOS keeps it in the Dock.
const TRAY = process.platform !== "darwin";
/// Whether closing the window keeps the app running in the tray, which
/// the person can change (File menu, and the tray's): on at first on
/// Windows; off on Linux, where some desktops (GNOME's) show no tray to
/// bring the window back from.
let closeToTray = process.platform === "win32";
/// The newer version the person was last told of, so each is told once; the
/// menus go on offering it.
let toldVersion = "";
/// Light or dark, as chosen in Settings › Appearance of the page that was
/// open last: the title bar, menus and the app's other windows go with it.
/** @type {"system" | "light" | "dark"} */
let theme = "system";
const statePath = () => path.join(app.getPath("userData"), "state.json");

async function loadState() {
  let saved;
  try {
    saved = JSON.parse(await readFile(statePath(), "utf8"));
  } catch (error) {
    if (/** @type {NodeJS.ErrnoException} */ (error).code !== "ENOENT") {
      console.error(`couldn't read the saved servers (${statePath()}), starting without them: ${error}`);
    }
    return;
  }
  if (typeof saved?.closeToTray === "boolean") closeToTray = saved.closeToTray && TRAY;
  if (typeof saved?.toldVersion === "string") toldVersion = saved.toldVersion;
  if (saved?.theme === "light" || saved?.theme === "dark") nativeTheme.themeSource = theme = saved.theme;
  const list = saved?.servers;
  servers = (Array.isArray(list) ? list : []).flatMap((origin) => {
    try {
      const url = new URL(origin);
      return isAppOrigin(url) && url.origin === origin ? [origin] : [];
    } catch {
      return [];
    }
  });
  for (const origin of servers) appOrigins.add(origin);
  const listed = (/** @type {unknown} */ origins) => new Set(servers.filter((origin) => Array.isArray(origins) && origins.includes(origin)));
  signedOut = listed(saved?.signedOut);
  unreadAt = listed(saved?.unreadAt);
  for (const origin of servers) {
    const name = saved?.names?.[origin];
    if (typeof name === "string") names.set(origin, name);
  }
}

/// Saves run one after another, each written whole beside the file, to the
/// disk itself, and then renamed over it, so that a crash mid-write or a
/// computer that loses its power keeps the previous list.
let saving = Promise.resolve();

function saveState() {
  const text = JSON.stringify({ servers, names: Object.fromEntries(names), signedOut: [...signedOut], unreadAt: [...unreadAt], closeToTray, toldVersion, theme });
  saving = saving
    .then(() => writeFile(`${statePath()}.tmp`, text, { flush: true }))
    .then(() => rename(`${statePath()}.tmp`, statePath()))
    .catch((error) => console.error(`couldn't save the servers and settings (${statePath()}): ${error}`));
}

function rememberServer(/** @type {string} */ origin) {
  const anew = signedOut.delete(origin);
  if (servers[0] === origin && !anew) return;
  servers = [origin, ...servers.filter((o) => o !== origin)];
  serversChanged();
  menu();
}

/// Takes a server off the list. What the app keeps of it stays.
function forgetServer(/** @type {string} */ origin) {
  servers = servers.filter((o) => o !== origin);
  for (const kept of [names, signedOut, unreadAt]) kept.delete(origin);
  serversChanged();
  menu();
}

/// Saves the list, and has the pages that show it ask for it again. What is on
/// it goes only in the answer to them.
function serversChanged() {
  saveState();
  for (const window of BrowserWindow.getAllWindows()) window.webContents.send("moose:servers-changed");
}

/// Notes whether the page of `origin` has something unread.
function noteUnread(/** @type {string} */ origin, /** @type {boolean} */ unread) {
  if (!servers.includes(origin) || unreadAt.has(origin) === unread) return;
  if (unread) unreadAt.add(origin);
  else unreadAt.delete(origin);
  serversChanged();
}

/// The setup page with the servers listed, and `to` filled in.
function setupUrl(to = "") {
  const url = new URL(SETUP_URL);
  if (servers.length) url.searchParams.set("servers", servers.join(","));
  if (to) url.searchParams.set("to", to);
  return url.href;
}

function setCloseToTray(/** @type {boolean} */ on) {
  closeToTray = on && TRAY;
  saveState();
  menu();
}

/// How long the app's end waits for the disk, and then for Chromium to write what it still has.
const END_MS = 10_000;
const FLUSH_MS = 500;
/// Whether something of this process still waits for a file.
const onDisk = () => process.getActiveResourcesInfo().some((one) => one.startsWith("FSReq"));

/// Where Linux looks for programs to start at login.
const autostartPath = () =>
  path.join(process.env.XDG_CONFIG_HOME || path.join(os.homedir(), ".config"), "autostart", "moose.desktop");

/// An AppImage runs from a temporary mount; APPIMAGE names the file.
const programPath = () => process.env.APPIMAGE || process.execPath;

/// Brings Linux's entry that opens the app at login up to date, if there is
/// one: an update can leave it naming a program that has moved.
async function refreshLogin() {
  try {
    if (process.platform === "linux" && existsSync(autostartPath())) {
      const kept = await readFile(autostartPath(), "utf8");
      const entry = refreshedEntry(kept, programPath());
      if (entry && entry !== kept) await writeFile(autostartPath(), entry);
    }
  } catch (error) {
    console.error(`couldn't bring the entry that opens the app at login up to date: ${error}`);
  }
}

/// Whether the app opens (in the tray) when the person logs in.
function opensAtLogin() {
  if (process.platform === "linux") return existsSync(autostartPath());
  return app.getLoginItemSettings({ args: [LOGIN_ARG] }).openAtLogin;
}

async function setOpenAtLogin(/** @type {boolean} */ on) {
  try {
    if (process.platform !== "linux") {
      app.setLoginItemSettings({ openAtLogin: on, args: [LOGIN_ARG] });
    } else if (!on) {
      await rm(autostartPath(), { force: true });
    } else {
      const entry = autostartEntry(programPath());
      if (!entry) throw new Error("the app's path can't be written in an autostart entry");
      await mkdir(path.dirname(autostartPath()), { recursive: true });
      await writeFile(autostartPath(), entry);
    }
  } catch (error) {
    console.error(`couldn't ${on ? "add the app to" : "remove the app from"} the programs opened at login: ${error}`);
    dialog.showErrorBox(APP, `Couldn't change whether ${APP} opens at login: ${error}`);
  }
  menu();
}

/// Opens an address in the person's browser instead: web links in chat.
function openOutside(/** @type {string} */ href) {
  let url;
  try {
    url = new URL(href);
  } catch {
    return;
  }
  if (url.protocol === "https:" || url.protocol === "http:" || url.protocol === "mailto:") {
    shell.openExternal(url.href).catch((error) => console.error(`couldn't open ${url.origin} in the browser: ${error}`));
  }
}

/// Where RELEASES leads, which names the newest release. Asked without
/// cookies, in a session apart that keeps none, and without naming the
/// app's version, the system or its language.
/** @returns {Promise<string>} */
function newestRelease() {
  return new Promise((resolve, reject) => {
    const request = net.request({
      method: "HEAD",
      url: RELEASES,
      session: session.fromPartition("updates"),
      credentials: "omit",
      redirect: "manual",
    });
    request.setHeader("User-Agent", APP);
    request.setHeader("Accept-Language", "en");
    // Not followed, a redirect ends the request with an error, after this.
    request.on("redirect", (_status, _method, to) => resolve(to));
    request.on("response", (response) => reject(new Error(`the releases page answered ${response.statusCode}`)));
    request.on("error", reject);
    request.end();
    // Too late does nothing where the answer has come by then.
    setTimeout(() => {
      reject(new Error("the releases page didn't answer in time"));
      request.abort();
    }, 30_000);
  });
}

/// The keys that sign releases, deploy/release-signers: packed beside the
/// app's code (electron-builder.yml).
const signersPath = () => (app.isPackaged ? path.join(here, "..", "release-signers") : path.join(here, "..", "..", "deploy", "release-signers"));

/// One answer from the network for the website check: `take` is given its
/// body, unpacked as a page's would be. It comes to this process and no page.
/// With `onward`, a redirect to another HTTPS address is followed.
/** @returns {Promise<import("./webcheck.js").Head>} */
function askFor(
  /** @type {Electron.ClientRequestConstructorOptions} */ options,
  /** @type {[string, string][]} */ headers,
  /** @type {import("./webcheck.js").Take} */ take,
  /** @type {AbortSignal} */ ended,
  onward = false,
) {
  return new Promise((resolve, reject) => {
    const request = net.request({ cache: "no-store", ...options, redirect: "manual" });
    for (const [name, value] of headers) request.setHeader(name, value);
    let over = false;
    const end = (/** @type {() => void} */ settle) => {
      over = true;
      clearTimeout(late);
      ended.removeEventListener("abort", stopped);
      settle();
    };
    const fail = (/** @type {Error} */ error) => {
      end(() => reject(error));
      request.abort();
    };
    const stopped = () => fail(new Error("asked for no longer"));
    const late = setTimeout(() => fail(new Error("no answer in time")), LATE_MS);
    ended.addEventListener("abort", stopped);
    let hops = 0;
    request.on("redirect", (status, _method, to) => {
      if (!onward) end(() => resolve({ status, headers: [] }));
      else if (to.startsWith("https://") && ++hops <= 5) request.followRedirect();
      else fail(new Error("leads elsewhere"));
    });
    request.on("response", (response) => {
      response.on("data", (part) => {
        if (over) return;
        late.refresh();
        try {
          take(part);
        } catch (error) {
          fail(/** @type {Error} */ (error));
        }
      });
      response.on("end", () => {
        const raw = response.rawHeaders;
        const sent = raw.flatMap((name, i) => (i % 2 ? [] : [/** @type {[string, string]} */ ([name, raw[i + 1]])]));
        end(() => resolve({ status: response.statusCode, headers: sent }));
      });
      response.on("error", fail);
    });
    request.on("error", fail);
    if (ended.aborted) stopped();
    else request.end();
  });
}

/// One file of the release `version`, its parts given to `take`; its status.
const releaseGet = async (/** @type {string} */ version, /** @type {string} */ file, /** @type {import("./webcheck.js").Take} */ take, /** @type {AbortSignal} */ ended) =>
  (
    await askFor(
      { url: releaseFile(version, file), session: session.fromPartition("updates"), credentials: "omit" },
      [["User-Agent", APP], ["Accept-Language", "en"]],
      take,
      ended,
      true,
    )
  ).status;

/// The updates that install themselves (install.js), or null where the app
/// only tells of new versions.
const installs = () => {
  const name = app.isPackaged && ownFile({ platform: process.platform, arch: process.arch, appImage: process.env.APPIMAGE, appDir: process.env.APPDIR, resources: process.resourcesPath });
  if (!name) return null;
  return new Installs({
    dir: path.join(app.getPath("userData"), "updates"),
    name,
    current: app.getVersion(),
    signers: () => readFile(signersPath(), "utf8"),
    newest: async () => versionAt(await newestRelease()),
    get: (version, file, take, ended) => releaseGet(version, file, take, AbortSignal.any([ended, AbortSignal.timeout(file === name ? FILE_MS : WHOLE_MS)])),
  });
};

/// Compares a server's website with the releases (webcheck.js), as a visitor
/// who comes for the first time: in a session apart, emptied before.
async function checkWebsite(
  /** @type {{ origin: string, door: string | null }} */ { origin, door },
  /** @type {AbortSignal} */ closed,
) {
  const ended = AbortSignal.any([closed, AbortSignal.timeout(WHOLE_MS)]);
  const visitor = session.fromPartition("webcheck", { cache: false });
  await visitor.clearStorageData();
  await visitor.closeAllConnections();
  if (door) await visitor.cookies.set({ url: origin, name: WAY, value: door, path: "/", secure: true, httpOnly: true, sameSite: "lax" });
  const as = { platform: process.platform, chrome: process.versions.chrome };
  return checkServer({
    current: app.getVersion(),
    signers: await readFile(signersPath(), "utf8"),
    get: (path, packed, take) => {
      const { headers, priority, incremental } = visit(origin, path, { ...as, packed });
      const page = headers.some(([, value]) => value === "navigate");
      // Chromium takes a visit's headers only of a request with credentials.
      return askFor(
        { url: origin + path, session: visitor, credentials: "include", ...(page ? {} : { origin }), priority, priorityIncremental: incremental },
        headers,
        take,
        ended,
      );
    },
    newest: async () => {
      const version = versionAt(await newestRelease());
      if (!version) throw new Error("the releases page names no version");
      return version;
    },
    fetch: async (version, file) => {
      /** @type {Uint8Array[]} */
      const parts = [];
      const status = await releaseGet(version, file, withinLimit((part) => parts.push(part)), ended);
      if (status !== 200) throw new Error(`answered ${status}`);
      return Buffer.concat(parts);
    },
  });
}

/// The window that checks a server's website, one at a time.
/** @type {BrowserWindow | null} */
let checking = null;

function openCheck() {
  if (checking) return checking.focus();
  const window = new BrowserWindow({
    width: 560,
    height: 640,
    minWidth: 360,
    minHeight: 420,
    title: "Check a server's website",
    backgroundColor: ground(),
    autoHideMenuBar: true,
    show: false,
    webPreferences: {
      preload: path.join(here, "check", "preload.cjs"),
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      webviewTag: false,
      navigateOnDragDrop: false,
    },
  });
  checking = window;
  const closed = new AbortController();
  window.removeMenu();
  window.webContents.ipc.handle("servers", () => servers.map((origin) => new URL(origin).host));
  window.webContents.ipc.handle("check", async (_event, /** @type {unknown} */ typed) => {
    const server = typeof typed === "string" ? serverAt(typed) : null;
    if (!server) return { kind: "address" };
    return { host: new URL(server.origin).host, ...(await checkWebsite(server, closed.signal)) };
  });
  window.once("ready-to-show", () => window.show());
  window.on("closed", () => {
    closed.abort();
    checking = null;
  });
  window.loadURL("moose-app://check/index.html").catch((error) => console.error(`couldn't open the website check: ${error}`));
}

// Electron warns of a page that didn't load by its whole address, which on
// Linux ends in the system's log. `guard` tells of it instead.
process.removeAllListeners("warning");
process.on("warning", (warning) => {
  if (!warning.message.includes("Failed to load URL")) console.warn(`${warning.name}: ${warning.message}`);
});

/// A page left for another before it loaded.
const ABORTED = -3;

/// Loads `url`. What goes wrong is told by `guard`.
function load(/** @type {Electron.WebContents} */ contents, /** @type {string} */ url) {
  contents.loadURL(url).catch(() => {});
}

/// What every window of the app's own pages may do.
/** @type {Electron.WebPreferences} */
const PAGE = {
  preload: path.join(here, "preload.cjs"),
  contextIsolation: true,
  sandbox: true,
  nodeIntegration: false,
  nodeIntegrationInWorker: false,
  webviewTag: false,
  navigateOnDragDrop: false,
  safeDialogs: true,
};

/// What a window has behind its page until that is drawn: `--canvas` of web/src/tokens.css.
const ground = () => (nativeTheme.shouldUseDarkColors ? "#16161b" : "#ffffff");

/// The windows accounts move in that are still to load, each with the one
/// address it was opened for.
/** @type {WeakMap<Electron.WebContents, string>} */
const moves = new WeakMap();

function guard(/** @type {Electron.WebContents} */ contents) {
  contents.setWindowOpenHandler(({ url, frameName }) => {
    // An account moving home, between two pages of the app. It opens by the
    // name the app's page gives it, which no link in a message has.
    const [from, to] = [URL.parse(contents.getURL()), URL.parse(url)];
    if (from && to && frameName.startsWith("move:") && appOrigins.has(from.origin) && mayMove(from, to)) {
      appOrigins.add(to.origin);
      return { action: "allow", overrideBrowserWindowOptions: { width: 900, height: 800, minWidth: 420, minHeight: 520, title: APP, backgroundColor: ground(), webPreferences: PAGE } };
    }
    openOutside(url);
    return { action: "deny" };
  });
  contents.on("did-create-window", (window, { url }) => {
    moves.set(window.webContents, new URL(url).href);
    // Without its page it is an empty window, and the page that opened it waits until it is closed.
    window.webContents.on("render-process-gone", () => setImmediate(() => window.isDestroyed() || window.destroy()));
  });
  contents.on("will-attach-webview", (event) => event.preventDefault());
  // A link holds secrets, so only its server is named.
  contents.on("did-fail-load", (_event, code, reason, href, isMainFrame) => {
    if (isMainFrame && code !== ABORTED) console.error(`couldn't open a page of ${URL.parse(href)?.host}: ${reason || code}`);
  });
  const check = (/** @type {Electron.Event<Electron.WebContentsWillNavigateEventParams>} */ event, outside = true) => {
    const move = moves.get(contents);
    moves.delete(contents);
    if (move && move === event.url && !contents.getURL()) return;
    /** @type {URL | null} */
    let to = null;
    try {
      const page = pageOf(new URL(event.url));
      if (mayNavigate(new URL(contents.getURL()), page)) to = page;
    } catch {
      to = null;
    }
    if (to) {
      appOrigins.add(to.origin);
      // Behind a door: opened at the page's own address, never asked of the server.
      if (to.href !== new URL(event.url).href) {
        event.preventDefault();
        load(contents, to.href);
      }
    } else {
      event.preventDefault();
      if (outside) openOutside(event.url);
    }
  };
  contents.on("will-navigate", (event) => check(event));
  contents.on("will-redirect", (event) => check(event, false));
}

/// The origins the window has opened app pages on. Only these get the
/// app's files; a request anywhere else goes to the network untouched.
const appOrigins = new Set();

async function serveApp(/** @type {Electron.Session} */ ses) {
  const webDir = path.join(here, "..", "web");
  const web = await filesOf(webDir).catch((error) => {
    throw new Error(`The app's pages are missing from ${webDir} (${error.code ?? error}). Build them with \`npm run web\`.`);
  });
  const setup = await filesOf(path.join(here, "setup"));
  const picker = await filesOf(path.join(here, "picker"));
  const check = await filesOf(path.join(here, "check"));

  /** @param {Request} request */
  const handle = (request) => {
    const url = new URL(request.url);
    if (request.method === "GET" && appOrigins.has(url.origin)) {
      const file = isAppPage(url) || isMovePage(url) ? web.get("/index.html") : web.get(url.pathname);
      if (file) return respond(file, appHeaders(url));
    }
    // Electron doesn't say how the page wants an answer from before to be
    // used, which would be one from hours ago to "is the server there?".
    return patiently((asked, more) => ses.fetch(asked, { ...more, cache: "no-store", bypassCustomProtocolHandlers: true }), request);
  };
  ses.protocol.handle("https", handle);
  ses.protocol.handle("http", handle);
  ses.protocol.handle("moose-app", (request) => {
    const url = new URL(request.url);
    if (url.host === "picker") {
      const file = picker.get(url.pathname);
      return file && !file.endsWith(".cjs") ? respond(file, PICKER_HEADERS) : new Response("Not found", { status: 404 });
    }
    if (url.host === "check") {
      // In the setup page's styles, which it shares.
      const file = check.get(url.pathname) ?? (url.pathname.endsWith(".css") ? setup.get(url.pathname) : undefined);
      return file && !file.endsWith(".cjs") ? respond(file, CHECK_HEADERS) : new Response("Not found", { status: 404 });
    }
    const file = url.host === "setup" ? setup.get(url.pathname) : undefined;
    return file ? respond(file, SETUP_HEADERS) : new Response("Not found", { status: 404 });
  });

  // The clipboard on any page; the microphone, camera, screen and notifications only on the app's own pages (permissions.js).
  ses.setPermissionRequestHandler((_contents, permission, callback, details) =>
    callback(mayRequest(permission, details, appOrigins)),
  );
  ses.setPermissionCheckHandler((_contents, permission, origin, details) => mayCheck(permission, origin, details, appOrigins));
  // Sharing a screen in a call: the person picks which, in the app's own
  // picker, or in the system's where macOS has one (15 and later).
  ses.setDisplayMediaRequestHandler(
    (request, callback) => {
      const contents = request.frame && webContents.fromFrame(request.frame);
      const owner = contents && BrowserWindow.fromWebContents(contents);
      if (!owner || !request.videoRequested || !mayCaptureScreen(request.securityOrigin, appOrigins)) {
        callback(null);
        return;
      }
      pickScreen(owner, request.audioRequested).then(
        (picked) => callback(picked ?? null),
        (error) => {
          console.error(`couldn't offer the screens to share: ${error}`);
          callback(null);
        },
      );
    },
    { useSystemPicker: true },
  );
}

/// Which screen or window to share, picked by the person in a dialog over
/// `owner`; null if they cancel. The system's sound goes too where Windows
/// can capture it and the person ticks the box for it, off by default:
/// Windows' loopback captures everything played, the call's own voices
/// included, which the others would then hear back.
/** @returns {Promise<Electron.Streams | null>} */
async function pickScreen(/** @type {BrowserWindow} */ owner, /** @type {boolean} */ audioRequested) {
  const found = await desktopCapturer.getSources({ types: ["screen", "window"], thumbnailSize: { width: 320, height: 180 } });
  const sound = audioRequested && process.platform === "win32";
  const picker = new BrowserWindow({
    parent: owner,
    modal: true,
    width: 760,
    height: 560,
    title: "Share your screen",
    backgroundColor: ground(),
    autoHideMenuBar: true,
    show: false,
    webPreferences: {
      preload: path.join(here, "picker", "preload.cjs"),
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      webviewTag: false,
      navigateOnDragDrop: false,
    },
  });
  /** @type {Electron.Streams | null} */
  let picked = null;
  picker.webContents.ipc.handle("sources", () => ({
    sound,
    sources: found
      // The app's own windows would show the call inside itself.
      .filter((s) => !BrowserWindow.getAllWindows().some((w) => w.getMediaSourceId() === s.id))
      .map((s) => ({
        id: s.id,
        name: s.name,
        kind: s.id.startsWith("screen:") ? "screen" : "window",
        thumbnail: s.thumbnail.toDataURL(),
      })),
  }));
  picker.webContents.ipc.handle("choose", (_event, /** @type {unknown} */ id, /** @type {unknown} */ withSound) => {
    const source = found.find((s) => s.id === id);
    if (source) picked = { video: source, ...(sound && withSound === true ? { audio: "loopback" } : {}) };
    picker.close();
  });
  picker.once("ready-to-show", () => picker.show());
  await picker.loadURL("moose-app://picker/index.html");
  await new Promise((done) => picker.once("closed", () => done(undefined)));
  return picked;
}

/// The mute key a call's page set (preload.cjs), held as a shortcut across
/// the whole computer while the page is in a call.
/** @type {{ accelerator: string, contents: Electron.WebContents } | null} */
let muteKey = null;

/// The pages already watched for leaving, so each is watched once.
const watched = new WeakSet();

function releaseMuteKey() {
  if (muteKey) globalShortcut.unregister(muteKey.accelerator);
  muteKey = null;
}

/// The number on the app's icon: unread mentions and conversation messages,
/// as the page counts them. Windows has no count on its taskbar icon; the
/// tray's tooltip says it there.
ipcMain.handle("moose:badge", (event, /** @type {unknown} */ count) => {
  const origin = event.senderFrame?.origin;
  if (!origin || !appOrigins.has(origin) || event.senderFrame !== event.sender.mainFrame) return false;
  if (typeof count !== "number" || !Number.isSafeInteger(count) || count < 0) return false;
  noteUnread(origin, count > 0);
  return showUnread(count);
});

function showUnread(/** @type {number} */ count) {
  unread = count;
  tray?.setToolTip(count > 0 ? `${APP}: ${count} unread` : APP);
  return process.platform === "win32" || app.setBadgeCount(count);
}

/** @type {Tray | null} */
let tray = null;
let unread = 0;

ipcMain.handle("mute-key", (event, /** @type {unknown} */ hotkey) => {
  const origin = event.senderFrame?.origin;
  if (!origin || !appOrigins.has(origin) || event.senderFrame !== event.sender.mainFrame) return false;
  releaseMuteKey();
  if (hotkey === null) return true;
  const key = accelerator(hotkey);
  if (!key) return false;
  const contents = event.sender;
  if (!globalShortcut.register(key, () => contents.isDestroyed() || contents.send("mute-key-pressed"))) return false;
  muteKey = { accelerator: key, contents };
  if (!watched.has(contents)) {
    watched.add(contents);
    contents.on("destroyed", () => muteKey?.contents === contents && releaseMuteKey());
    contents.on("did-navigate", () => muteKey?.contents === contents && releaseMuteKey());
  }
  return true;
});

/// The system's key store, for the page to keep this device's key under
/// (keys.js), and this run of the app: what the page sealed counts for it
/// only once it has opened in another run.
const keys = keyStore(safeStorage, process.platform);
const RUN = randomUUID();

/// `answer` for the app's own page alone, given the page's origin.
const forPage =
  (/** @type {(origin: string, value: unknown) => unknown} */ answer) =>
  (/** @type {Electron.IpcMainInvokeEvent} */ event, /** @type {unknown} */ value) => {
    const origin = pageOrigin(event.senderFrame, event.sender.mainFrame, appOrigins);
    return origin === null ? { error: "refused" } : answer(origin, value);
  };
ipcMain.handle("moose:key-store", forPage(async () => ({ kind: await keys.kind(), run: RUN })));
ipcMain.handle("moose:seal-key", forPage(keys.seal));
ipcMain.handle("moose:open-key", forPage(keys.open));
ipcMain.handle("moose:free-space", forPage(() => freeSpace(statfs, app.getPath("userData"))));

/// What a full disk left of the pages' databases, mended (mend.js): one after
/// the other, as each looks at the same files. Each server's page is told of
/// its own only.
let mending = Promise.resolve(/** @type {Awaited<ReturnType<typeof mendDatabases>>} */ (new Map()));
const NOTHING = { mended: 0, whole: true };
const mend = (only = /** @type {string | undefined} */ (undefined), keeps = false) =>
  (mending = mending.then(async (before) => {
    const said = await mendDatabases(app.getPath("userData"), { anyway, only, keeps });
    for (const [name, is] of said) if (!("error" in is) && is.whole) anyway.delete(name);
    // Nothing is stored for it, whatever is known of the others.
    if (only && !said.has(only)) before.set(only, NOTHING);
    return new Map([...before, ...said]);
  }));
/**
 * `work` once all before it is done, and before anything after it: it is about
 * the same files.
 * @template T
 * @param {() => Promise<T>} work
 * @returns {Promise<T>}
 */
const inTurn = (work) => {
  const said = mending.then(work);
  mending = Promise.all([mending, said.catch(() => undefined)]).then(([before]) => before);
  return said;
};
/// Those the person has opened though they couldn't be mended, until they are
/// whole again.
const anyway = /** @type {Set<string>} */ (new Set());
/// How often an app left open looks for copies that nobody needs any more.
const OLD_MS = 6 * 60 * 60_000;
setInterval(() => {
  mending = mending.then(async (said) => {
    await dropOld(app.getPath("userData")).catch(() => undefined);
    return said;
  });
}, OLD_MS).unref();
/// How long the app's start waits for that, with nothing on the screen yet.
const MEND_MS = 10_000;
/// The databases whose page has had the answer from the app's start. A page
/// loaded anew may come after a disk that filled up since.
const mendingTold = /** @type {Set<string>} */ (new Set());
const SIGN = /^[\w-]{1,64}$/;
/// "start": what came of it as the app started. "again": after a full disk,
/// with nothing open. "keep": as either, but a full disk was met since they
/// were last opened well, so that also what is whole is kept a second time.
/// "anyway": the person's word that they are to be opened all the same. "kept": whether there is a copy. The others are what became
/// of the account (`tellMended`), "leaves" and "gone" with the mark of its sign-in, "time" with the server's (ms) behind it, "told" with that of the loss they read of.
ipcMain.handle(
  "moose:mend",
  forPage(async (origin, value) => {
    const [when, time] = String(value).split(" ");
    const name = nameOf(origin);
    const its = (/** @type {Awaited<typeof mending>} */ said) => said.get(name) ?? said.get(ANY) ?? NOTHING;
    const profile = app.getPath("userData");
    /** With what is to be said since an earlier run, and the copy that has what went. */
    const withCopy = async (/** @type {ReturnType<typeof its>} */ is) => {
      if ("error" in is) return is;
      try {
        const told = await toldOf(profile, origin);
        return { ...is, ...told, ...(told.back && (await keptOf(profile, origin).catch(() => null))) };
      } catch (error) {
        // What is noted of it can't be read just now, and nothing may be opened without.
        return anyway.has(name) ? is : refused(error);
      }
    };
    const before = its(await mending);
    if (when === "over" || when === "told" || when === "lost" || when === "new" || when === "leaves" || when === "stays" || when === "gone" || when === "drop" || when === "time") {
      let kept;
      try {
        kept = await inTurn(() => tellMended(profile, origin, when, when === "told" ? { back: Number(time) } : when === "leaves" || when === "gone" ? { sign: SIGN.test(time ?? "") ? time : undefined } : { home: Number(time) }));
      } catch (error) {
        return refused(error);
      }
      if (kept && (when === "gone" || when === "drop")) void copyLeft(kept);
      return { mended: 0, ...(kept ? { kept, ...(when === "lost" || when === "new" ? await keptOf(profile, origin) : {}) } : {}) };
    }
    if (when === "kept") return inTurn(() => keptOf(profile, origin)).then((is) => ({ mended: 0, ...is }), refused);
    if (when === "anyway") {
      anyway.add(name);
      return { mended: 0 };
    }
    const keeps = when === "keep";
    if ((when !== "start" && !keeps) || mendingTold.has(name) || "error" in before) return withCopy(its(await mend(name, keeps)));
    mendingTold.add(name);
    if (keeps) {
      const is = its(await mend(name, true));
      return withCopy("error" in is ? is : { mended: before.mended + is.mended, whole: before.whole && is.whole });
    }
    return withCopy(before);
  }),
);

/// Says that a second copy of what was stored here couldn't be deleted, which
/// opens the account whoever has it.
async function copyLeft(/** @type {string} */ folder) {
  await dialog.showMessageBox({
    type: "warning",
    buttons: ["OK"],
    message: `A copy of what ${APP} stored here is still there`,
    detail: `Something else has it open, or the system doesn't let ${APP} delete it. ${APP} tries again each time it starts. To be sure that nobody can use it, delete this folder yourself:\n\n${folder}`,
  });
}

/// The page's word that somebody is signed in there, and its way back to the
/// setup page, where the person goes on or doesn't (web/src/appServers.ts).
ipcMain.handle("moose:signed-in", forPage(rememberServer));
ipcMain.handle(
  "moose:signed-out",
  forPage((origin) => {
    if (!servers.includes(origin) || signedOut.has(origin)) return;
    signedOut.add(origin);
    names.delete(origin);
    unreadAt.delete(origin);
    serversChanged();
  }),
);
/// How much of a community's name is kept: as long as one may be.
const NAME_MOST = 100;
ipcMain.handle(
  "moose:called",
  forPage((origin, name) => {
    if (typeof name !== "string" || !servers.includes(origin)) return;
    const called = name.slice(0, NAME_MOST);
    if (called === (names.get(origin) ?? "")) return;
    if (called) names.set(origin, called);
    else names.delete(origin);
    serversChanged();
  }),
);
/// The server on the list whose page of the app asks, or null: no other page
/// hears of the others or opens one.
function listedPage(/** @type {Electron.IpcMainInvokeEvent} */ event) {
  const origin = pageOrigin(event.senderFrame, event.sender.mainFrame, appOrigins);
  return origin !== null && servers.includes(origin) && isAppPage(new URL(event.senderFrame?.url ?? "")) ? origin : null;
}
ipcMain.handle("moose:servers", (event) => {
  const own = listedPage(event);
  if (own === null) return [];
  return servers
    .filter((origin) => origin !== own && !signedOut.has(origin))
    .map((origin) => ({ origin, name: names.get(origin) ?? "", news: unreadAt.has(origin) }));
});
ipcMain.handle("moose:open-server", (event, /** @type {unknown} */ link) => {
  const to = listedPage(event) !== null && typeof link === "string" ? serverToOpen(link) : null;
  // By its bare address only one the person has here; an invite may lead to a new one.
  if (!to || (isAppRoot(to) && !servers.includes(to.origin))) return;
  appOrigins.add(to.origin);
  load(event.sender, to.href);
});
ipcMain.handle("moose:show-servers", (event, /** @type {unknown} */ to) => {
  if (pageOrigin(event.senderFrame, event.sender.mainFrame, appOrigins) !== null) load(event.sender, setupUrl(typeof to === "string" ? to : ""));
});
/// Only the setup page takes a server off the list.
ipcMain.handle("moose:forget-server", (event, /** @type {unknown} */ origin) => {
  const from = event.senderFrame === event.sender.mainFrame && URL.parse(event.senderFrame?.url ?? "");
  if (from && from.protocol === "moose-app:" && from.host === "setup" && typeof origin === "string") forgetServer(origin);
});

/// A file couldn't be written to its end, as on a full disk. Chromium then
/// leaves the part it has: under the name the person chose, or beside a file
/// that had that name already. Nothing tells which of them is the part for
/// certain, so none is deleted here.
async function notSaved(/** @type {string} */ file) {
  await dialog.showMessageBox({
    type: "warning",
    buttons: ["OK"],
    message: file ? `${path.basename(file)} wasn't saved` : "The file wasn't saved",
    detail: `The disk may be full, or the folder may not be there any more. Make room or choose another folder, and save it again.${file ? ` A part of it that doesn't open may be left in ${path.dirname(file)}.` : ""}`,
  });
}

/// The screen the window was on may be gone since it was hidden.
function toSight(/** @type {BrowserWindow} */ window) {
  if (inSight(window.getBounds(), screen.getAllDisplays().map((one) => one.bounds))) return;
  const { x, y } = screen.getPrimaryDisplay().workArea;
  window.setPosition(x, y);
}

/// The page asked to come to the front, as when a notification is clicked:
/// for that Chromium only raises a window, and not one that is in the tray.
ipcMain.handle("moose:to-front", (event) => {
  if (pageOrigin(event.senderFrame, event.sender.mainFrame, appOrigins) === null) return;
  const window = BrowserWindow.fromWebContents(event.sender);
  if (!window) return;
  if (window.isMinimized()) window.restore();
  toSight(window);
  window.show();
});

const idle = idleClock(powerMonitor, { wayland: process.platform === "linux" && (process.env.XDG_SESSION_TYPE === "wayland" || !!process.env.WAYLAND_DISPLAY) });
ipcMain.handle("moose:system-idle", (event) => (pageOrigin(event.senderFrame, event.sender.mainFrame, appOrigins) === null ? null : idle.seconds()));

/// What the page of each window last said of itself, until it is gone (web/src/restart.ts):
/// `can`: it can be ended and opened again with nobody noticing: no
/// call, nothing on its way, and no PIN to type. `busy`: it is in a call, or has
/// something on its way: no question comes over it by itself. `call`: it is in a call.
/** @type {Map<Electron.WebContents, { can: boolean, busy: boolean, call: boolean }>} */
const pages = new Map();
ipcMain.handle("moose:restartable", (event, /** @type {unknown} */ can, /** @type {unknown} */ busy, /** @type {unknown} */ call) => {
  if (pageOrigin(event.senderFrame, event.sender.mainFrame, appOrigins) === null) return;
  pages.set(event.sender, { can: can === true, busy: busy === true, call: call === true });
});
app.on("web-contents-created", (_event, contents) => {
  const gone = () => pages.delete(contents);
  // Not as the next page is asked for: until it comes, a call here goes on.
  contents.on("did-navigate", gone);
  contents.on("did-fail-load", (_event, code, _what, _url, isMainFrame) => isMainFrame && code !== ABORTED && gone());
  contents.on("render-process-gone", gone);
  contents.on("destroyed", gone);
});
/// How long a page may take to answer that it holds still. One that doesn't is stuck, and is
/// taken at its last word.
const HOLD_MS = 3_000;
/// Those waited for, each with what goes on once it answered.
/** @type {Map<Electron.WebContents, () => void>} */
const holding = new Map();
ipcMain.handle("moose:held", (event) => {
  if (event.senderFrame === event.sender.mainFrame) holding.get(event.sender)?.();
});
/// Has every page begin nothing new; what this answers lets them go on.
async function hold() {
  const all = [...pages.keys()].filter((one) => !one.isDestroyed());
  await Promise.all(
    all.map(
      (one) =>
        new Promise((/** @type {(value?: undefined) => void} */ done) => {
          const late = setTimeout(done, HOLD_MS);
          holding.set(one, () => (clearTimeout(late), done()));
          one.once("destroyed", () => done());
          one.send("moose:hold", true);
        }),
    ),
  );
  holding.clear();
  return () => all.forEach((one) => one.isDestroyed() || one.send("moose:hold", false));
}

/// Whether a call is in any window, also in that an account moves in.
const anyCall = () => [...pages.values()].some(({ call }) => call);
/// Or something on its way, or heard: a call's last sound, a song.
const anyBusy = () => anyCall() || [...pages.values()].some(({ busy }) => busy) || BrowserWindow.getAllWindows().some((one) => one.webContents.isCurrentlyAudible());

/// The updates that install themselves (selfUpdate.js), where they can.
/** @type {ReturnType<typeof selfUpdate> | null} */
let updates = null;

/// Shows `url` in the window, opening one if there is none (macOS keeps
/// running without windows).
/** @type {(url: string) => void} */
let show = () => {};
/// Brings the window to the front, opening it if there is none.
let reveal = () => {};
/// Toggles the microphone in a call, as the mute key does.
let toggleMute = () => {};

function menu() {
  /** @type {Electron.MenuItemConstructorOptions[]} */
  const serverItems = servers.map((origin) => ({ label: `Open ${new URL(origin).host}`, click: () => show(`${origin}/`) }));
  /** @type {Electron.MenuItemConstructorOptions[]} */
  const template = [
    ...(process.platform === "darwin" ? [{ role: /** @type {const} */ ("appMenu") }] : []),
    {
      label: "File",
      submenu: [
        { label: "Open a Server or Link…", accelerator: "CmdOrCtrl+O", click: () => show(setupUrl()) },
        ...(serverItems.length ? [{ type: /** @type {const} */ ("separator") }, ...serverItems] : []),
        { type: "separator" },
        { label: "Check a Server's Website…", click: () => openCheck() },
        { type: "separator" },
        ...updateItems(),
        ...settingItems(),
        { type: "separator" },
        process.platform === "darwin" ? { role: "close" } : { role: "quit" },
      ],
    },
    { role: "editMenu" },
    {
      label: "View",
      submenu: [
        { role: "reload" },
        ...(app.isPackaged ? [] : [{ role: /** @type {const} */ ("toggleDevTools") }]),
        { type: "separator" },
        { role: "resetZoom" },
        { role: "zoomIn" },
        { role: "zoomOut" },
        { type: "separator" },
        { role: "togglefullscreen" },
      ],
    },
    { role: "windowMenu" },
  ];
  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
  tray?.setContextMenu(
    Menu.buildFromTemplate([
      { label: `Open ${APP}`, click: () => reveal() },
      { label: "Mute or Unmute", click: () => toggleMute() },
      { type: "separator" },
      ...updateItems(),
      ...settingItems(),
      { type: "separator" },
      { label: `Quit ${APP}`, click: () => app.quit() },
    ]),
  );
}

/// The newer version the person was told of, while they don't have it.
/** @returns {Electron.MenuItemConstructorOptions[]} */
function updateItems() {
  const own = updates?.items() ?? [];
  if (own.length) return [...own, { type: "separator" }];
  if (!isNewer(toldVersion, app.getVersion())) return [];
  return [{ label: `Version ${toldVersion} Is Available…`, click: () => openOutside(RELEASES) }, { type: "separator" }];
}

/// The app's own settings, in the File menu and the tray's.
/** @returns {Electron.MenuItemConstructorOptions[]} */
function settingItems() {
  return [
    ...(TRAY
      ? [
          {
            label: "Keep Running in the Tray When Closed",
            type: /** @type {const} */ ("checkbox"),
            checked: closeToTray,
            click: (/** @type {Electron.MenuItem} */ item) => setCloseToTray(item.checked),
          },
        ]
      : []),
    // Only the installed app: unpackaged, the program is Electron itself.
    ...(app.isPackaged
      ? [
          {
            label: "Open at Login",
            type: /** @type {const} */ ("checkbox"),
            checked: opensAtLogin(),
            click: (/** @type {Electron.MenuItem} */ item) => void setOpenAtLogin(item.checked),
          },
        ]
      : []),
  ];
}

/// The link (setup/routes.js `linkToOpen`) among a launch's arguments (a moose:// link
/// the system passes on Windows and Linux), or null.
function linkIn(/** @type {readonly string[]} */ argv) {
  for (const arg of argv) {
    const link = linkFromAppLink(arg);
    if (link) return link;
  }
  return null;
}

protocol.registerSchemesAsPrivileged([{ scheme: "moose-app", privileges: { standard: true, secure: true } }]);
app.enableSandbox();
if (process.platform === "win32" && app.isPackaged) app.setAppUserModelId(WINDOWS_ID);

// Whoever read what the app says may be gone, as a terminal that was closed:
// each line would then be an error, told in a dialog.
for (const out of [process.stdout, process.stderr]) out.on("error", () => {});

/// This start is only to show that the version runs here (trial.js): with the
/// app's own pages and window, but unseen, apart from what the person has, and
/// asking no address for anything.
async function tryOut(/** @type {string} */ folder) {
  await tried(folder, {
    version: app.getVersion(),
    end: (code) => app.exit(code),
    ready: async (runs, fails) => {
      app.setPath("userData", folder);
      await app.whenReady();
      app.setName(APP);
      session.defaultSession.setSpellCheckerEnabled(false);
      await serveApp(session.defaultSession);
      const window = new BrowserWindow({ ...LEAST, show: false, webPreferences: PAGE });
      window.once("ready-to-show", runs);
      window.webContents.on("render-process-gone", () => fails("its page ended"));
      await window.loadURL(SETUP_URL);
    },
  });
}

/// Another start has the app, or something keeps it from starting: a word
/// then, as it would only seem to do nothing. True once it may start after all.
function mayStart() {
  if (app.requestSingleInstanceLock()) return true;
  const folder = app.getPath("userData");
  let why = "";
  if (!mayWrite(folder)) why = `It can't write to its own folder, ${folder}. Give yourself the right to write there`;
  else if (process.platform !== "win32") {
    const other = inLocksPlace(folder);
    if (other?.gone && app.requestSingleInstanceLock()) return true;
    if (other) why = `It can't tell whether it is open already, as something else is in the place of its mark, ${other.thing}. Move that away`;
  }
  if (!why) app.quit();
  else {
    void app.whenReady().then(() => {
      dialog.showErrorBox(`${APP} couldn't start`, `${why}, then open ${APP} again.`);
      app.quit();
    });
  }
  return false;
}

const trial = triedIn(process.argv);
if (trial) void tryOut(trial);
else if (mayStart()) {
  /** @type {BrowserWindow | null} */
  let win = null;
  let quitting = false;
  /// Its last moments, in which another start still finds it and ends for it.
  let ends = false;
  /// Whether an update opens it again after that.
  let again = false;
  /// The person opened it in those moments: with this link last, or none.
  /** @type {string[] | null} */
  let late = null;
  /// A link that arrived before the app was ready (macOS's open-url).
  /** @type {URL | null} */
  let pending = linkIn(process.argv.slice(1));
  // Started at login: in the tray only, until the person opens it.
  let hidden = TRAY && process.argv.includes(LOGIN_ARG);
  /// Whether the person opened it since, while it still starts.
  let opened = false;
  let ready = false;
  const open = (/** @type {string} */ url) => {
    win = new BrowserWindow({
      ...sizeOn(screen.getPrimaryDisplay().workAreaSize),
      ...LEAST,
      title: APP,
      backgroundColor: ground(),
      show: false,
      webPreferences: PAGE,
    });
    win.on("show", () => {
      if (!updates) return tellUpdate();
      updates.opened();
      updates.tell();
    });
    // One that ended twice while hidden (`pageEnded`) isn't waited for any longer.
    win.on("show", () => win?.webContents.isCrashed() && win.webContents.reload());
    win.webContents.on("render-process-gone", (_event, { reason }) => pageEnded(reason));
    askWhileHung(win);
    // The page counted them, and another starts anew: one of another server, or the setup page, which has none.
    win.webContents.on("did-navigate", () => showUnread(0));
    const stayHidden = hidden && !opened;
    hidden = false;
    win.once("ready-to-show", () => stayHidden || win?.show());
    // Closing hides the window into the tray, unless the app is quitting
    // or the person turned that off.
    win.on("close", (event) => {
      if (closeToTray && tray && !quitting) {
        event.preventDefault();
        win?.hide();
      }
    });
    // A shutdown or log-off closes it for good (Windows; Linux and macOS
    // below), so the tray doesn't hold the session open.
    win.on("session-end", () => (quitting = true));
    win.on("closed", () => (win = null));
    load(win.webContents, url);
  };
  show = (url) => {
    if (!win) return open(url);
    load(win.webContents, url);
    // It may be hidden in the tray, and this asked for in the window an account moved in.
    reveal();
  };
  /// The page's process ended, for want of memory, say, and left an empty
  /// window that brings no notifications: it is loaded anew. One that ends
  /// again within a minute would go on so, and waits for the person.
  let endedAt = 0;
  const pageEnded = (/** @type {string} */ reason) => {
    if (quitting) return;
    console.error(`the page ended: ${reason}`);
    const again = Math.abs(Date.now() - endedAt) < 60_000;
    endedAt = Date.now();
    const reload = () => win?.webContents.isCrashed() && win.webContents.reload();
    if (!again) return void setImmediate(reload);
    if (!win?.isVisible()) return void setTimeout(reload, 60_000);
    void dialog
      .showMessageBox(win, {
        type: "warning",
        buttons: ["Open Again", "Quit"],
        cancelId: 0,
        noLink: true,
        message: `${APP} stopped working`,
        detail: "What was sent is safe. If this goes on, close other programs, as the computer may be short of memory, or restart it.",
      })
      .then(({ response }) => (response === 0 ? reload() : app.quit()));
  };
  /// The page hangs, and takes nothing the person does, "Reload" in the menu
  /// included: they are asked, and asked again while it goes on.
  const askWhileHung = (/** @type {BrowserWindow} */ over) => {
    const contents = over.webContents;
    /// Ends the question once the page is there again.
    /** @type {AbortController | null} */
    let hung = null;
    const ask = async (/** @type {AbortController} */ now) => {
      if (now.signal.aborted || quitting) return;
      const { response } = await dialog.showMessageBox(over, {
        type: "warning",
        buttons: ["Open Again", "Wait"],
        defaultId: 1,
        cancelId: 1,
        noLink: true,
        message: `${APP} isn't responding`,
        detail: "You can wait, or open the page again. That ends a call you're in. What was sent is safe.",
        signal: now.signal,
      });
      if (now.signal.aborted) return;
      if (response === 1) return void setTimeout(ask, 30_000, now);
      // The person's own word, so `pageEnded` needn't ask once more.
      endedAt = 0;
      contents.forcefullyCrashRenderer();
    };
    const ended = () => {
      hung?.abort();
      hung = null;
    };
    contents.on("unresponsive", () => {
      if (hung) return;
      hung = new AbortController();
      void ask(hung);
    });
    contents.on("responsive", ended);
    contents.on("render-process-gone", ended);
    over.on("closed", ended);
  };
  nativeTheme.on("updated", () => win?.setBackgroundColor(ground()));
  // Only the window's own page: one an account moves in is another server's, with a choice of its own.
  ipcMain.handle("moose:theme", (event, /** @type {unknown} */ chosen) => {
    if (event.sender !== win?.webContents || pageOrigin(event.senderFrame, event.sender.mainFrame, appOrigins) === null) return;
    if (chosen === theme || (chosen !== "system" && chosen !== "light" && chosen !== "dark")) return;
    nativeTheme.themeSource = theme = chosen;
    saveState();
  });
  const start = () => (servers.length ? `${servers[0]}/` : SETUP_URL);
  reveal = () => {
    if (!win) return open(start());
    if (win.isMinimized()) win.restore();
    toSight(win);
    win.show();
    win.focus();
  };
  toggleMute = () => win?.webContents.send("mute-key-pressed");

  /// The newer version found, while the person is still to be told of it.
  /** @type {string | null} */
  let newer = null;
  /// When the newest release was last known. Asked for once a day, and
  /// again each hour while there is no answer (offline, say).
  let askedAt = 0;
  const checkUpdate = async () => {
    if (updates) return updates.check();
    // Either way: the clock may have been set back since.
    if (Math.abs(Date.now() - askedAt) < 24 * 3600_000) return;
    try {
      newer = newerVersion(await newestRelease(), app.getVersion());
      askedAt = Date.now();
    } catch (error) {
      console.error(`couldn't ask for the newest release: ${error}`);
      return;
    }
    tellUpdate();
  };
  /// Whether that is on the screen, unanswered: each hour looks again.
  let telling = false;
  /// Tells the person once of a newer version, over the window and only
  /// while they have it open, and offers the page to get it from.
  const tellUpdate = () => {
    if (telling || !newer || newer === toldVersion || !win?.isVisible()) return;
    const version = newer;
    newer = null;
    telling = true;
    dialog
      .showMessageBox(win, {
        type: "info",
        buttons: ["Open the Download Page", "Dismiss"],
        // It can come while the person types, so Enter opens nothing.
        defaultId: 1,
        cancelId: 1,
        noLink: true,
        message: `${APP} ${version} is available`,
        detail: `You have ${app.getVersion()}. The download page opens in your browser.`,
      })
      .finally(() => (telling = false))
      .then(({ response }) => {
        toldVersion = version;
        saveState();
        menu();
        if (response === 0) openOutside(RELEASES);
      })
      .catch((error) => console.error(`couldn't tell of version ${version}: ${error}`));
  };

  /// Opens a link the system handed the app. Over a
  /// page of the app (a call, say), only once the person agrees.
  const openLink = async (/** @type {URL} */ link) => {
    let onApp = false;
    try {
      onApp = !!win && isAppPage(new URL(win.webContents.getURL()));
    } catch {
      onApp = false;
    }
    if (win && onApp) {
      reveal();
      const { response } = await dialog.showMessageBox(win, {
        type: "question",
        buttons: ["Open", "Cancel"],
        defaultId: 0,
        cancelId: 1,
        message: `Open the link to ${link.host}?`,
        detail: "This leaves the page you're on, and ends a call you're in.",
      });
      if (response !== 0) return;
    }
    // The link's server runs the app's own pages, as when the setup page opens it.
    appOrigins.add(link.origin);
    if (win) {
      show(link.href);
      reveal();
    } else {
      open(link.href);
    }
  };
  const take = (/** @type {URL | null} */ link) => {
    if (!link) return;
    if (ready) openLink(link).catch((error) => console.error(`couldn't open the link to ${link.host}: ${error}`));
    else pending = link;
  };

  app.on("web-contents-created", (_event, contents) => guard(contents));
  // Spell checking can download its dictionaries from Google on Linux and
  // Windows, which would tell a third party who runs the app; macOS checks
  // spelling on the device. Off before the session's first download.
  app.on("session-created", (ses) => {
    if (process.platform !== "darwin") {
      ses.setSpellCheckerEnabled(false);
      ses.setSpellCheckerLanguages([]);
    }
    // A file the app saves (a message's "Download") goes where the person
    // picks in the system's save dialog, offered in their Downloads folder.
    ses.on("will-download", (_event, item) => {
      // Asked by Electron, as a dialog of ours that waits here would hold up
      // every request of the page until it is answered.
      item.setSaveDialogOptions({ title: "Save File", defaultPath: path.join(app.getPath("downloads"), item.getFilename()) });
      item.once("done", (_event, state) => state === "interrupted" && !quitting && void notSaved(item.getSavePath()));
    });
  });
  app.on("second-instance", (_event, argv) => {
    updates?.opened();
    const link = linkIn(argv.slice(1));
    if (ends) {
      const links = argv.slice(1).filter((one) => linkFromAppLink(one));
      late = links.length || !late ? links : late;
    } else if (link) take(link);
    else if (ready) reveal();
    else opened = true;
  });
  // macOS hands moose:// links over here, before or after start.
  app.on("open-url", (event, url) => {
    event.preventDefault();
    take(linkFromAppLink(url));
  });
  app.on("before-quit", () => (quitting = true));
  /// Whether the end goes ahead, and whether it waits for that.
  let through = false;
  let waits = false;
  // A version that is just being tried is given up first, and stays ready.
  // What is being written is waited for, but not for good: a disk or a share
  // that no longer answers would keep the app here without a window, and
  // every later start would end for it.
  app.on("will-quit", (event) => {
    ends = true;
    if (through) return;
    const over = updates?.ends();
    if (!waits && !over && !onDisk()) return;
    event.preventDefault();
    if (waits) return;
    waits = true;
    void (async () => {
      const last = performance.now() + END_MS;
      await Promise.race([over, later(END_MS)]).catch(() => {});
      while (onDisk() && performance.now() < last) await later(50);
      through = true;
      // Electron takes no other word to end before this event is over.
      if (!onDisk()) return void setImmediate(() => app.quit());
      console.error("the disk doesn't answer: ending without it");
      try {
        const { defaultSession } = session;
        defaultSession.flushStorageData();
        await Promise.race([Promise.allSettled([defaultSession.cookies.flushStore(), later(FLUSH_MS)]), later(2 * FLUSH_MS)]);
        openAgain();
      } finally {
        // Electron itself waits for the disk on its way out, without end.
        process.kill(process.pid, "SIGKILL");
      }
    })();
  });
  // Too late to show anything then: it opens anew, as the person asked. The
  // start an update makes is given the link by this one; on Windows the
  // installer makes that start, and nothing may run before it is through.
  const openAgain = () => {
    if (!late || (again && (!late.length || process.platform === "win32"))) return;
    app.relaunch({ execPath: programPath(), args: [...argsAgain(process.argv).filter((one) => one !== LOGIN_ARG && one !== UPDATED_ARG), ...late] });
  };
  app.on("quit", openAgain);
  app.on("window-all-closed", () => {
    if (process.platform !== "darwin") app.quit();
  });
  // It comes as the app starts too, which opens the window itself once all is there for it.
  app.on("activate", () => {
    if (ready && !win) open(start());
  });
  app
    .whenReady()
    .then(async () => {
      // Electron has named the data folder and the keychain entry after
      // package.json's `productName` by now, which stays as it was so that an
      // update finds both. What people see from here on is the app's name.
      app.setName(APP);
      // Before anything of the page's opens them.
      await Promise.race([mend(), new Promise((resolve) => setTimeout(resolve, MEND_MS))]);
      void inTurn(() => keepSpare(app.getPath("userData"))).catch(() => undefined);
      await serveApp(session.defaultSession);
      // Previews are fetched by Node, apart from the app's session, so no
      // site sees the app's cookies or keeps any of its own.
      ipcMain.handle("moose:preview", async (event, link) => {
        const from = event.senderFrame?.url;
        if (!from || !appOrigins.has(new URL(from).origin) || typeof link !== "string") return null;
        // Node connects directly: where the system sends any hop (the link,
        // a redirect, the page's image) through a proxy, no preview is made
        // rather than going around it.
        /** @type {(url: string, init: RequestInit) => Promise<Response>} */
        const direct = async (url, init) => {
          const route = await session.defaultSession.resolveProxy(url).catch(() => "");
          if (route !== "DIRECT") throw new Error("this address goes through a proxy");
          return pinnedFetch(url, init);
        };
        return makePreview(direct, link, describeApart);
      });
      await loadState();
      if (app.isPackaged) await refreshLogin();
      const own = installs();
      if (own) {
        updates = selfUpdate(own, {
          window: () => (win?.isVisible() ? win : null),
          restartable: () => !!win && pages.get(win.webContents)?.can === true && !anyBusy(),
          busy: anyBusy,
          inCall: anyCall,
          hold,
          changed: menu,
          tell: (version) => {
            newer = version;
            tellUpdate();
          },
          download: () => openOutside(RELEASES),
          quit: () => {
            quitting = again = true;
            app.quit();
          },
        });
        const { hidden: wasHidden, leaving } = await updates.start(() => !pending, () => hidden && !opened);
        if (leaving || quitting) return;
        if (process.argv.includes(UPDATED_ARG)) hidden = TRAY && wasHidden;
      }
      // Windows takes the scheme at run time; macOS and Linux from the
      // installed app's description (electron-builder.yml `protocols`).
      if (process.platform === "win32" && app.isPackaged) app.setAsDefaultProtocolClient("moose");
      powerMonitor.on("shutdown", () => (quitting = true));
      powerMonitor.on("lock-screen", idle.locked);
      powerMonitor.on("unlock-screen", idle.unlocked);
      if (TRAY) {
        // Windows shows it at 16 pixels times the screen's scale, for which
        // build/tray has a picture each; Linux desktops fit the one they get.
        const icon = process.platform === "win32" ? ["tray", "tray.png"] : ["icons", "32x32.png"];
        tray = new Tray(path.join(here, "..", "build", ...icon));
        tray.setToolTip(unread > 0 ? `${APP}: ${unread} unread` : APP);
        tray.on("click", () => reveal());
      }
      menu();
      ready = true;
      if (pending) {
        appOrigins.add(pending.origin);
        open(pending.href);
        pending = null;
      } else {
        open(start());
      }
      // Only the installed app: one run from source is updated there.
      if (app.isPackaged) {
        void checkUpdate();
        setInterval(() => void checkUpdate(), 3600_000);
      }
    })
    .catch((error) => {
      console.error(error);
      dialog.showErrorBox(`${APP} couldn't start`, String(error.message ?? error));
      app.exit(1);
    });
}
