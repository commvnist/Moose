// The checks that decide which addresses run as the app: a wrong answer
// either runs the app under a site it shouldn't, or strands a link.

import { test } from "node:test";
import assert from "node:assert/strict";
import { isAppOrigin, linkFromAppLink, linkToOpen, mayNavigate } from "../src/setup/routes.js";

const SETUP = new URL("comvoip://setup/index.html");
const HOME = new URL("https://chat.example/");

test("only invite and setup links open from the setup page", () => {
  assert.equal(linkToOpen("  https://chat.example/invite#AbC  ")?.href, "https://chat.example/invite#AbC");
  assert.equal(linkToOpen("https://chat.example/claim#tok")?.href, "https://chat.example/claim#tok");
  assert.equal(linkToOpen("http://localhost:8091/invite#AbC")?.href, "http://localhost:8091/invite#AbC");
  for (const text of [
    "chat.example",
    "https://chat.example/",
    "https://chat.example/invite",
    "https://chat.example/invite#",
    "http://chat.example/invite#AbC",
    "https://user:pw@chat.example/invite#AbC",
    "javascript:alert(1)//invite#x",
    "file:///invite#x",
  ]) {
    assert.equal(linkToOpen(text), null, text);
  }
});

test("plain HTTP runs the app only on this machine", () => {
  for (const ok of ["http://localhost:1", "http://b.localhost:2", "http://127.0.0.1", "http://[::1]:3", "https://x.example"]) {
    assert.ok(isAppOrigin(new URL(ok)), ok);
  }
  for (const no of ["http://192.168.1.2", "http://localhost.example", "ws://localhost", "comvoip://setup"]) {
    assert.ok(!isAppOrigin(new URL(no)), no);
  }
});

test("an app page moves to links, not to other sites", () => {
  const at = (/** @type {string} */ href) => mayNavigate(HOME, new URL(href));
  assert.ok(at("https://chat.example/"));
  assert.ok(at("https://home.example/join?server=chat.example#code"));
  assert.ok(at("https://b.example/invite#code"));
  assert.ok(!at("https://news.example/"));
  assert.ok(!at("https://news.example/article"));
  assert.ok(!at("http://chat.example/"));
  assert.ok(!mayNavigate(new URL("https://chat.example/v1/x"), new URL("https://chat.example/")));
  assert.ok(mayNavigate(SETUP, new URL("https://chat.example/invite#code")));
  assert.ok(!mayNavigate(SETUP, new URL("https://chat.example/")));
});

test("a hemstow:// link, or a comvoip:// one, opens only the invite or setup link it stands for", () => {
  assert.equal(linkFromAppLink("comvoip://chat.example/invite#AbC")?.href, "https://chat.example/invite#AbC");
  assert.equal(linkFromAppLink("hemstow://chat.example/invite#AbC")?.href, "https://chat.example/invite#AbC");
  assert.equal(linkFromAppLink("comvoip://Chat.Example:8443/claim#tok")?.href, "https://chat.example:8443/claim#tok");
  for (const text of [
    "comvoip://chat.example/",
    "comvoip://chat.example/invite",
    "comvoip://chat.example/join#code",
    "comvoip://chat.example/invite?x=1#AbC",
    "comvoip://user:pw@chat.example/invite#AbC",
    "comvoip://evil.example%2fchat.example/invite#AbC",
    "comvoip:invite#AbC",
    "comvoip:///invite#AbC",
    "https://chat.example/invite#AbC",
    "--inspect=9229",
    "",
  ]) {
    assert.equal(linkFromAppLink(text), null, text);
  }
});
