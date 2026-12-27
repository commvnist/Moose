// Loaded into the app before its own code (window.spec.ts): it takes itself
// for the AppImage at MOOSE_TEST_APPIMAGE, and gets what the releases page
// would give out of the folder MOOSE_TEST_RELEASE, or nothing at all with MOOSE_TEST_SILENT.
const { EventEmitter } = require("node:events");
const fs = require("node:fs");
const path = require("node:path");
const { app, net } = require("electron");
const { MOOSE_TEST_APPIMAGE: own = "", MOOSE_TEST_RELEASE: release = "" } = process.env;
Object.defineProperty(app, "isPackaged", { value: true });
Object.assign(process.env, { APPIMAGE: own, APPDIR: path.dirname(process.resourcesPath) });
net.request = /** @type {any} */ ((/** @type {{ method: string, url: string }} */ { method, url }) => {
  const request = new EventEmitter();
  return Object.assign(request, {
    setHeader() {},
    abort() {},
    end() {
      if (process.env.MOOSE_TEST_SILENT) return;
      setImmediate(() => {
        if (method === "HEAD") return request.emit("redirect", 302, "GET", "https://github.com/commvnist/Moose/releases/tag/v9.9.9");
        const response = Object.assign(new EventEmitter(), { statusCode: 200, rawHeaders: [] });
        request.emit("response", response);
        response.emit("data", fs.readFileSync(path.join(release, path.basename(url))));
        response.emit("end");
      });
    },
  });
});
const { readFile, copyFile } = fs.promises;
fs.promises.readFile = /** @type {any} */ ((/** @type {any} */ file, /** @type {any[]} */ ...rest) => readFile(String(file).endsWith("release-signers") ? path.join(release, "release-signers") : file, ...rest));
// It takes until the test says so, but as the app starts.
fs.promises.copyFile = async (...all) => {
  if (app.isReady() && require("electron").BrowserWindow.getAllWindows().length) await new Promise((copied) => Object.assign(globalThis, { copied }));
  return copyFile(...all);
};
require("node:module").syncBuiltinESMExports();
