// Loaded into the app before its own code (window.spec.ts): the start takes
// as long as on a computer that has just been turned on.
const { app } = require("electron");
const { whenReady } = app;
app.whenReady = async () => {
  await whenReady.call(app);
  await new Promise((later) => setTimeout(later, 3000));
};
