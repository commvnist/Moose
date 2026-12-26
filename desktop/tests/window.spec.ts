// The app's window itself: where it opens, and what the person does and sees
// around the page.

import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { _electron as electron, expect, test, type ElectronApplication, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";

const SERVER = `http://localhost:${PORT + 4}`;
let server: Server;

test.beforeAll(async () => {
  // The app's own pages come from its files; this one only has to be there.
  server = createServer((_request, response) => response.writeHead(404).end());
  await new Promise<void>((done) => server.listen(PORT + 4, done));
});
test.afterAll(() => void server.close());

/// A settings folder with `state` in it, as an earlier run left it.
function home(state: object = {}) {
  const dir = mkdtempSync(path.join(tmpdir(), "moose-window-"));
  mkdirSync(path.join(dir, "Moose"));
  writeFileSync(path.join(dir, "Moose", "state.json"), JSON.stringify({ servers: [SERVER], ...state }));
  return dir;
}

async function launch(dir: string, args: string[] = []): Promise<{ app: ElectronApplication; page: Page }> {
  const app = await electron.launch({ args: [...args, "."], cwd: path.resolve(import.meta.dirname, ".."), env: { ...process.env, XDG_CONFIG_HOME: dir } });
  const page = await app.firstWindow();
  await page.waitForURL((url) => url.protocol !== "about:", { waitUntil: "domcontentloaded" });
  return { app, page };
}

const seen = (app: ElectronApplication) => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isVisible());

test("the window opens where it was, and as large", async () => {
  const dir = home();
  const first = await launch(dir);
  await expect.poll(() => seen(first.app)).toBe(true);
  const box = { x: 60, y: 40, width: 700, height: 600 };
  await first.app.evaluate(({ BrowserWindow }, to) => BrowserWindow.getAllWindows()[0].setBounds(to), box);
  await first.page.waitForTimeout(1000);
  await first.app.close();

  const again = await launch(dir);
  expect(await again.app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].getBounds())).toEqual(box);
  await again.app.close();
});

test("a page that asks for the front, as when a notification is clicked, comes back from the tray", async () => {
  const { app, page } = await launch(home({ closeToTray: true }));
  await expect.poll(() => seen(app)).toBe(true);
  await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].close());
  expect(await seen(app)).toBe(false);
  await page.evaluate(() => window.focus());
  await expect.poll(() => seen(app)).toBe(true);
  await app.close();
});
