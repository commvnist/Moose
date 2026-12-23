// @ts-check
// Runs before the app's pages: gives them what the website can't have, a
// mute key that works while the app is in the background
// (web/src/desktop.ts), link previews made on this device (preview.js,
// web/src/previews.ts), the unread count on the app's icon, for how long
// the computer wasn't used (idle.js), the system's key store (keys.js,
// web/src/system.ts), and the room on the disk (space.js). main.js answers only the app's own pages.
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
});
