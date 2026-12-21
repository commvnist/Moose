// Which of the app's keys names a server itself.

import { test, expect } from "@playwright/test";
import { hostNaming } from "../src/links";
import { claimedName, withNames } from "../src/names";
import type { View } from "../src/protocol";
import { watchConsole } from "./console";

watchConsole();

// links.ts reads the scheme the app came over, which a page has.
const global = globalThis as unknown as { location?: { protocol: string } };
test.beforeAll(() => {
  global.location = { protocol: "http:" };
});
test.afterAll(() => {
  delete global.location;
});

test("a community hosted at a server is never taken for the server itself", () => {
  // The key of a community joined at its hub comes before the hub's own
  // connection, as it does when the hub is first opened for that community.
  expect(hostNaming(["home.example", "b.example!7", "b.example:8443"], "b.example")).toBe("b.example:8443");
  expect(hostNaming(["home.example", "b.example!7"], "b.example")).toBeUndefined();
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
