// Which permissions the app's pages get: a wrong answer either lets a page
// that isn't the app's listen or watch, or leaves calls without a
// microphone.

import { test } from "node:test";
import assert from "node:assert/strict";
import { mayCheck, mayRequest } from "../src/permissions.js";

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
  for (const url of ["https://other.example/", "https://chat.example.evil/", "http://chat.example/", "comvoip://setup/index.html", "not a url"]) {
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

test("the clipboard is open to every page, and nothing else to any", () => {
  assert.equal(mayRequest("clipboard-sanitized-write", { requestingUrl: "comvoip://setup/index.html" }, APP), true);
  assert.equal(mayCheck("clipboard-sanitized-write", "comvoip://setup", {}, APP), true);
  for (const permission of ["display-capture", "geolocation", "notifications", "clipboard-read", "midi", "openExternal"]) {
    assert.equal(mayRequest(permission, { requestingUrl: page, securityOrigin: page }, APP), false, permission);
    assert.equal(mayCheck(permission, "https://chat.example", { securityOrigin: page }, APP), false, permission);
  }
});
