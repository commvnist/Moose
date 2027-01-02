// @ts-check
// Runs before the app's pages: gives them what the website can't have, a
// mute key that works while the app is in the background
// (web/src/desktop.ts), link previews made on this device (preview.js,
// web/src/previews.ts), the unread count on the app's icon, for how long
// the computer wasn't used (idle.js), the system's key store (keys.js,
// web/src/system.ts), the room on the disk (space.js), and the list of
// servers with the way to them (web/src/appServers.ts). main.js answers only the app's own pages.
const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("mooseDesktop", {
  /** @param {string | null} hotkey */
  setMuteKey: (hotkey) => ipcRenderer.invoke("mute-key", typeof hotkey === "string" ? hotkey : null),
  /** @param {() => void} listener */
  onMuteKey: (listener) => {
    const pressed = () => listener();
    ipcRenderer.on("mute-key-pressed", pressed);
    return () => void ipcRenderer.off("mute-key-pressed", pressed);
  },
  /** @param {string} url */
  preview: (url) => ipcRenderer.invoke("moose:preview", String(url)),
  /** @param {number} count unread conversations; 0 clears the badge */
  setBadge: (count) => ipcRenderer.invoke("moose:badge", Number(count)),
  /** How long the computer hasn't been used (idle.js). */
  systemIdle: () => ipcRenderer.invoke("moose:system-idle"),
  keyStore: () => ipcRenderer.invoke("moose:key-store"),
  /** @param {Uint8Array} secret */
  sealKey: (secret) => ipcRenderer.invoke("moose:seal-key", secret),
  /** @param {Uint8Array} blob */
  openKey: (blob) => ipcRenderer.invoke("moose:open-key", blob),
  /** The room on the disk that holds this data (space.js). */
  freeSpace: () => ipcRenderer.invoke("moose:free-space"),
  /** What a full disk left of the databases (mend.js). @param {"start" | "again" | "keep" | "anyway" | "over" | `told ${number}` | "lost" | "new" | `leaves ${string}` | "stays" | `gone ${string}` | "drop" | "kept" | `time ${number}`} when */
  mend: (when) => ipcRenderer.invoke("moose:mend", String(when)),
  /** Whether the app may end and open again by itself, for an update (install.js), whether it is in a call or sends something, and whether in a call: a page that doesn't say may be. @param {boolean} can @param {boolean} busy @param {boolean} [call] */
  restartable: (can, busy, call = busy) => void ipcRenderer.invoke("moose:restartable", can === true, busy === true, call === true),
  servers: {
    signedIn: () => void ipcRenderer.invoke("moose:signed-in"),
    signedOut: () => void ipcRenderer.invoke("moose:signed-out"),
    /** @param {string} name this server's own community's */
    called: (name) => void ipcRenderer.invoke("moose:called", String(name)),
    /** @param {(servers: unknown) => void} listener told the other servers, now and after each change */
    list: (listener) => {
      const ask = () => void ipcRenderer.invoke("moose:servers").then((servers) => listener(servers));
      ipcRenderer.on("moose:servers-changed", ask);
      ask();
      return () => void ipcRenderer.off("moose:servers-changed", ask);
    },
    /** @param {string} link an invite to a server, or the address of one on the list */
    open: (link) => void ipcRenderer.invoke("moose:open-server", String(link)),
    /** @param {string} server filled in on the setup page */
    show: (server) => void ipcRenderer.invoke("moose:show-servers", String(server)),
    /** For the setup page alone. @param {string} origin taken off the list */
    forget: (origin) => void ipcRenderer.invoke("moose:forget-server", String(origin)),
  },
});

// The app is about to end for an update (main.js `hold`): from its answer on
// nothing pressed here counts, so nobody can begin a call, and what was begun
// before was told before it. Where the update waits after all, the page goes on.
let held = false;
for (const kind of ["pointerdown", "mousedown", "click", "keydown", "submit"]) {
  addEventListener(
    kind,
    (event) => {
      if (!held) return;
      event.preventDefault();
      event.stopImmediatePropagation();
    },
    true,
  );
}
ipcRenderer.on("moose:hold", (_event, /** @type {boolean} */ now) => {
  held = now;
  // After what the last press set off in the page, which may ask the server first.
  if (now) setTimeout(() => void ipcRenderer.invoke("moose:held"), 1_000);
});

// `window.focus()` in the page brings its window back from the tray too.
contextBridge.executeInMainWorld({
  func: (/** @type {() => void} */ toFront) => {
    const focus = window.focus.bind(window);
    window.focus = () => {
      focus();
      toFront();
    };
  },
  args: [() => void ipcRenderer.invoke("moose:to-front")],
});

// The theme chosen in Settings › Appearance (web/src/appearance.ts), for the
// title bar, the menus and the app's other windows.
addEventListener("DOMContentLoaded", () => {
  const root = document.documentElement;
  const tell = () => void ipcRenderer.invoke("moose:theme", root.dataset.theme ?? "system");
  new MutationObserver(tell).observe(root, { attributes: true, attributeFilter: ["data-theme"] });
  tell();
});
