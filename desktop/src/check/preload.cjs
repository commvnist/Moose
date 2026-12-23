// @ts-check
// The website check's bridge to main.js (`openCheck`).
const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("check", {
  servers: () => ipcRenderer.invoke("servers"),
  /** @param {string} address */
  run: (address) => ipcRenderer.invoke("check", String(address)),
});
