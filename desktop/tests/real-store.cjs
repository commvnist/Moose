// Loaded into the app before its own code (keys.spec.ts): Playwright starts
// every Electron app with --password-store=basic, which keeps it from the
// keyring a person's app would use.
require("electron").app.commandLine.removeSwitch("password-store");
