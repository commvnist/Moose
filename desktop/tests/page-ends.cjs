// Loaded into the app before its own code (window.spec.ts): the process that draws its page ends as it begins.
require("electron").app.on("web-contents-created", (_event, contents) => contents.on("did-start-navigation", () => contents.forcefullyCrashRenderer()));
