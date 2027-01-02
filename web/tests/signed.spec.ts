// Signed sending as the page shows it: asked for by a moderator, said over the
// field to everyone, asked about where something already waits, and the notice
// of messages that can't be opened. The page as it is, on a made-up worker
// (tests/fake/client.ts), with no server.

import { fileURLToPath } from "node:url";
import { expect, test, type Page } from "@playwright/test";
import react from "@vitejs/plugin-react";
import { createServer, type ViteDevServer } from "vite";
import type { Request } from "../src/shared/protocol";
import type { Fake } from "./fake/client";
import { shippedPolicy } from "./fake/policy";
import { watchConsole } from "./console";

watchConsole();

const path = (p: string) => fileURLToPath(new URL(p, import.meta.url));
let server: ViteDevServer;
let origin: string;

test.beforeAll(async () => {
  server = await createServer({
    root: path(".."),
    configFile: false,
    logLevel: "error",
    cacheDir: path("../node_modules/.vite-signed"),
    server: { host: "127.0.0.1", port: 0, hmr: false, headers: { "content-security-policy": shippedPolicy() } },
    plugins: [
      {
        name: "stand-in",
        enforce: "pre",
        resolveId: (id) => (/^\.\.?\/client$/.test(id) ? path("./fake/client.ts") : undefined),
      },
      react(),
    ],
  });
  await server.listen();
  origin = server.resolvedUrls!.local[0];
});

test.afterAll(() => server.close());

async function open(page: Page) {
  await page.goto(`${origin}?n=20&kind=plain`);
  await expect(page.getByRole("log", { name: "Messages in general" }).locator(".message").last()).toBeVisible({ timeout: 30_000 });
}
const tell = (page: Page, act: (fake: Fake) => unknown) =>
  page.evaluate((source) => (0, eval)(`(${source})`)((window as unknown as { fake: Fake }).fake) as unknown, act.toString());
async function asked<O extends Request["op"]>(page: Page, op: O) {
  const all = await page.evaluate(async () => {
    const src = "/src/session.ts";
    const { client } = (await import(src)) as { client: { requests: Request[] } };
    return JSON.parse(JSON.stringify(client.requests)) as Request[];
  });
  return all.filter((r): r is Extract<Request, { op: O }> => r.op === op);
}
const acted = (page: Page) => tell(page, (fake) => fake.acted);
const field = (page: Page) => page.getByRole("textbox", { name: "Message #general" });
const line = (page: Page) => page.getByText(/Signed sending is on until .+\. This server sees who writes here\./);
const required = (page: Page) => page.getByRole("button", { name: "Require signed sending…" });

/// Signed sending is on in #general for an hour. Each of these changes a view
/// made anew, as the worker's are: what was sent is compared with.
const turnedOn = (page: Page) =>
  tell(page, (fake) => {
    fake.screen.view = structuredClone(fake.screen.view);
    const c = fake.screen.view!.community!.channels[0];
    c.signedUntil = Math.floor(Date.now() / 1000) + 3600;
    fake.set({});
  });

/// This member moderates nothing.
const plain = (page: Page) =>
  tell(page, (fake) => {
    fake.screen.view = structuredClone(fake.screen.view);
    fake.screen.view!.community!.channels[0].canManageMessages = false;
    fake.set({});
  });

test("a moderator turns it on for an hour and everyone sees it", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Notifications" }).click();
  await required(page).click();
  const dialog = page.getByRole("dialog", { name: "Require signed sending" });
  await expect(dialog.getByText("Until then this server sees who writes in #general. What was written before stays hidden.")).toBeVisible();
  await expect(dialog.getByRole("radio", { name: "1 hour" })).toBeChecked();
  await dialog.getByRole("button", { name: "Require" }).click();
  await expect.poll(() => acted(page)).toEqual([{ kind: "signedSending", channel: 1, hours: 1 }]);

  await turnedOn(page);
  await expect(line(page)).toBeVisible();
  await page.getByRole("button", { name: "Turn off" }).click();
  await expect.poll(() => acted(page)).toContainEqual({ kind: "signedSending", channel: 1, hours: 0 });

  await plain(page);
  await expect(line(page)).toBeVisible();
  await expect(page.getByRole("button", { name: "Turn off" })).toHaveCount(0);
});

test("a member without the right isn't offered it", async ({ page }) => {
  await open(page);
  await plain(page);
  await page.getByRole("button", { name: "Notifications" }).click();
  await expect(page.getByRole("dialog", { name: "Notifications of #general" })).toBeVisible();
  await expect(required(page)).toHaveCount(0);
});

test("a text waiting as it comes on asks first", async ({ page }) => {
  await open(page);
  await turnedOn(page);
  await tell(page, (fake) => {
    fake.screen.view = structuredClone(fake.screen.view);
    fake.screen.view!.community!.channels[0].signedAsks = true;
    fake.set({ pending: [{ key: "k1", channel: 1, text: "written before", at: Math.floor(Date.now() / 1000), files: [], failed: false }] });
    // Sending gives nothing back.
    fake.answer({ answerSigned: null });
  });
  const ask = page.getByRole("status").filter({ hasText: "What you wrote here waits." });
  await expect(ask).toBeVisible();
  await ask.getByRole("button", { name: "Send" }).click();
  await expect.poll(async () => (await asked(page, "answerSigned")).map((r) => r.send)).toEqual([true]);
  await expect.poll(() => asked(page, "takeBack")).toEqual([]);

  await tell(page, (fake) => fake.answer({ answerSigned: { keys: ["k1"] } }));
  await ask.getByRole("button", { name: "Keep as draft" }).click();
  await expect.poll(async () => (await asked(page, "takeBack")).map((r) => r.key)).toEqual(["k1"]);
  await expect(field(page)).toHaveValue("written before");
});

test("it goes away when its time is over", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => {
    fake.screen.view = structuredClone(fake.screen.view);
    fake.screen.view!.community!.channels[0].signedUntil = Math.floor(Date.now() / 1000) + 3;
    fake.set({});
  });
  await expect(line(page)).toBeVisible();
  await expect(line(page)).toHaveCount(0, { timeout: 15_000 });
});

/// `n` messages of the last minute in #general that can't be opened, which the
/// server says `member` sent.
const unopened = (page: Page, n: number, member: number | null) =>
  page.evaluate(
    ({ n, member }) => {
      const fake = (window as unknown as { fake: Fake }).fake;
      const id = member === null ? null : fake.screen.view!.community!.members[member].id;
      const now = Math.floor(Date.now() / 1000);
      fake.set({ unopened: { 1: Array.from({ length: n }, (_, i) => ({ channel: 1, id: 1000 + i, serverTime: now - 30, member: id })) } });
    },
    { n, member },
  );

test("ten messages that can't be opened are told to moderators alone", async ({ page }) => {
  await open(page);
  const notice = page.getByText("messages here can't be opened.");
  await unopened(page, 9, null);
  await expect(page.getByRole("log")).toBeVisible();
  await expect(notice).toHaveCount(0);
  await unopened(page, 10, null);
  await expect(page.getByText("10 messages here can't be opened.")).toBeVisible();
  await expect(page.getByText("As a rule, nobody can tell who sent them.")).toBeVisible();
  await expect(required(page)).toBeVisible();

  await plain(page);
  await expect(notice).toHaveCount(0);
});

test("a moderator removes them and times the sender out", async ({ page }) => {
  await open(page);
  await tell(page, (fake) => {
    // Time out members.
    fake.screen.view!.community!.permissions |= 1 << 10;
  });
  await turnedOn(page);
  await unopened(page, 10, 1);
  await expect(page.getByText("This server says Maren Holt sent them.")).toBeVisible();
  await page.getByRole("button", { name: "Remove messages" }).click();
  await page.getByRole("dialog", { name: "Remove 10 messages?" }).getByRole("button", { name: "Remove" }).click();
  await expect.poll(async () => (await asked(page, "removeUnopened")).map((r) => r.messages.length)).toEqual([10]);

  await page.getByRole("button", { name: "Time out…" }).click();
  await page.getByRole("dialog", { name: "Time out Maren Holt" }).getByRole("button", { name: "Time out" }).click();
  await expect.poll(async () => (await acted(page) as { kind: string }[]).map((a) => a.kind)).toContain("timeout");
});

test("by keyboard and at 360 px", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 740 });
  await open(page);
  await turnedOn(page);
  await unopened(page, 10, 1);
  await expect(line(page)).toBeVisible();
  await expect(page.getByText("This server says Maren Holt sent them.")).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360);
  await page.getByRole("button", { name: "Turn off" }).press("Enter");
  await expect.poll(() => acted(page)).toContainEqual({ kind: "signedSending", channel: 1, hours: 0 });
  await page.getByRole("button", { name: "Remove messages" }).press("Enter");
  const dialog = page.getByRole("dialog", { name: "Remove 10 messages?" });
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);

  await tell(page, (fake) => {
    fake.screen.view = structuredClone(fake.screen.view);
    fake.screen.view!.community!.channels[0].signedUntil = 0;
    fake.set({});
  });
  await page.getByRole("button", { name: "Require signed sending…" }).press("Enter");
  const require = page.getByRole("dialog", { name: "Require signed sending" });
  await require.getByRole("radio", { name: "1 hour" }).press("ArrowDown");
  await expect(require.getByRole("radio", { name: "8 hours" })).toBeChecked();
  await require.getByRole("button", { name: "Require" }).press("Enter");
  await expect.poll(() => acted(page)).toContainEqual({ kind: "signedSending", channel: 1, hours: 8 });
});
