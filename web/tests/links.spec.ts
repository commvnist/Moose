// Which of the app's keys names a server itself.

import { test, expect } from "@playwright/test";
import { hostNaming } from "../src/links";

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
