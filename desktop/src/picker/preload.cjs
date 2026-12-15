// @ts-check
// The screen picker's bridge to main.js: the screens and windows it may
// share, and the person's choice.
const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("picker", {
  sources: () => ipcRenderer.invoke("sources"),
  /** @param {string | null} id @param {boolean} sound */
  choose: (id, sound) => ipcRenderer.invoke("choose", id, sound),
});
