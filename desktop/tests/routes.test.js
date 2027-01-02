// The checks that decide which addresses run as the app: a wrong answer
// either runs the app under a site it shouldn't, or strands a link.

import { test } from "node:test";
import assert from "node:assert/strict";
import {
  isAppOrigin,
  isAppPage,
  isAppRoot,
  isMovePage,
  linkFromAppLink,
  linkingAt,
  linkToOpen,
  mayMove,
  mayNavigate,
  serverToOpen,
  typedLink,
  typedServer,
} from "../src/setup/routes.js";

const SETUP = new URL("moose-app://setup/index.html");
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
  for (const no of ["http://192.168.1.2", "http://localhost.example", "ws://localhost", "moose-app://setup"]) {
    assert.ok(!isAppOrigin(new URL(no)), no);
  }
});

test("an app page moves to links, not to other sites", () => {
  const at = (/** @type {string} */ href) => mayNavigate(HOME, new URL(href));
  assert.ok(at("https://chat.example/"));
  assert.ok(at("https://home.example/join?server=chat.example#code"));
  assert.ok(at("https://home.example/friend#ada.key"));
  assert.ok(at("https://b.example/invite#code"));
  assert.ok(!at("https://news.example/"));
  assert.ok(!at("https://news.example/article"));
  assert.ok(!at("http://chat.example/"));
  assert.ok(!mayNavigate(new URL("https://chat.example/v1/x"), new URL("https://chat.example/")));
  assert.ok(mayNavigate(SETUP, new URL("https://chat.example/invite#code")));
  assert.ok(mayNavigate(SETUP, new URL("https://chat.example/")));
  assert.ok(!mayNavigate(SETUP, new URL("https://chat.example/v1/x")));
  assert.ok(!mayNavigate(SETUP, new URL("http://chat.example/")));
});

test("a moose:// link opens only the invite or setup link it stands for", () => {
  assert.equal(linkFromAppLink("moose://chat.example/invite#AbC")?.href, "https://chat.example/invite#AbC");
  assert.equal(linkFromAppLink("moose://Chat.Example:8443/claim#tok")?.href, "https://chat.example:8443/claim#tok");
  for (const text of [
    "moose://chat.example/",
    "moose://chat.example/invite",
    "moose://chat.example/join#code",
    "moose://chat.example/invite?x=1#AbC",
    "moose://user:pw@chat.example/invite#AbC",
    "moose://evil.example%2fchat.example/invite#AbC",
    "moose:invite#AbC",
    "moose:///invite#AbC",
    "https://chat.example/invite#AbC",
    "--inspect=9229",
    "",
  ]) {
    assert.equal(linkFromAppLink(text), null, text);
  }
});

const DOOR = "0123456789abcdef0123456789abcdef";
const behind = (/** @type {string} */ text) => text.replaceAll("{D}", DOOR).replaceAll("{U}", DOOR.toUpperCase());

test("a link with a door opens the page's own address, which no request carries the door in", () => {
  // The same lists as in RoutesTest.java.
  for (const [link, page] of [
    ["https://chat.example/{D}/", "https://chat.example/#!{D}"],
    ["https://chat.example/{D}", "https://chat.example/#!{D}"],
    ["https://chat.example:8443/{D}/invite#AbC.r.7", "https://chat.example:8443/invite#AbC.r.7!{D}"],
    ["https://chat.example/{D}/claim#tok", "https://chat.example/claim#tok!{D}"],
    ["https://chat.example/invite#AbC!{D}", "https://chat.example/invite#AbC!{D}"],
    ["https://chat.example/#!{D}", "https://chat.example/#!{D}"],
  ]) {
    assert.equal(linkToOpen(behind(link))?.href, behind(page), link);
    assert.equal(linkFromAppLink(behind(link).replace("https:", "moose:"))?.href, behind(page), link);
  }
  for (const text of [
    "https://chat.example/{D}/invite",
    "https://chat.example/{D}/invite#",
    "https://chat.example/{D}/invite#AbC!{D}",
    "https://chat.example/{D}/#x",
    "https://chat.example/{D}/?x=1",
    "https://chat.example/{D}/join?server=b.example#AbC",
    "https://chat.example/{D}/link#x",
    "https://chat.example/{D}/v1/x#y",
    "https://chat.example/{D}//invite#AbC",
    "https://chat.example/{D}/{D}/invite#AbC",
    "https://chat.example/{D}0/invite#AbC",
    "https://chat.example/{U}/invite#AbC",
    "https://chat.example/invite#!{D}",
    "https://chat.example/#x!{D}",
    "http://chat.example/{D}/",
    "https://user:pw@chat.example/{D}/",
  ]) {
    assert.equal(linkToOpen(behind(text)), null, text);
  }
});

test("what people type may lack https://, and nothing else", () => {
  assert.equal(typedLink(behind(" chat.example/{D}/ "))?.href, behind("https://chat.example/#!{D}"));
  assert.equal(typedLink("chat.example:8443/invite#AbC")?.href, "https://chat.example:8443/invite#AbC");
  assert.equal(typedLink("http://localhost:8091/invite#AbC")?.href, "http://localhost:8091/invite#AbC");
  for (const text of ["chat.example", "", "http://chat.example/invite#AbC", "javascript:alert(1)//invite#x", behind("{D}")]) {
    assert.equal(typedLink(text), null, text);
  }
});

test("a server is found by its domain, however it was typed, or by an account on it", () => {
  for (const text of [
    "chat.example",
    " Chat.Example/ ",
    "chat.example.",
    "https://chat.example",
    "http://chat.example/",
    "ada@chat.example",
    "@ada@chat.example",
  ]) {
    assert.equal(String(typedServer(text)), "https://chat.example/", text);
  }
  assert.equal(String(typedServer("chat.example:8443")), "https://chat.example:8443/");
  assert.equal(String(typedServer("http://localhost:8091")), "http://localhost:8091/");
  for (const text of ["203.0.113.7", "https://203.0.113.7/", "203.0.113.7:8443", "[2001:db8::1]"]) {
    assert.equal(typedServer(text), "number", text);
  }
  for (const text of [
    "",
    "ada",
    "chat example",
    "chat.example/invite",
    "https://chat.example/?x=1",
    "https://user:pw@chat.example/",
    "http://chat.example:8080/",
    "javascript:alert(1)",
    "file:///x",
  ]) {
    assert.equal(typedServer(text), null, text);
  }
});

test("a page of the app opens another server at its front page or an invite, and nowhere else", () => {
  for (const [text, page] of [
    ["https://b.example", "https://b.example/"],
    ["https://b.example/", "https://b.example/"],
    ["https://b.example/invite#AbC&name=Ada", "https://b.example/invite#AbC&name=Ada"],
    [behind("https://b.example/{D}/invite#AbC&name=Ada"), behind("https://b.example/invite#AbC&name=Ada!{D}")],
    ["http://localhost:8008/invite#AbC", "http://localhost:8008/invite#AbC"],
  ]) {
    assert.equal(serverToOpen(text)?.href, page, text);
  }
  for (const text of [
    "https://b.example/claim#AbC", "https://b.example/friend#AbC", "https://b.example/join?server=c.example#AbC", "https://b.example/move",
    "https://b.example/v1/x", "https://b.example/?open=x", "https://b.example/#x", "https://b.example/invite", "https://b.example/invite?x=1#AbC",
    behind("https://b.example/{D}/"), "http://b.example/", "http://b.example/invite#AbC", "https://ada:pw@b.example/", "moose-app://setup/", "file:///invite#AbC",
    "javascript:alert(1)//invite#AbC", "b.example", "",
  ]) {
    assert.equal(serverToOpen(text), null, text);
  }
});

test("a new device's link is known for what it is, and opens nothing here", () => {
  for (const [text, type] of [
    ["https://chat.example/link#id.key", "chat.example"],
    [" chat.example/link#id.key ", "chat.example"],
    // A private server opens only by its own link.
    [behind("https://chat.example/{D}/link#id.key"), behind("https://chat.example/{D}/")],
    [behind("https://chat.example/link#id.key!{D}"), behind("https://chat.example/{D}/")],
  ]) {
    assert.equal(linkingAt(text), type, text);
    assert.equal(typedLink(text), null, text);
    assert.equal(typedServer(text), null, text);
  }
  for (const text of ["chat.example", "chat.example/link", "https://chat.example/invite#x", "javascript:alert(1)//link#x", ""]) {
    assert.equal(linkingAt(text), null, text);
  }
});

test("only an app's front page opens the window an account moves in, and no page moves to it", () => {
  const to = (/** @type {string} */ href) => mayMove(HOME, new URL(behind(href)));
  assert.ok(to("https://b.example/move"));
  assert.ok(to("https://b.example/move#!{D}"));
  for (const href of [
    "https://chat.example/move",
    "https://b.example/",
    "https://b.example/move/x",
    "https://b.example/move?x=1",
    "https://b.example/move#x",
    "https://b.example/{D}/move",
    "http://b.example/move",
    "https://user:pw@b.example/move",
    "moose-app://setup/move",
  ]) {
    assert.ok(!to(href), href);
  }
  const move = new URL("https://b.example/move");
  for (const from of [SETUP, new URL("https://chat.example/invite#x"), new URL("https://chat.example/v1/x"), move]) {
    assert.ok(!mayMove(from, move), from.href);
  }
  for (const from of [HOME, SETUP, new URL("https://b.example/")]) assert.ok(!mayNavigate(from, move), from.href);
  assert.ok(!mayNavigate(move, new URL("https://c.example/invite#x")));
  assert.ok(!mayNavigate(move, new URL("https://b.example/")));
  assert.ok(mayNavigate(move, move), "its Reload button");
  assert.ok(isMovePage(move) && !isAppPage(move));
});

test("an app page moves to another server's root only with its door", () => {
  assert.ok(mayNavigate(HOME, new URL(behind("https://b.example/#!{D}"))));
  assert.ok(mayNavigate(SETUP, new URL(behind("https://b.example/#!{D}"))));
  assert.ok(!mayNavigate(HOME, new URL(behind("https://b.example/#x!{D}"))));
  // Never at the address with the door in its path, also on the same server.
  assert.ok(!mayNavigate(HOME, new URL(behind("https://chat.example/{D}/"))));
  assert.ok(!isAppPage(new URL(behind("https://chat.example/{D}/"))));
  assert.ok(isAppRoot(HOME) && !isAppRoot(new URL(behind("https://chat.example/#!{D}"))));
  assert.ok(!isAppRoot(new URL("https://chat.example/invite#AbC")));
});
