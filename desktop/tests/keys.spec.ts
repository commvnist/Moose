// The system's key store as the app's page reaches it, in the real app:
// with none, and with a real GNOME keyring where the machine has one
// (gnome-keyring and dbus-daemon).

import { execFileSync } from "node:child_process";
import { cpSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";
import { DOMAIN_B, PORT, PORT_B } from "../playwright.config";
import { has, keyring, launch, temp } from "./keyring";

const ORIGIN = `http://localhost:${PORT}`;
const ORIGIN_B = `http://${DOMAIN_B}:${PORT_B}`;

type Answer = { kind?: string; run?: string; blob?: number[]; secret?: number[]; again?: boolean; bytes?: number; error?: string };

/// One of the bridge's calls, bytes as lists.
function call(page: Page, name: "keyStore" | "sealKey" | "openKey" | "freeSpace" | "mend", bytes?: number[]): Promise<Answer> {
  return page.evaluate(
    async ([name, bytes]) => {
      const bridge = (globalThis as unknown as { mooseDesktop: Record<string, (b?: Uint8Array) => Promise<Record<string, unknown>>> }).mooseDesktop;
      const answer = await bridge[name](bytes && new Uint8Array(bytes));
      return Object.fromEntries(Object.entries(answer).map(([k, v]) => [k, v instanceof Uint8Array ? [...v] : v])) as Answer;
    },
    [name, bytes] as const,
  );
}

const secret = Array.from({ length: 32 }, (_, i) => i * 7);

/// Opens an app page of `origin` from the setup page.
async function enter(page: Page, origin = ORIGIN) {
  await page.getByLabel("Server address or link").fill(`${origin}/invite#nothing`);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.waitForURL(`${origin}/**`);
}

test("without a keyring the page is told there is no store, and the setup page is told nothing", async () => {
  test.skip(process.platform !== "linux", "Linux's own case");
  const home = temp("none");
  const { app, page } = await launch(home);
  // The setup page has the same preload, and isn't the app's own page.
  for (const name of ["keyStore", "sealKey", "openKey", "freeSpace", "mend"] as const) expect(await call(page, name, secret)).toEqual({ error: "refused" });
  await enter(page);
  expect(await call(page, "keyStore")).toEqual({ kind: "none", run: expect.stringMatching(/^[0-9a-f-]{36}$/) });
  expect(await call(page, "sealKey", secret)).toEqual({ error: "none" });
  // The room on the disk is the system's own number, and comes alone.
  // Others may write there meanwhile: it lies between what there was before and after.
  const room = () => Number(execFileSync("df", ["--output=avail", "-B1", home], { encoding: "utf8" }).split("\n")[1]);
  await expect(async () => {
    const before = room();
    const free = await call(page, "freeSpace");
    const after = room();
    expect(Object.keys(free)).toEqual(["bytes"]);
    const slack = Math.abs(after - before) + 1e6;
    expect(free.bytes).toBeGreaterThan(Math.min(before, after) - slack);
    expect(free.bytes).toBeLessThan(Math.max(before, after) + slack);
  }).toPass({ timeout: 20_000 });
  // A frame of the page has no bridge at all.
  const framed = await page.evaluate(() => {
    const frame = document.createElement("iframe");
    document.body.append(frame);
    return typeof (frame.contentWindow as unknown as { mooseDesktop?: unknown }).mooseDesktop;
  });
  expect(framed).toBe("undefined");
  await app.close();
});

test("a keyring keeps a secret across runs, for its own origin, and a copied profile opens nothing", async () => {
  test.skip(process.platform !== "linux" || !has("gnome-keyring-daemon") || !has("dbus-daemon"), "needs gnome-keyring and dbus-daemon");
  const home = temp("home");
  const login = await keyring(temp("keys"));
  const other = await keyring(temp("other"));
  try {
    let { app, page } = await launch(home, login.env);
    await enter(page, ORIGIN_B);
    const foreign = (await call(page, "sealKey", secret)).blob!;
    const first = await call(page, "keyStore");
    expect(first.kind).toBe("keyring");
    await app.evaluate(({ BrowserWindow }, url) => BrowserWindow.getAllWindows()[0].loadURL(url), `${ORIGIN_B}/`);
    // The same run after a reload, and after the window was put away.
    await page.reload();
    expect((await call(page, "keyStore")).run).toBe(first.run);
    await app.evaluate(({ BrowserWindow, Menu }) => {
      const file = Menu.getApplicationMenu()!.items.find((i) => i.label === "File")!;
      file.submenu!.items.find((i) => i.label === "Keep Running in the Tray When Closed")!.click();
      BrowserWindow.getAllWindows()[0].close();
    });
    await expect.poll(() => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0]?.isVisible())).toBe(false);
    await app.evaluate(({ app }) => app.emit("second-instance", {}, []));
    await expect.poll(() => app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0]?.isVisible())).toBe(true);
    expect((await call(page, "keyStore")).run).toBe(first.run);
    await app.close();

    ({ app, page } = await launch(home, login.env));
    if (page.url().startsWith("moose-app:")) await enter(page);
    else await app.evaluate(({ BrowserWindow }, url) => BrowserWindow.getAllWindows()[0].loadURL(url), `${ORIGIN}/invite#nothing`);
    await page.waitForURL(`${ORIGIN}/**`);
    const second = await call(page, "keyStore");
    expect(second.kind).toBe("keyring");
    expect(second.run).not.toBe(first.run);
    expect(await call(page, "openKey", foreign)).toEqual({ error: "refused" });
    const blob = (await call(page, "sealKey", secret)).blob!;
    expect(Buffer.from(blob).includes(Buffer.from(secret).toString("base64"))).toBe(false);
    await app.close();

    const open = async (from: string, env: Record<string, string>, basic = false) => {
      const { app, page } = await launch(from, env, basic);
      if (page.url().startsWith("moose-app:")) await enter(page);
      const answer = await call(page, "openKey", blob);
      await app.close();
      return answer;
    };
    const copy = temp("copy");
    cpSync(home, copy, { recursive: true });
    expect(await open(home, login.env)).toEqual({ secret, again: false });
    // Beside another keyring, and with none: the first can't open it, the
    // second only not now.
    expect(await open(copy, other.env)).toEqual({ error: "lost" });
    expect(await open(home, {})).toEqual({ error: "none" });
    expect(await open(home, login.env, true)).toEqual({ error: "none" });
    expect(await open(home, login.env)).toEqual({ secret, again: false });
  } finally {
    login.stop();
    other.stop();
  }
});

test("a locked keyring neither keeps the app from opening nor loses what it holds", async () => {
  test.skip(process.platform !== "linux" || !has("gnome-keyring-daemon") || !has("dbus-daemon"), "needs gnome-keyring and dbus-daemon");
  const home = temp("home");
  const data = temp("keys");
  const as = async <T>(unlocked: boolean, act: (page: Page) => Promise<T>) => {
    const login = await keyring(data, unlocked);
    try {
      const { app, page } = await launch(home, login.env);
      if (page.url().startsWith("moose-app:")) await enter(page);
      const answer = await act(page);
      await app.close();
      return answer;
    } finally {
      login.stop();
    }
  };
  const blob = (await as(true, (page) => call(page, "sealKey", secret))).blob!;
  // The system asks the person for its password, here nobody: the page waits,
  // and says so (web/src/system.ts). An answer of "lost" would have it take the key for gone.
  const soon = (page: Page, asked: Promise<Answer>) => Promise.race([asked.catch(() => null), page.waitForTimeout(3_000).then(() => "waits")]);
  expect(await as(false, async (page) => [await soon(page, call(page, "openKey", blob)), await page.evaluate(() => document.readyState)])).toEqual(["waits", "complete"]);
  expect(await as(true, (page) => call(page, "openKey", blob))).toEqual({ secret, again: false });
});
