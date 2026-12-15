// @ts-check
// Runs before the app's pages: gives them what the website can't have, a
// mute key that works while the app is in the background
// (web/src/desktop.ts) and link previews made on this device (preview.js,
// web/src/previews.ts). main.js answers only the app's own pages.
const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("comvoipDesktop", {
  /** @param {string | null} hotkey */
  setMuteKey: (hotkey) => ipcRenderer.invoke("mute-key", typeof hotkey === "string" ? hotkey : null),
  /** @param {() => void} listener */
  onMuteKey: (listener) => {
    const pressed = () => listener();
    ipcRenderer.on("mute-key-pressed", pressed);
    return () => void ipcRenderer.off("mute-key-pressed", pressed);
  },
  /** @param {string} url */
  preview: (url) => ipcRenderer.invoke("comvoip:preview", String(url)),
});
