// @ts-check
// Runs before the app's pages: gives them what the website can't have, a
// mute key that works while the app is in the background
// (web/src/desktop.ts), link previews made on this device (preview.js,
// web/src/previews.ts), the unread count on the app's icon, for how long
// the computer wasn't used (idle.js), the system's key store (keys.js,
// web/src/system.ts), the room on the disk (space.js), and the way back to
// the setup page (web/src/appServers.ts). main.js answers only the app's own pages.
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
  /** Whether the app may end and open again by itself, for an update (install.js), and whether it is in a call or sends something. @param {boolean} can @param {boolean} busy */
  restartable: (can, busy) => void ipcRenderer.invoke("moose:restartable", can === true, busy === true),
  servers: {
    signedIn: () => void ipcRenderer.invoke("moose:signed-in"),
    /** @param {string} server filled in on the setup page */
    show: (server) => void ipcRenderer.invoke("moose:show-servers", String(server)),
    /** For the setup page alone. @param {string} origin taken off the list */
    forget: (origin) => void ipcRenderer.invoke("moose:forget-server", String(origin)),
  },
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
