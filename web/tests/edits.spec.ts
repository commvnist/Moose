// An edit made while the server can't be reached: it shows as on its way,
// goes once the server can, and where it is then refused, its words are
// there to send again. Against a server of its own.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { test, expect, type Browser, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";
import { watchConsole } from "./console";

watchConsole();

const DB = `${process.env.E2E_DB ?? "moose_e2e"}_edits`;
const DOMAIN = "edits.localhost";
const AT = PORT + 95;
const ORIGIN = `http://${DOMAIN}:${AT}`;
const MEDIA = `${tmpdir()}/moose_e2e_media_${DB}`;
const DATABASES = process.env.MOOSE_TEST_DATABASE_URL!;
const env = {
  ...process.env,
  MOOSE_DATABASE_URL: `${DATABASES.replace(/\/[^/]*$/, "")}/${DB}`,
  MOOSE_DOMAIN: DOMAIN,
  MOOSE_LISTEN: `127.0.0.1:${AT}`,
  MOOSE_WEB_ORIGIN: ORIGIN,
  MOOSE_WEB_DIR: "dist",
  MOOSE_MEDIA_DIR: MEDIA,
};

let server: ChildProcess;

async function start() {
  server = spawn("../target/debug/moosed", ["serve"], { env, stdio: "ignore" });
  await expect
    .poll(() => fetch(`http://127.0.0.1:${AT}/healthz`).then((r) => r.ok, () => false), { timeout: 30_000, intervals: [25, 50, 100] })
    .toBe(true);
}

function stop() {
  return new Promise<void>((done) => {
    if (!server || server.exitCode !== null) return done();
    server.once("exit", () => done());
    server.kill("SIGTERM");
  });
}

test.beforeAll(async () => {
  const drop = `DROP DATABASE IF EXISTS ${DB} WITH (FORCE)`;
  execFileSync("psql", [DATABASES, "-qc", drop, "-c", `CREATE DATABASE ${DB}`]);
  mkdirSync(MEDIA, { recursive: true });
  await start();
});

test.afterAll(async () => {
  await stop();
  execFileSync("psql", [DATABASES, "-qc", `DROP DATABASE IF EXISTS ${DB} WITH (FORCE)`]);
  rmSync(MEDIA, { recursive: true, force: true });
});

/// A browser profile of its own.
async function person(browser: Browser): Promise<Page> {
  const context = await browser.newContext();
  await context.route(ENGINE_WORKER, async (route) => {
    const response = await route.fetch({ url: route.request().url().replace(DOMAIN, "127.0.0.1") });
    const { "content-encoding": _, "content-length": _length, ...headers } = response.headers();
    await route.fulfill({ status: response.status(), headers, body: CUT + (await response.text()) });
  });
  const page = await context.newPage();
  return page;
}

const box = (page: Page) => page.getByRole("textbox", { name: "Message #general" });
const editing = (page: Page) => page.getByRole("textbox", { name: "Edit your message" });
const row = (page: Page, text: string) => page.getByRole("log", { name: "Messages in general" }).locator("[data-message]", { hasText: text });

async function send(page: Page, text: string) {
  await box(page).fill(text);
  await box(page).press("Enter");
}

/// Changes the page's newest own message, `was`, to `text`.
async function edit(page: Page, was: string, text: string) {
  await box(page).press("ArrowUp");
  await expect(editing(page)).toHaveValue(was);
  await editing(page).fill(text);
  await editing(page).press("Enter");
}

/// Put before the app's engine worker: `__offline(true)` ends its
/// connections and lets none be made until `__offline(false)`.
const CUT = `(() => {
  const Original = self.WebSocket;
  const sockets = new Set();
  let offline = false;
  self.__offline = (on) => {
    offline = on;
    if (on) for (const socket of sockets) socket.close();
  };
  self.WebSocket = class extends Original {
    constructor(url, protocols) {
      super(offline ? "ws://127.0.0.1:65535/" : url, protocols);
      sockets.add(this);
      this.addEventListener("close", () => sockets.delete(this));
    }
  };
})();
`;
const ENGINE_WORKER = /\/assets\/worker-[\w-]+\.js$/;

async function offline(page: Page, on: boolean) {
  const worker = page.workers().find((w) => ENGINE_WORKER.test(w.url()))!;
  await worker.evaluate((on) => (globalThis as unknown as { __offline(on: boolean): void }).__offline(on), on);
}

test("an edit made offline shows as on its way and goes later, and one then refused opens again with its words", async ({ browser }) => {
  const ada = await person(browser);
  const link = execFileSync("../target/debug/moosed", ["claim-link"], { env }).toString();
  await ada.goto(`${ORIGIN}/claim#${link.match(/claim#(\S+)/)![1]}`);
  await ada.getByLabel("Community name").fill("Garden club");
  await ada.getByLabel("What should people call you?").fill("Ada");
  await ada.getByLabel("Choose a sign-in name").fill("ada");
  await ada.getByLabel("Choose a password").fill("correct horse battery");
  await ada.getByRole("button", { name: "Create community" }).click();
  await ada.getByRole("button", { name: "Invite people" }).click({ timeout: 30_000 });
  const invite = await ada.getByLabel("Community invite link").inputValue();
  await ada.getByRole("button", { name: "Close" }).click();
  await send(ada, "bring yuor seeds");
  await expect(row(ada, "bring yuor seeds")).toBeVisible({ timeout: 30_000 });

  const ben = await person(browser);
  await ben.goto(invite);
  await ben.getByLabel("What should people call you?").fill("Ben");
  await ben.getByLabel("Choose a sign-in name").fill("ben");
  await ben.getByLabel("Choose a password").fill("correct horse battery");
  await ben.getByRole("button", { name: "Join Garden club" }).click();
  await expect(row(ben, "bring yuor seeds")).toBeVisible({ timeout: 60_000 });
  await send(ben, "the beans are in");
  await expect(row(ada, "the beans are in")).toBeVisible({ timeout: 30_000 });

  for (const page of [ada, ben]) await offline(page, true);
  await edit(ada, "bring yuor seeds", "bring your seeds");
  await edit(ben, "the beans are in", "the tomatoes are in");
  await expect(row(ada, "bring your seeds")).toContainText("(edited, waiting for a connection)");
  await expect(row(ben, "the tomatoes are in")).toContainText("(edited, waiting for a connection)");

  await offline(ada, false);
  await expect(row(ada, "bring your seeds").getByText("(edited)")).toBeVisible({ timeout: 60_000 });
  // While Ben is away, Ada makes a rule that his edit matches.
  await ada.getByRole("button", { name: "Community settings" }).click();
  await ada.getByRole("button", { name: "Moderation", exact: true }).click();
  await ada.getByRole("button", { name: "New rule…" }).click();
  await ada.getByLabel("Rule name").fill("No tomatoes");
  await ada.getByLabel("Words and phrases, one per line").fill("tomatoes");
  await ada.getByRole("button", { name: "Create rule" }).click();
  await expect(ada.getByText("No tomatoes")).toBeVisible();
  await ada.getByRole("button", { name: "Close" }).click();

  await offline(ben, false);
  await expect(row(ben, "bring your seeds").getByText("(edited)")).toBeVisible({ timeout: 60_000 });
  // His comes back to him, and Ada sees his message as it was.
  const why = ben.locator(".edit-box").getByText('Your edit wasn\'t saved. It matches this server\'s rule "No tomatoes".');
  await expect(why).toBeVisible({ timeout: 60_000 });
  await expect(editing(ben)).toHaveValue("the tomatoes are in");
  await expect(row(ada, "the beans are in")).toBeVisible();
  // Also after the app was closed.
  await ben.reload();
  await expect(why).toBeVisible({ timeout: 60_000 });
  await expect(editing(ben)).toHaveValue("the tomatoes are in");

  await editing(ben).fill("the squashes are in");
  await editing(ben).press("Enter");
  await expect(editing(ben)).toHaveCount(0);
  await expect(row(ada, "the squashes are in").getByText("(edited)")).toBeVisible({ timeout: 30_000 });

  // One still being written is there again once the app was closed, for as long as its message is.
  await box(ben).press("ArrowUp");
  await expect(editing(ben)).toHaveValue("the squashes are in");
  await editing(ben).fill("the squashes and the");
  await ben.waitForTimeout(2_000);
  await ben.reload();
  await expect(editing(ben)).toHaveValue("the squashes and the", { timeout: 60_000 });
  await ben.goto("about:blank");
  await row(ada, "the squashes are in").hover();
  await row(ada, "the squashes are in").getByRole("button", { name: "Delete message" }).click();
  await ada.getByRole("alertdialog").getByRole("button", { name: "Delete" }).click();
  await expect(row(ada, "the squashes are in")).toHaveCount(0, { timeout: 30_000 });
  await ben.goto(ORIGIN);
  await expect(row(ben, "bring your seeds")).toBeVisible({ timeout: 60_000 });
  await expect(row(ben, "the squashes are in")).toHaveCount(0, { timeout: 30_000 });
  await expect(editing(ben)).toHaveCount(0);
  await ben.waitForTimeout(1_500);
  await ben.reload();
  await expect(row(ben, "bring your seeds")).toBeVisible({ timeout: 60_000 });
  await expect(editing(ben)).toHaveCount(0);

  // Pressed twice before the first is through, a change is made once, and
  // nothing says that it wasn't.
  const card = ada.getByRole("dialog", { name: "Ben" });
  await ada.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /Ben/ }).click();
  await card.getByRole("button", { name: "Time out…" }).click();
  await ada.getByRole("dialog", { name: /Time out/ }).getByRole("button", { name: /^Time out/ }).click();
  const end = card.getByRole("button", { name: "End timeout" });
  await expect(end).toBeVisible({ timeout: 30_000 });
  await end.evaluate((button: HTMLButtonElement) => (button.click(), button.click()));
  await expect(card.getByRole("button", { name: "Time out…" })).toBeVisible({ timeout: 30_000 });
  await ada.waitForTimeout(1_000);
  expect(await card.locator(".notice").allTextContents()).toEqual([]);
});
