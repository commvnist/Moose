// The Android app's worker runs only what its page hands it (src/given.ts),
// whatever the server answers in place of those files. The app is stood in
// for by its way to the phone's keys, and by who asks: what the page asks for
// is answered from the build, as from the app; what the worker asks for, by a
// server of another build or with something else. Against a server of its own.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { test, expect, type Browser, type Page, type Request } from "@playwright/test";
import { PORT } from "../playwright.config";
import { watchConsole } from "./console";

watchConsole();

const DB = `${process.env.E2E_DB ?? "moose_e2e"}_given`;
const DOMAIN = "given.localhost";
const AT = PORT + 96;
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

test.beforeEach(async () => {
  const drop = `DROP DATABASE IF EXISTS ${DB} WITH (FORCE)`;
  execFileSync("psql", [DATABASES, "-qc", drop, "-c", `CREATE DATABASE ${DB}`]);
  mkdirSync(MEDIA, { recursive: true });
  server = spawn("../target/debug/moosed", ["serve"], { env, stdio: "ignore" });
  await expect
    .poll(() => fetch(`http://127.0.0.1:${AT}/healthz`).then((r) => r.ok, () => false), { timeout: 30_000, intervals: [25, 50, 100] })
    .toBe(true);
});

test.afterEach(async () => {
  await new Promise<void>((done) => {
    if (server.exitCode !== null) return done();
    server.once("exit", () => done());
    server.kill("SIGTERM");
  });
  execFileSync("psql", [DATABASES, "-qc", `DROP DATABASE IF EXISTS ${DB} WITH (FORCE)`]);
  rmSync(MEDIA, { recursive: true, force: true });
});

const claim = () => `${ORIGIN}/claim#${execFileSync("../target/debug/moosed", ["claim-link"], { env }).toString().match(/claim#(\S+)/)![1]}`;

/// A page of the app; `phone`, as in the Android app.
async function app(browser: Browser, phone = true): Promise<Page> {
  const context = await browser.newContext();
  if (phone) {
    await context.addInitScript(() => {
      const keys = {
        onmessage: null as ((event: { data: string }) => void) | null,
        postMessage: (asked: string) => void setTimeout(() => keys.onmessage?.({ data: JSON.stringify({ id: asked.split(" ")[0], kind: "none", run: "1" }) })),
      };
      Object.assign(globalThis, { mooseKeys: keys });
    });
  }
  return context.newPage();
}

async function found(page: Page) {
  await page.goto(claim());
  await page.getByLabel("Community name").fill("Garden club");
  await page.getByLabel("What should people call you?").fill("Ada");
  const password = page.getByRole("button", { name: "Use a password instead" });
  if (await password.count()) await password.click();
  await page.getByLabel("Choose a password").fill("correct horse battery");
  await page.getByRole("button", { name: "Create community" }).click();
}
const founded = (page: Page) => page.getByRole("heading", { name: "Garden club" });

/// Has every request of `page` name who asked: the page or its worker.
const tellWho = (page: Page) =>
  page.context().route(/\/claim$|\/assets\/(index|worker)-[\w-]+\.js$/, async (route) => {
    const response = await route.fetch({ url: route.request().url().replace(DOMAIN, "127.0.0.1") });
    const { "content-encoding": _, "content-length": _length, ...headers } = response.headers();
    await route.fulfill({ status: response.status(), headers: { ...headers, "referrer-policy": "unsafe-url" }, body: await response.text() });
  });
const byWorker = (request: Request) => /\/assets\/worker-/.test(request.headers().referer ?? "");

/// What a server may say to the worker, by the file's ending.
const ANSWERS: Record<string, (ending: string) => { status: number; contentType?: string; body: string }> = {
  "has none of them": () => ({ status: 404, body: "" }),
  "answers with something else": (ending) =>
    ending === "wasm"
      ? { status: 200, contentType: "application/wasm", body: "not the engine" }
      : { status: 200, contentType: "text/javascript", body: `globalThis.theServers = true; export default "";` },
};

for (const [what, answer] of Object.entries(ANSWERS)) {
  test(`the Android app's worker runs what its page hands it where the server ${what}`, async ({ browser }) => {
    const page = await app(browser);
    const asked: string[] = [];
    await page.context().route("**/assets/*", async (route) => {
      const request = route.request();
      if (!byWorker(request)) return route.fallback();
      asked.push(new URL(request.url()).pathname);
      return route.fulfill(answer(request.url().split(".").at(-1)!));
    });
    await tellWho(page);
    await found(page);
    await expect(founded(page)).toBeVisible({ timeout: 30_000 });

    // The list of common passwords is the page's too.
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Settings", exact: true });
    await settings.getByRole("button", { name: "Privacy and security", exact: true }).click();
    const devices = settings.getByRole("region", { name: "Privacy and security", exact: true });
    await devices.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await devices.getByLabel("PIN or password").fill("password12345");
    await devices.getByLabel("Again").fill("password12345");
    await devices.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(devices.getByRole("alert")).toContainText("most common passwords", { timeout: 30_000 });

    // A photo is cleaned in a worker that the page starts.
    await page.keyboard.press("Escape");
    await expect(settings).toHaveCount(0);
    const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64");
    await page.locator('form input[type="file"]').setInputFiles({ name: "trip.png", mimeType: "image/png", buffer: Buffer.concat([png, Buffer.from("GPS 52.3702N")]) });
    const chosen = page.getByRole("list", { name: "Files to send" });
    await expect(chosen.getByText("photo.png")).toBeVisible();
    await expect(chosen.getByRole("progressbar")).toHaveCount(0, { timeout: 30_000 });
    await expect(chosen.getByText("Hidden data can't be removed")).toHaveCount(0);

    const worker = page.workers().find((w) => /\/worker-/.test(w.url()))!;
    expect(await worker.evaluate(() => "theServers" in globalThis)).toBe(false);
    expect(asked).toEqual([]);
  });
}

test("a password is suggested and checked once what that needs loads, however often it didn't, and no account is made before", async ({ browser }) => {
  const page = await app(browser, false);
  let comes: "no" | "never" | "yes" = "no";
  const waiting: (() => Promise<void>)[] = [];
  await page.context().route(/\/assets\/(common|words)-[\w-]+\.js(\?\d+)?$/, (route) => {
    if (comes === "no") return route.abort();
    if (comes === "yes") return route.fallback();
    waiting.push(() => route.fallback());
  });
  await page.goto(claim());
  await page.getByLabel("Community name").fill("Garden club");
  await page.getByLabel("What should people call you?").fill("Ada");
  const instead = page.getByRole("button", { name: "Use a password instead" });
  if (await instead.count()) await instead.click();
  const said = page.getByRole("alert").filter({ hasText: "Part of the app didn't load. Check your connection, then try again." });
  const suggest = page.getByRole("button", { name: "Suggest a password" });
  const create = page.getByRole("button", { name: "Create community" });
  const password = page.getByLabel("Choose a password");

  await suggest.click();
  await expect(said).toHaveCount(1);
  await password.fill("correct horse battery");
  await expect(page.locator("#new-password-hint")).toContainText("then try again");
  await create.click();
  await expect(said).toHaveCount(2);
  await expect(password).toHaveValue("correct horse battery");

  // No answer at all: it says that it is at work, then that it didn't come.
  comes = "never";
  await create.click();
  await expect(page.getByRole("button", { name: "Setting things up…" })).toBeVisible();
  await expect(create).toBeEnabled({ timeout: 20_000 });
  await expect(said).toHaveCount(2);
  await expect(founded(page)).toHaveCount(0);
  await expect(password).toHaveValue("correct horse battery");

  comes = "yes";
  await Promise.all(waiting.map((goOn) => goOn()));
  await suggest.click();
  await expect(page.getByLabel("Suggested password")).toHaveValue(/^\w+( \w+){4}$/);
  await password.fill("password12345");
  await create.click();
  await expect(page.getByRole("alert")).toContainText("most common passwords");
  await password.fill("correct horse battery");
  await create.click();
  await expect(founded(page)).toBeVisible({ timeout: 30_000 });
});

test("the Android app says so where its page can't read the engine", async ({ browser }) => {
  const page = await app(browser);
  await page.context().route("**/assets/*.wasm", (route) => route.fulfill({ status: 404, body: "" }));
  await page.goto(claim());
  await expect(page.getByText("The app couldn't read all of its own files. Quit it and open it again. If that doesn't help, update it.")).toBeVisible({ timeout: 30_000 });
});

test("the Android app opens though its page couldn't read the engine at first", async ({ browser }) => {
  const page = await app(browser);
  let missing = 1;
  await page.context().route("**/assets/*.wasm", (route) => (missing-- > 0 ? route.fulfill({ status: 404, body: "" }) : route.fallback()));
  await page.goto(claim());
  await expect(page.getByLabel("Community name")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText("The app couldn't read all of its own files.")).toHaveCount(0);
  expect(missing).toBeLessThan(0);
});

test("a page whose parts went with their release, as another took its place, opens that one", async ({ browser }) => {
  const page = await app(browser, false);
  // The server of the next release has none of this one's files, and names
  // its own on its page. It is this one again, under other names.
  let next = false;
  await page.context().route("**/assets/worker-*.js", (route) => {
    if (next) return route.fallback();
    return route.fulfill({ status: 404, body: "" });
  });
  await page.context().route(`${ORIGIN}/`, (route) => {
    next = true;
    return route.fulfill({ contentType: "text/html", body: '<script type="module" src="/assets/index-next.js"></script>' });
  });
  await page.goto(claim());
  await expect(page.getByLabel("Community name")).toBeVisible({ timeout: 30_000 });
});

test("on the website the worker reads its engine itself", async ({ browser }) => {
  const page = await app(browser, false);
  const by: boolean[] = [];
  await page.context().route("**/assets/*.wasm", async (route) => {
    by.push(byWorker(route.request()));
    return route.fallback();
  });
  await tellWho(page);
  await found(page);
  await expect(founded(page)).toBeVisible({ timeout: 30_000 });
  expect(by).toEqual([true]);
});
