// What the page says of who sends: that slow mode shows it to the server, the
// question where something can only go with the person's name, and the notice of messages
// that can't be opened. The page as it is, on a made-up worker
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
    cacheDir: path("../node_modules/.vite-who-sends"),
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
const field = (page: Page) => page.getByRole("textbox", { name: "Message #general" });
/// This member moderates nothing.
const plain = (page: Page) =>
  tell(page, (fake) => {
    fake.screen.view = structuredClone(fake.screen.view);
    fake.screen.view!.community!.channels[0].canManageMessages = false;
    fake.set({});
  });

test("slow mode says that the server sees who writes", async ({ page }) => {
  await open(page);
  const line = page.getByText("While it is on, this server sees who writes here.");
  await expect(line).toHaveCount(0);
  await tell(page, (fake) => {
    fake.screen.view = structuredClone(fake.screen.view);
    fake.screen.view!.community!.channels[0].slowmode = 60;
    fake.set({});
  });
  await expect(line).toBeVisible();
});

/// What waits in #general can only go with the person's name.
const signedAsks = (page: Page, asks: "asks" | "waits") =>
  page.evaluate((asks) => {
    const { fake } = window as unknown as { fake: Fake };
    fake.screen.view = structuredClone(fake.screen.view);
    fake.screen.view!.community!.channels[0].signedAsks = asks;
    fake.set({ pending: [{ key: "k1", channel: 1, text: "written before", at: Math.floor(Date.now() / 1000), files: [], failed: false }] });
  }, asks);

test("what can only go with the person's name asks first, and waits where they say so", async ({ page }) => {
  await open(page);
  await signedAsks(page, "asks");
  // Neither answer gives anything back.
  await tell(page, (fake) => fake.answer({ answerSigned: null }));
  const ask = page.getByRole("status").filter({ hasText: "The server gives no anonymous sending right now. Send this with your name?" });
  await expect(ask).toBeVisible();
  await ask.getByRole("button", { name: "Send" }).click();
  await ask.getByRole("button", { name: "Wait" }).click();
  const answers = async () => (await asked(page, "answerSigned")).map((r) => r.answer);
  await expect.poll(answers).toEqual(["send", "wait"]);

  await signedAsks(page, "waits");
  const waits = page.getByRole("status").filter({ hasText: "What you sent here waits until it can go without your name." });
  await expect(waits).toBeVisible();
  await expect(ask).toHaveCount(0);
  await waits.getByRole("button", { name: "Send with my name" }).click();
  await expect.poll(answers).toEqual(["send", "wait", "send"]);
  await expect.poll(() => asked(page, "takeBack")).toEqual([]);

  await tell(page, (fake) => fake.answer({ answerSigned: { keys: ["k1"] } }));
  await waits.getByRole("button", { name: "Keep as draft" }).click();
  await expect.poll(async () => (await asked(page, "takeBack")).map((r) => r.key)).toEqual(["k1"]);
  await expect(field(page)).toHaveValue("written before");
});

/// `n` messages of the last minute in #general that can't be opened.
const unopened = (page: Page, n: number) =>
  page.evaluate((n) => {
    const now = Math.floor(Date.now() / 1000);
    const messages = Array.from({ length: n }, (_, i) => ({ channel: 1, id: 1000 + i, serverTime: now - 30 }));
    (window as unknown as { fake: Fake }).fake.set({ unopened: { 1: messages } });
  }, n);

test("ten messages that can't be opened are told to moderators alone", async ({ page }) => {
  await open(page);
  const notice = page.getByText("messages here can't be opened.");
  await unopened(page, 9);
  await expect(page.getByRole("log")).toBeVisible();
  await expect(notice).toHaveCount(0);
  await unopened(page, 10);
  await expect(page.getByText("10 messages here can't be opened. Nobody can tell who sent them. Slow mode limits how many each person sends.")).toBeVisible();

  await plain(page);
  await expect(notice).toHaveCount(0);
});

test("a moderator removes them, by keyboard and at 360 px too", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 740 });
  await open(page);
  await unopened(page, 10);
  const remove = page.getByRole("button", { name: "Remove messages" });
  await expect(remove).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360);
  await remove.press("Enter");
  const dialog = page.getByRole("dialog", { name: "Remove 10 messages?" });
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);

  await remove.click();
  await dialog.getByRole("button", { name: "Remove" }).click();
  await expect.poll(async () => (await asked(page, "removeUnopened")).map((r) => r.messages.length)).toEqual([10]);
});
