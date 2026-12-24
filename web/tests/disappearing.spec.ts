// What people see of messages that disappear, in a real browser: the page as
// it is, on a made-up worker (tests/fake/client.ts), with no server.

import { test, expect, type Page } from "@playwright/test";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import type { ConversationScreen, View } from "../src/protocol";
import type { Fake } from "./fake/client";
import { watchConsole } from "./console";

watchConsole();

const path = (p: string) => fileURLToPath(new URL(p, import.meta.url));
let server: ViteDevServer;

test.beforeAll(async () => {
  server = await createServer({
    root: path(".."),
    configFile: false,
    logLevel: "error",
    cacheDir: path("../node_modules/.vite-disappearing"),
    server: { host: "127.0.0.1", port: 0, hmr: false },
    plugins: [
      { name: "stand-in", enforce: "pre", resolveId: (id) => (/^\.\.?\/client$/.test(id) ? path("./fake/client.ts") : undefined) },
      react(),
    ],
  });
  await server.listen();
});

test.afterAll(() => server.close());

const WEEK = 7 * 86_400;

type Set = { timer?: number; may?: boolean; clears?: boolean; manages?: boolean };

/// Shows the community as `set` says, or, with `kind`, a conversation so.
async function shows(page: Page, set: Set, kind?: "direct" | "group", more: Partial<ConversationScreen> = {}) {
  if (!page.url().includes("n=10")) await page.goto(`${server.resolvedUrls!.local[0]}?n=10`);
  await page.waitForFunction(() => "fake" in window);
  await page.evaluate(
    ([set, kind, more]) => {
      const { fake } = window as unknown as { fake: Fake };
      const was = fake.screen.view!;
      const community = { ...was.community!, messageTimer: set.timer ?? 0, mayChangeTimer: !!set.may };
      if (set.manages) community.permissions = 0x7fffffff;
      const view: View = { ...was, hubClears: set.clears ?? true, community };
      if (!kind) return fake.set({ view });
      const conversation: ConversationScreen = {
        ...{ key: "here/1", name: kind === "group" ? "Patches" : "Ana", kind, blocked: null, connection: "online", view },
        ...{ messages: fake.screen.messages, pending: [], uploads: [], ready: [1], waiting: [], awaits: {}, lacking: [], earlier: [], spans: {}, notice: null, banner: null },
        ...{ gone: false, replaced: false, joining: null, invited: [], people: {}, host: "here", moveTo: [], homes: [], keptAtHome: false },
        ...{ network: [], reading: null, keyChange: null, readFrom: null },
        ...more,
      };
      fake.set({
        atHome: true,
        home: {
          ...{ friends: [], requests: [], asked: [], conversations: [], conversation, dmsAtHome: true, devices: [] },
          ...{ address: "alex@example.com", displayName: "Alex Reyes", moved: null, notice: null, passwordChanged: null, newSignIns: null },
          ...{ heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [] },
        },
      });
    },
    [set, kind, more] as const,
  );
}

const line = (page: Page) => page.locator(".timer-line");

test("the line above the message box says how long messages stay, and where the server keeps them", async ({ page }) => {
  await shows(page, {});
  await expect(line(page)).toHaveCount(0);
  await shows(page, { timer: WEEK });
  await expect(line(page)).toHaveText("Messages disappear 7 days after they are sent.");
  await shows(page, { timer: 86_400, clears: false });
  await expect(line(page)).toHaveText("Messages disappear from up-to-date apps after 1 day. This server runs an older version and keeps them.");
  await shows(page, {});
  await expect(line(page)).toHaveCount(0);
});

test("what will go is marked with when, and what went leaves its place for replies", async ({ page }) => {
  await shows(page, { timer: WEEK });
  const now = Math.floor(Date.now() / 1000);
  await page.evaluate(
    ([now, week]) => {
      const { fake } = window as unknown as { fake: Fake };
      fake.arrive({ text: "for good" });
      fake.arrive({ text: "for a week", disappearsAfter: week, received: now });
      const root = fake.arrive({ text: "", deleted: true, disappeared: true, replies: 2 });
      fake.arrive({ text: "an answer", replyTo: root, targetRef: `ref${root}` });
    },
    [now, WEEK] as const,
  );
  const row = (text: string) => page.getByRole("article").filter({ hasText: text });
  // From one sender, one after the other: the mark isn't hidden by the first.
  await expect(row("for a week").getByRole("img", { name: /^Disappears / })).toBeVisible();
  await expect(row("for good").getByRole("img", { name: /^Disappears / })).toHaveCount(0);
  await expect(row("2 replies")).toContainText("This message disappeared.");
  await expect(row("an answer").locator(".replied")).toHaveText("This message disappeared.");
});

for (const [who, set, kind, more, said] of [
  ["a member who doesn't manage the community", {}, undefined, {}, "Only people who may manage this community can change this."],
  ["whoever manages it, on an older server", { may: true, manages: true, clears: false }, undefined, {}, "This server needs Moose 0.10 or later for this."],
  ["a group's member", {}, "group", {}, "Only the group's owner can change this."],
  ["one of two, before the other's app allows it", {}, "direct", {}, "Ana has to open Moose 0.10 or later before either of you can change this."],
  ["one of two, with the server away", { may: true }, "direct", { gone: true }, "This can't be changed right now."],
] as [string, Set, "direct" | "group" | undefined, Partial<ConversationScreen>, string][]) {
  test(`how long messages stay can't be changed by ${who}, who is told why`, async ({ page }) => {
    await shows(page, { timer: WEEK, ...set }, kind, more);
    await page.getByRole("button", { name: !kind ? "Community settings" : kind === "group" ? "Group details" : "Disappearing messages", exact: true }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByText(said)).toBeVisible();
    await expect(dialog.getByLabel("Disappearing messages")).toBeDisabled();
    await expect(dialog.getByLabel("Disappearing messages").locator("option:checked")).toHaveText("7 days");
  });
}

test("a choice counts once it is saved, and a length of another app is shown as it is", async ({ page }) => {
  await shows(page, { timer: 2 * 86_400, may: true }, "direct");
  await page.getByRole("button", { name: "Disappearing messages", exact: true }).click();
  const dialog = page.getByRole("dialog");
  const choice = dialog.getByLabel("Disappearing messages");
  await expect(choice.locator("option")).toHaveText(["Off", "1 day", "2 days", "7 days", "30 days", "90 days", "1 year"]);
  const save = dialog.getByRole("button", { name: "Save" });
  await expect(save).toBeDisabled();
  await choice.selectOption("1 day");
  await shows(page, { timer: 2 * 86_400, may: true }, "direct");
  await expect(choice.locator("option:checked")).toHaveText("1 day");
  await save.click();
  await expect(choice.locator("option:checked")).toHaveText("2 days");
  await expect(dialog.getByText("This can't stop anyone from keeping a message", { exact: false })).toBeVisible();
});

test("on a phone, a direct conversation's header has room for the name, the person's status and every button", async ({ page }) => {
  await shows(page, { timer: WEEK }, "direct");
  await page.evaluate(() => {
    const { fake } = window as unknown as { fake: Fake };
    const home = structuredClone(fake.screen.home!);
    const { conversation } = home;
    const community = conversation!.view!.community!;
    community.members = community.members.slice(0, 2);
    const other = community.members.find((m) => m.id !== conversation!.view!.me)!;
    other.online = true;
    other.status = { state: "dnd", stateUntil: 0, textUntil: 0, emoji: "🌴", text: "On holiday until the third of January", ownText: true };
    fake.set({ home: { ...home, conversation: { ...conversation!, name: "Anastasia Papadopoulou" } } });
  });
  await page.setViewportSize({ width: 360, height: 740 });
  const header = page.locator(".channel-header");
  await expect(header.getByRole("button", { name: "Disappearing messages" })).toBeInViewport({ ratio: 1 });
  await expect(header.locator(".peer-status")).toContainText("Do not disturb");
  if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/header-360.png` });
  for (const button of await header.getByRole("button").all()) await expect(button).toBeInViewport({ ratio: 1 });
  const sizes = await header.evaluate((h) => ({
    over: h.scrollWidth - h.clientWidth,
    name: h.querySelector("h1 .channel-name")!.getBoundingClientRect().width,
    mark: h.querySelector(".peer-status")!.getBoundingClientRect().width,
  }));
  expect(sizes.over).toBeLessThanOrEqual(0);
  expect(sizes.name).toBeGreaterThan(60);
  expect(sizes.mark).toBeGreaterThan(10);
});

test("a community's timer that couldn't be saved stays chosen, and the settings say why, each time", async ({ page }) => {
  await shows(page, { may: true, manages: true });
  const why = "This community can't be reached right now. Try again in a moment.";
  const refuse = (words: string) => page.evaluate((words) => (window as unknown as { fake: Fake }).fake.refuse(words), words);
  await refuse(why);
  const dialog = page.getByRole("dialog");
  const choice = dialog.getByLabel("Disappearing messages");
  const save = dialog.getByRole("button", { name: "Save" });
  for (const _ of ["first", "again, opened anew"]) {
    await page.getByRole("button", { name: "Community settings", exact: true }).click();
    await expect(dialog.getByText(why)).toHaveCount(0);
    await choice.selectOption("7 days");
    await save.click();
    await expect(dialog.getByText(why)).toBeVisible();
    await expect(choice.locator("option:checked")).toHaveText("7 days");
    await dialog.getByRole("button", { name: "Undo changes" }).click();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
  }
  await page.getByRole("button", { name: "Community settings", exact: true }).click();
  await choice.selectOption("7 days");
  await refuse("");
  await save.click();
  await expect(save).toHaveCount(0);
});

test("a length chosen for one person isn't there for the next, and a server's refusal is said where it was chosen", async ({ page }) => {
  await shows(page, { may: true }, "direct");
  await page.getByRole("button", { name: "Disappearing messages", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Disappearing messages").selectOption("7 days");
  await shows(page, { may: true }, "direct", { notice: "The server refused it." });
  await expect(dialog.getByText("The server refused it.")).toBeVisible();
  await shows(page, { may: true }, "direct", { key: "here/2", name: "Pete" });
  await expect(page.locator("option:checked", { hasText: "7 days" })).toHaveCount(0);
});
