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
  await page.getByLabel("Server address or link").fill(` ${origin}/${DOOR}/ `);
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

test("a window opens for an account that moves, by its name and its page alone", async () => {
  await page.evaluate(() => history.replaceState(null, "", "/"));
  await app.evaluate(({ shell }) => void Object.assign(shell, { openExternal: async () => undefined }));
  const to = `http://b.localhost:${new URL(origin).port}/move`;
  const opens = (url: string, name: string) => page.evaluate(([url, name]) => window.open(url, name) !== null, [url, name]);
  expect(await opens(to, "_blank")).toBe(false);
  expect(await opens(to, "other")).toBe(false);
  expect(await opens(to.replace("/move", "/"), "move:1")).toBe(false);
  expect(await opens(`${origin}/move`, "move:1")).toBe(false);
  const opening = app.waitForEvent("window");
  expect(await opens(`${to}#!${DOOR}`, "move:2")).toBe(true);
  const moving = await opening;
  // The app's own page, which reaches the page that opened it, and has the server's door from its address alone.
  await expect(moving.getByText("Waiting for your account…")).toBeVisible();
  expect(await moving.evaluate(() => [window.opener !== null, typeof (globalThis as { mooseDesktop?: object }).mooseDesktop, typeof (globalThis as { require?: unknown }).require])).toEqual([true, "object", "undefined"]);
  // It can go nowhere else.
  await moving.evaluate(() => location.assign("http://c.localhost/invite#x")).catch(() => undefined);
  await new Promise((done) => setTimeout(done, 300));
  expect(new URL(moving.url()).pathname).toBe("/move");
  expect(asked.filter((url) => url.startsWith("/move") || url.startsWith(`/${DOOR}/move`))).toEqual([]);
  await moving.close();
});

type Bridge = { mooseDesktop: { servers: { signedIn(): void; show(to: string): void; forget(origin: string): void } } };

test("a server is kept once its page says that somebody is signed in, and taken off only on the first page", async () => {
  await page.reload();
  await new Promise((done) => setTimeout(done, 300));
  expect(saved()).toEqual([]);
  await page.evaluate(() => (globalThis as unknown as Bridge).mooseDesktop.servers.signedIn());
  await expect.poll(saved).toEqual([origin]);
  await page.evaluate((origin) => (globalThis as unknown as Bridge).mooseDesktop.servers.forget(origin), origin);
  await new Promise((done) => setTimeout(done, 300));
  expect(saved()).toEqual([origin]);

  // Back to the first page by the link in the page, with nothing filled in.
  await page.getByRole("button", { name: "Use another server" }).click();
  await expect(page.getByRole("heading", { name: "Your servers" })).toBeVisible();
  await expect(page.getByLabel("Server address or link")).toHaveValue("");
  const { host } = new URL(origin);
  await page.getByRole("button", { name: "Remove" }).click();
  await expect(page.getByText(`Take ${host} off this list?`)).toBeVisible();
  await page.getByRole("button", { name: "Keep it" }).click();
  await page.getByRole("button", { name: "Remove" }).click();
  await page.getByRole("button", { name: "Take it off" }).click();
  await expect(page.getByRole("heading", { name: "Your servers" })).toBeHidden();
  await expect.poll(saved).toEqual([]);

  // A new device's link pasted here is explained.
  const typed = page.getByLabel("Server address or link");
  await typed.fill(`${origin}/link#id.key`);
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByRole("alert")).toContainText("for a device that is already signed in");
  await expect(page.getByRole("alert")).toContainText(`type ${host} here`);

  await typed.fill(`${origin}/${DOOR}/`);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.waitForURL(`${origin}/#!${DOOR}`);
  await page.evaluate(() => (globalThis as unknown as Bridge).mooseDesktop.servers.show("chat.example"));
  await expect(page.getByLabel("Server address or link")).toHaveValue("chat.example");
  await page.getByLabel("Server address or link").fill(`${origin}/${DOOR}/`);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.waitForURL(`${origin}/#!${DOOR}`);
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
