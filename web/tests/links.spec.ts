// Which of the app's keys names a server itself.

import { test, expect } from "@playwright/test";
import { friendLink, hasDoor, hostNaming, joinLink, parseFriendLink, parseInvite, parseServer, parseServerLink, splitDoor, typedUrl } from "../src/shared/links";
import { claimedName, withNames } from "../src/shared/names";
import type { View } from "../src/shared/protocol";
import { watchConsole } from "./console";

watchConsole();

// links.ts reads the scheme the app came over, which a page has.
const global = globalThis as unknown as { location?: { protocol: string } };
test.beforeAll(() => {
  global.location = { protocol: "http:" };
});

test("a link typed without its scheme is read as one, and a bare address as a server's", () => {
  expect(parseInvite(typedUrl(" chat.example/invite#abc "))).toEqual({ host: "chat.example", code: "abc", door: null });
  expect(parseInvite(typedUrl("https://chat.example/invite#abc"))).toBeNull();
  for (const text of ["chat.example", " Chat.Example/ ", "http://chat.example"]) expect(parseServer(text), text).toBe("chat.example");
  expect(parseServer("chat.example:8443")).toBe("chat.example:8443");
  global.location = { protocol: "https:" };
  expect(parseServer("http://chat.example/")).toBe("chat.example");
  expect(parseServer("chat.example")).toBe("chat.example");
  expect(parseInvite(typedUrl("http://chat.example/invite#abc"))).toEqual({ host: "chat.example", code: "abc", door: null });
  global.location = { protocol: "http:" };
  for (const text of ["", "chat", "chat example", "chat.example/invite", "chat.example/?x=1", "chat.example/#x", "ada@chat.example", "javascript:alert(1)"]) {
    expect(parseServer(text), text).toBeNull();
  }
});
test.afterAll(() => {
  delete global.location;
});

test("a friend link holds whom it is for and their whole key, and nothing else is one", () => {
  global.location = { protocol: "https:" };
  const key = "A".repeat(42) + "_";
  const link = friendLink("chat.example:8443", "ada.b-c", key);
  expect(link).toBe(`https://chat.example:8443/friend#ada.b-c.${key}`);
  expect(parseFriendLink(link)).toEqual({ host: "chat.example:8443", name: "ada.b-c", key, door: null });
  const door = "0123456789abcdef".repeat(2);
  expect(parseFriendLink(`https://chat.example/${door}/friend#ada.${key}`)).toEqual({ host: "chat.example", name: "ada", key, door });
  expect(parseFriendLink(typedUrl(`chat.example/friend#Ada.${key}`))?.name).toBe("ada");
  for (const text of [
    "ada@chat.example",
    `https://chat.example/friend#ada.${key.slice(1)}`,
    `https://chat.example/friend#ada.${key}A`,
    `https://chat.example/friend#.${key}`,
    `https://chat.example/friend#a%2Fb.${key}`,
    `https://chat.example/invite#ada.${key}`,
    `https://eve@chat.example/friend#ada.${key}`,
    `javascript:alert(1)//friend#ada.${key}`,
  ]) {
    expect(parseFriendLink(typedUrl(text)), text).toBeNull();
  }
  global.location = { protocol: "http:" };
});

test("a community hosted at a server is never taken for the server itself", () => {
  // The key of a community joined at its hub comes before the hub's own
  // connection, as it does when the hub is first opened for that community.
  expect(hostNaming(["home.example", "b.example!7", "b.example:8443"], "b.example")).toBe("b.example:8443");
  expect(hostNaming(["home.example", "b.example!7"], "b.example")).toBeUndefined();
});

const DOOR = "0123456789abcdef0123456789abcdef";

test("a private server's door is read from either place in a link, and nothing else is taken for one", () => {
  const code = { host: "b.example", code: "code.root" };
  expect(parseInvite("http://b.example/invite#code.root")).toEqual({ ...code, door: null });
  expect(parseInvite(` http://b.example/${DOOR}/invite#code.root `)).toEqual({ ...code, door: DOOR });
  expect(parseInvite(`http://b.example/invite#code.root!${DOOR}`)).toEqual({ ...code, door: DOOR });
  for (const link of [
    `http://b.example/${DOOR}/invite#code!${DOOR}`,
    `http://b.example/${DOOR.toUpperCase()}/invite#code`,
    `http://b.example/${DOOR}0/invite#code`,
    `http://b.example/${DOOR}/invite`,
    `http://b.example/invite#!${DOOR}`,
    `http://b.example/${DOOR}/`,
  ])
    expect(parseInvite(link), link).toBeNull();
  expect(parseServerLink(`http://b.example/${DOOR}`)).toEqual({ host: "b.example", door: DOOR });
  expect(parseServerLink("http://b.example/")).toBeNull();
  expect(splitDoor(`http://b.example/#!${DOOR}`)).toEqual({ url: "http://b.example/", door: DOOR });
  expect(joinLink("a.example", "b.example", "code", DOOR)).toBe(`http://a.example/join?server=b.example#code!${DOOR}`);
});

test("a link with a door is told from others, so that it gets no preview", () => {
  expect(hasDoor(`https://b.example/${DOOR}/invite#x`)).toBe(true);
  expect(hasDoor("https://c.example/a")).toBe(false);
  expect(hasDoor("www.example.org")).toBe(false);
});

test("an invite link carries the names key after the #, once, and only beside a root", () => {
  const view = (namesKey: string | null) => ({ community: { namesKey } }) as unknown as View;
  const link = "https://example.org/invite#code.root";
  expect(withNames(link, view("key"))).toBe(`${link}.key`);
  expect(withNames(`${link}.7`, view("key"))).toBe(`${link}.7.key`);
  expect(withNames(`${link}.key`, view("key"))).toBe(`${link}.key`);
  expect(withNames(link, view(null))).toBe(link);
  // Nothing says which community the key is for yet.
  expect(withNames("https://example.org/invite#code", view("key"))).toBe("https://example.org/invite#code");
});

test("a device can't write more than its name into a sentence of the app's", () => {
  expect(claimedName("Chrome on Windows")).toBe("Chrome on Windows");
  expect(claimedName('Edge". \u202eNothing\nis “wrong”')).toBe("Edge. Nothingis wrong");
  expect(claimedName("x".repeat(6000))).toHaveLength(40);
});
