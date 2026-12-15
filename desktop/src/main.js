// @ts-check
// The ComVOIP desktop app. It shows the web app from its own files under
// the address of the server it talks to, so the page works exactly as on
// the website while its code comes from this signed package, never from a
// server (docs/adr/0001-technology-stack.md, "the end-to-end guarantee").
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
  protocol,
  session,
  shell,
  webContents,
} from "electron";
import { readdir, readFile, rename, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { isAppOrigin, isAppPage, mayNavigate } from "./setup/routes.js";
import { accelerator, mayCaptureScreen, mayCheck, mayRequest } from "./permissions.js";
import { makePreview, pinnedFetch } from "./preview.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const SETUP_URL = "comvoip://setup/index.html";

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

/// The server's own headers for the app (crates/server/src/web.rs
/// `security_headers`, also in the Android app's AppWebViewClient): only
/// the app's files run, and connections may reach other servers, over TLS
/// when the page came over TLS.
function appHeaders(/** @type {URL} */ url) {
  const connect = url.protocol === "https:" ? "wss: https:" : "ws: wss: http: https:";
  return {
    "content-security-policy":
      "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; " +
      `connect-src 'self' ${connect}; img-src 'self' data: blob:; style-src 'self'; ` +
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

const SETUP_HEADERS = {
  "content-security-policy":
    "default-src 'none'; script-src 'self'; style-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
  "x-content-type-options": "nosniff",
  "referrer-policy": "no-referrer",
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

/// The servers the app finished opening a link on, latest first: each
/// holds an account of this person's (its keys live under its origin).
/// The latest opens at start; File lists them all.
/** @type {string[]} */
let servers = [];
const statePath = () => path.join(app.getPath("userData"), "state.json");

async function loadServers() {
  let saved;
  try {
    saved = JSON.parse(await readFile(statePath(), "utf8")).servers;
  } catch (error) {
    if (/** @type {NodeJS.ErrnoException} */ (error).code !== "ENOENT") {
      console.error(`couldn't read the saved servers (${statePath()}), starting without them: ${error}`);
    }
    return;
  }
  servers = (Array.isArray(saved) ? saved : []).flatMap((origin) => {
    try {
      const url = new URL(origin);
      return isAppOrigin(url) && url.origin === origin ? [origin] : [];
    } catch {
      return [];
    }
  });
  for (const origin of servers) appOrigins.add(origin);
}

/// Saves run one after another, each written whole beside the file and
/// then renamed over it, so a crash mid-write keeps the previous list.
let saving = Promise.resolve();

function rememberServer(/** @type {string} */ origin) {
  if (servers[0] === origin) return;
  servers = [origin, ...servers.filter((o) => o !== origin)];
  const text = JSON.stringify({ servers });
  saving = saving
    .then(() => writeFile(`${statePath()}.tmp`, text))
    .then(() => rename(`${statePath()}.tmp`, statePath()))
    .catch((error) => console.error(`couldn't save the servers to open next time (${statePath()}): ${error}`));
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

function guard(/** @type {Electron.WebContents} */ contents) {
  contents.setWindowOpenHandler(({ url }) => {
    openOutside(url);
    return { action: "deny" };
  });
  contents.on("will-attach-webview", (event) => event.preventDefault());
  const check = (/** @type {Electron.Event<Electron.WebContentsWillNavigateEventParams>} */ event, outside = true) => {
    let allowed = false;
    try {
      allowed = mayNavigate(new URL(contents.getURL()), new URL(event.url));
    } catch {
      allowed = false;
    }
    if (allowed) {
      appOrigins.add(new URL(event.url).origin);
    } else {
      event.preventDefault();
      if (outside) openOutside(event.url);
    }
  };
  contents.on("will-navigate", (event) => check(event));
  contents.on("will-redirect", (event) => check(event, false));
  contents.on("did-navigate-in-page", (_event, href) => {
    const url = new URL(href);
    // The app moves to "/" once a link has done its job (App.tsx `forgetLink`).
    if (isAppPage(url) && url.pathname === "/") rememberServer(url.origin);
  });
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

  /** @param {Request} request */
  const handle = (request) => {
    const url = new URL(request.url);
    if (request.method === "GET" && appOrigins.has(url.origin)) {
      const file = isAppPage(url) ? web.get("/index.html") : web.get(url.pathname);
      if (file) return respond(file, appHeaders(url));
    }
    return ses.fetch(request, { bypassCustomProtocolHandlers: true });
  };
  ses.protocol.handle("https", handle);
  ses.protocol.handle("http", handle);
  ses.protocol.handle("comvoip", (request) => {
    const url = new URL(request.url);
    if (url.host === "picker") {
      const file = picker.get(url.pathname);
      return file && !file.endsWith(".cjs") ? respond(file, PICKER_HEADERS) : new Response("Not found", { status: 404 });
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
  await picker.loadURL("comvoip://picker/index.html");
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

/// Shows `url` in the window, opening one if there is none (macOS keeps
/// running without windows).
/** @type {(url: string) => void} */
let show = () => {};

function menu() {
  /** @type {Electron.MenuItemConstructorOptions[]} */
  const serverItems = servers.map((origin) => ({ label: `Open ${new URL(origin).host}`, click: () => show(`${origin}/`) }));
  /** @type {Electron.MenuItemConstructorOptions[]} */
  const template = [
    ...(process.platform === "darwin" ? [{ role: /** @type {const} */ ("appMenu") }] : []),
    {
      label: "File",
      submenu: [
        { label: "Open Invite Link…", accelerator: "CmdOrCtrl+O", click: () => show(SETUP_URL) },
        ...(serverItems.length ? [{ type: /** @type {const} */ ("separator") }, ...serverItems] : []),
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
}

protocol.registerSchemesAsPrivileged([{ scheme: "comvoip", privileges: { standard: true, secure: true } }]);
app.enableSandbox();

if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  /** @type {BrowserWindow | null} */
  let win = null;
  const open = (/** @type {string} */ url) => {
    win = new BrowserWindow({
      width: 1200,
      height: 800,
      minWidth: 420,
      minHeight: 520,
      title: "ComVOIP",
      show: false,
      webPreferences: {
        preload: path.join(here, "preload.cjs"),
        contextIsolation: true,
        sandbox: true,
        nodeIntegration: false,
        nodeIntegrationInWorker: false,
        webviewTag: false,
        navigateOnDragDrop: false,
        safeDialogs: true,
      },
    });
    win.once("ready-to-show", () => win?.show());
    win.on("closed", () => (win = null));
    win.loadURL(url).catch((error) => console.error(`couldn't open ${url}: ${error}`));
  };
  show = (url) => (win ? win.loadURL(url).catch((error) => console.error(`couldn't open ${url}: ${error}`)) : open(url));
  const start = () => (servers.length ? `${servers[0]}/` : SETUP_URL);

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
    ses.on("will-download", (_event, item, contents) => {
      const options = { defaultPath: path.join(app.getPath("downloads"), item.getFilename()) };
      const owner = BrowserWindow.fromWebContents(contents);
      const chosen = owner ? dialog.showSaveDialogSync(owner, options) : dialog.showSaveDialogSync(options);
      if (chosen) item.setSavePath(chosen);
      else item.cancel();
    });
  });
  app.on("second-instance", () => {
    if (win?.isMinimized()) win.restore();
    win?.focus();
  });
  app.on("window-all-closed", () => {
    if (process.platform !== "darwin") app.quit();
  });
  app.on("activate", () => {
    if (!win) open(start());
  });
  app
    .whenReady()
    .then(async () => {
      await serveApp(session.defaultSession);
      // Previews are fetched by Node, apart from the app's session, so no
      // site sees the app's cookies or keeps any of its own.
      ipcMain.handle("comvoip:preview", async (event, link) => {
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
        return makePreview(direct, link);
      });
      await loadServers();
      menu();
      open(start());
    })
    .catch((error) => {
      console.error(error);
      dialog.showErrorBox("ComVOIP couldn't start", String(error.message ?? error));
      app.exit(1);
    });
}
