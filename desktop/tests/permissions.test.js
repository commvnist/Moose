// Which permissions the app's pages get: a wrong answer either lets a page
// that isn't the app's listen or watch, or leaves calls without a
// microphone.

import { test } from "node:test";
import assert from "node:assert/strict";
import { accelerator, mayCaptureScreen, mayCheck, mayRequest } from "../src/permissions.js";

const APP = new Set(["https://chat.example"]);
const page = "https://chat.example/";

test("the app's pages may use the microphone and camera", () => {
  for (const mediaTypes of [["audio"], ["video"], ["audio", "video"]]) {
    assert.equal(mayRequest("media", { requestingUrl: page, securityOrigin: page, mediaTypes }, APP), true, String(mediaTypes));
  }
  assert.equal(mayCheck("media", "https://chat.example", { securityOrigin: page, mediaType: "audio" }, APP), true);
  assert.equal(mayCheck("media", "https://chat.example", { securityOrigin: page, mediaType: "video" }, APP), true);
});

test("no other page may, nor a request for no device or an unknown one", () => {
  for (const url of ["https://other.example/", "https://chat.example.evil/", "http://chat.example/", "moose-app://setup/index.html", "not a url"]) {
    assert.equal(mayRequest("media", { requestingUrl: url, securityOrigin: url, mediaTypes: ["audio"] }, APP), false, url);
    assert.equal(mayCheck("media", url, { securityOrigin: url, mediaType: "audio" }, APP), false, url);
  }
  assert.equal(mayRequest("media", { requestingUrl: page, securityOrigin: page, mediaTypes: [] }, APP), false);
  assert.equal(mayRequest("media", { requestingUrl: page, securityOrigin: page }, APP), false);
  assert.equal(mayCheck("media", "https://chat.example", { securityOrigin: page, mediaType: "unknown" }, APP), false);
  assert.equal(mayCheck("media", "https://chat.example", { securityOrigin: page }, APP), false);
});

test("the frame asking decides, not the page around it", () => {
  // securityOrigin is the asking frame's origin; requestingUrl is only the
  // last URL that frame loaded (about:blank, srcdoc, a redirect), so it
  // decides nothing while securityOrigin is given.
  assert.equal(mayRequest("media", { requestingUrl: page, securityOrigin: "https://other.example/", mediaTypes: ["audio"] }, APP), false);
});

test("the app's pages may show notifications, and no other page may", () => {
  assert.equal(mayRequest("notifications", { requestingUrl: page, securityOrigin: page }, APP), true);
  assert.equal(mayCheck("notifications", "https://chat.example", { securityOrigin: page }, APP), true);
  for (const url of ["https://other.example/", "http://chat.example/", "moose-app://setup/index.html"]) {
    assert.equal(mayRequest("notifications", { requestingUrl: url, securityOrigin: url }, APP), false, url);
    assert.equal(mayCheck("notifications", url, { securityOrigin: url }, APP), false, url);
  }
});

test("the app's pages may go full screen (a shared screen, say), and no other page may", () => {
  assert.equal(mayRequest("fullscreen", { requestingUrl: page, securityOrigin: page }, APP), true);
  assert.equal(mayCheck("fullscreen", "https://chat.example", { securityOrigin: page }, APP), true);
  for (const url of ["https://other.example/", "http://chat.example/", "moose-app://setup/index.html"]) {
    assert.equal(mayRequest("fullscreen", { requestingUrl: url, securityOrigin: url }, APP), false, url);
    assert.equal(mayCheck("fullscreen", url, { securityOrigin: url }, APP), false, url);
  }
});

test("the clipboard is open to every page, and nothing else to any", () => {
  assert.equal(mayRequest("clipboard-sanitized-write", { requestingUrl: "moose-app://setup/index.html" }, APP), true);
  assert.equal(mayCheck("clipboard-sanitized-write", "moose-app://setup", {}, APP), true);
  for (const permission of ["geolocation", "clipboard-read", "midi", "openExternal"]) {
    assert.equal(mayRequest(permission, { requestingUrl: page, securityOrigin: page }, APP), false, permission);
    assert.equal(mayCheck(permission, "https://chat.example", { securityOrigin: page }, APP), false, permission);
  }
});

test("only the app's pages may share a screen", () => {
  assert.equal(mayRequest("display-capture", { requestingUrl: page, securityOrigin: page }, APP), true);
  assert.equal(mayCheck("display-capture", "https://chat.example", { securityOrigin: page }, APP), true);
  assert.equal(mayCaptureScreen("https://chat.example", APP), true);
  for (const url of ["https://other.example/", "moose-app://setup/index.html", "moose-app://picker/index.html", "not a url"]) {
    assert.equal(mayRequest("display-capture", { requestingUrl: url, securityOrigin: url }, APP), false, url);
    assert.equal(mayCheck("display-capture", url, { securityOrigin: url }, APP), false, url);
    assert.equal(mayCaptureScreen(url, APP), false, url);
  }
});

test("a page's mute key becomes a shortcut only if it can't take what the person types", () => {
  assert.equal(accelerator("Ctrl+Shift+KeyM"), "Control+Shift+M");
  assert.equal(accelerator("Ctrl+Digit1"), "Control+1");
  assert.equal(accelerator("Ctrl+Alt+Meta+KeyS"), "Control+Alt+Super+S");
  assert.equal(accelerator("Meta+KeyK"), "Super+K");
  assert.equal(accelerator("F13"), "F13");
  assert.equal(accelerator("Shift+F2"), "Shift+F2");
  // A letter or digit types alone, with Shift, with Option (Alt) on macOS
  // and with AltGr, which Windows reports as Ctrl+Alt; other keys aren't
  // offered.
  for (const hotkey of ["KeyM", "Shift+KeyM", "Digit1", "Alt+KeyE", "Alt+Digit2", "Ctrl+Alt+KeyS", "Alt+Shift+KeyE", "Space", "Ctrl+Space", "Shift+Ctrl+KeyM", "Ctrl+KeyM+KeyN", "F25", "ctrl+KeyM", "", null, 5]) {
    assert.equal(accelerator(hotkey), null, String(hotkey));
  }
});
