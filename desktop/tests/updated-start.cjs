// Loaded into the app before its own code (window.spec.ts): it takes itself
// for an AppImage, and asks nobody for a newer one.
const { app, net } = require("electron");
Object.defineProperty(app, "isPackaged", { value: true });
Object.assign(process.env, { APPIMAGE: "/tmp/none/Moose.AppImage", APPDIR: require("node:path").dirname(process.resourcesPath) });
net.request = () => {
  throw new Error("no network in this test");
};
