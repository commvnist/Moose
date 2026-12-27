// Loaded into the app before its own code (window.spec.ts): its pages are missing.
const fs = require("node:fs");
fs.promises.readdir = /** @type {any} */ (async () => {
  throw Object.assign(new Error("no pages"), { code: "ENOENT" });
});
require("node:module").syncBuiltinESMExports();
