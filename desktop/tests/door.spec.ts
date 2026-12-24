// Links of a private server in the real app: the page opens at its own
// address, from the app's files, and no request it makes to get there holds
// the door.

import { mkdtempSync, readFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { _electron as electron, expect, test, type ElectronApplication, type Page } from "@playwright/test";

const DOOR = "0123456789abcdef0123456789abcdef";
const profile = mkdtempSync(path.join(tmpdir(), "moose-door-"));
const asked: string[] = [];
const server = http.createServer((request, response) => {
  asked.push(request.url ?? "");
  response.writeHead(404).end();
});
let origin: string;
let app: ElectronApplication;
let page: Page;
let said = "";

test.beforeAll(async () => {
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  origin = `http://localhost:${(server.address() as { port: number }).port}`;
  app = await electron.launch({
    args: ["."],
    cwd: path.resolve(import.meta.dirname, ".."),
    env: { ...process.env, XDG_CONFIG_HOME: profile } as Record<string, string>,
  });
  app.process().stderr?.on("data", (text) => (said += text));
  page = await app.firstWindow();
});

test.afterAll(async () => {
  await app?.close();
  server.close();
});

const saved = () => {
  try {
    return JSON.parse(readFileSync(path.join(profile, "Moose", "state.json"), "utf8")).servers as string[];
  } catch {
    return [];
  }
};

test("the setup page isn't told how long the computer wasn't used", async () => {
  await new Promise((done) => setTimeout(done, 1500));
  expect(await page.evaluate(() => (globalThis as unknown as { mooseDesktop: { systemIdle(): Promise<number | null> } }).mooseDesktop.systemIdle())).toBeNull();
});

test("a server's link with its door opens the page at its own address", async () => {
  await page.getByLabel("Invite, server or setup link").fill(` ${origin}/${DOOR}/ `);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.waitForURL(`${origin}/#!${DOOR}`);
  await expect(page).toHaveTitle(/Moose/);
  expect(asked.filter((url) => url.includes(DOOR))).toEqual([]);
  // The app itself, and not what the server answers.
  expect(await page.evaluate(() => typeof (globalThis as { mooseDesktop?: object }).mooseDesktop)).toBe("object");
});

test("a link with a door in the page opens in the app, at the page's own address", async () => {
  await page.evaluate((href) => {
    document.body.append(Object.assign(document.createElement("a"), { href, id: "way", textContent: "come in" }));
    document.getElementById("way")!.click();
  }, `${origin}/${DOOR}/invite#AbC`);
  await page.waitForURL(`${origin}/invite#AbC!${DOOR}`);
  expect(asked.filter((url) => url.includes(DOOR))).toEqual([]);
});

test("the way from a private server's invite to one's own server keeps the other's door, and tells it to nobody", async () => {
  const way = `${origin}/join?server=friend.example#AbC!${DOOR}`;
  await page.evaluate((href) => location.assign(href), way);
  await page.waitForURL((url) => url.pathname === "/join");
  expect(await page.evaluate(() => typeof (globalThis as { mooseDesktop?: object }).mooseDesktop)).toBe("object");
  expect(page.url()).toBe(way);
  expect(asked.filter((url) => url.includes(DOOR))).toEqual([]);
  await page.evaluate((href) => location.assign(href), `${origin}/${DOOR}/invite#AbC`);
  await page.waitForURL(`${origin}/invite#AbC!${DOOR}`);
});

test("a server is kept once the page has put the door away, and not before", async () => {
  await page.evaluate((door) => history.replaceState(null, "", `/#!${door}`), DOOR);
  await page.evaluate(() => history.replaceState(null, "", "/invite#x"));
  await new Promise((done) => setTimeout(done, 300));
  expect(saved()).toEqual([]);
  await page.evaluate(() => history.replaceState(null, "", "/"));
  await expect.poll(saved).toEqual([origin]);
});

test("a page that can't be opened is told of without its link", async () => {
  await app.evaluate(({ BrowserWindow, protocol }) => {
    protocol.unhandle("http");
    BrowserWindow.getAllWindows()[0]!.webContents.session.setProxy({ proxyRules: "http=127.0.0.1:1", proxyBypassRules: "<-loopback>" });
  });
  await page.evaluate((href) => location.assign(href), `${origin}/${DOOR}/claim#tok`).catch(() => {});
  await expect.poll(() => said).toContain(`couldn't open a page of ${new URL(origin).host}`);
  expect(said).not.toContain(DOOR);
});
