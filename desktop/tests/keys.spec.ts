// The system's key store as the app's page reaches it, in the real app:
// with none, and with a real GNOME keyring where the machine has one
// (gnome-keyring and dbus-daemon).

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { cpSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { _electron as electron, expect, test, type ElectronApplication, type Page } from "@playwright/test";
import { DOMAIN_B, PORT, PORT_B } from "../playwright.config";

const ORIGIN = `http://localhost:${PORT}`;
const ORIGIN_B = `http://${DOMAIN_B}:${PORT_B}`;

type Answer = { kind?: string; run?: string; blob?: number[]; secret?: number[]; again?: boolean; bytes?: number; error?: string };

/// One of the bridge's calls, bytes as lists.
function call(page: Page, name: "keyStore" | "sealKey" | "openKey" | "freeSpace", bytes?: number[]): Promise<Answer> {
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
const temp = (name: string) => mkdtempSync(path.join(tmpdir(), `moose-${name}-`));

/// The app with the keyring of `env`, or as with --password-store=basic,
/// which Playwright adds and real-store.cjs takes away.
async function launch(home: string, env: Record<string, string> = {}, basic = false): Promise<{ app: ElectronApplication; page: Page }> {
  const { DBUS_SESSION_BUS_ADDRESS: _bus, ...rest } = process.env as Record<string, string>;
  const app = await electron.launch({
    args: basic ? ["."] : ["-r", "./tests/real-store.cjs", "."],
    cwd: path.resolve(import.meta.dirname, ".."),
    env: { ...rest, XDG_CONFIG_HOME: home, ...env },
  });
  const page = await app.firstWindow();
  await page.waitForURL((url) => url.protocol !== "about:", { waitUntil: "domcontentloaded" });
  return { app, page };
}

/// Opens an app page of `origin` from the setup page.
async function enter(page: Page, origin = ORIGIN) {
  await page.getByLabel("Invite, server or setup link").fill(`${origin}/invite#nothing`);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.waitForURL(`${origin}/**`);
}

/// A login's own message bus with a keyring on it, unlocked, its keys in `data`.
async function keyring(data: string) {
  const env = { ...process.env, XDG_DATA_HOME: data, XDG_RUNTIME_DIR: temp("run") } as Record<string, string>;
  const running: ChildProcess[] = [];
  const bus = spawn("dbus-daemon", ["--session", "--nofork", "--print-address=1"], { env, stdio: ["ignore", "pipe", "ignore"] });
  running.push(bus);
  const address = await new Promise<string>((done, failed) => {
    bus.once("error", failed);
    bus.stdout!.once("data", (text) => done(String(text).trim()));
  });
  env.DBUS_SESSION_BUS_ADDRESS = address;
  const daemon = spawn("gnome-keyring-daemon", ["--foreground", "--unlock", "--components=secrets"], { env, stdio: ["pipe", "ignore", "ignore"] });
  running.push(daemon);
  daemon.stdin!.end("a password of this test");
  await expect
    .poll(() => {
      const said = execFileSync("dbus-send", ["--session", "--print-reply", "--dest=org.freedesktop.DBus", "/", "org.freedesktop.DBus.ListNames"], { env });
      return String(said).includes("org.freedesktop.secrets");
    })
    .toBe(true);
  return { env: { DBUS_SESSION_BUS_ADDRESS: address, XDG_RUNTIME_DIR: env.XDG_RUNTIME_DIR }, stop: () => running.reverse().forEach((p) => p.kill()) };
}

const has = (program: string) => {
  try {
    execFileSync("which", [program]);
    return true;
  } catch {
    return false;
  }
};

test("without a keyring the page is told there is no store, and the setup page is told nothing", async () => {
  test.skip(process.platform !== "linux", "Linux's own case");
  const home = temp("none");
  const { app, page } = await launch(home);
  // The setup page has the same preload, and isn't the app's own page.
  for (const name of ["keyStore", "sealKey", "openKey", "freeSpace"] as const) expect(await call(page, name, secret)).toEqual({ error: "refused" });
  await enter(page);
  expect(await call(page, "keyStore")).toEqual({ kind: "none", run: expect.stringMatching(/^[0-9a-f-]{36}$/) });
  expect(await call(page, "sealKey", secret)).toEqual({ error: "none" });
  // The room on the disk is the system's own number, and comes alone.
  const free = await call(page, "freeSpace");
  expect(Object.keys(free)).toEqual(["bytes"]);
  const [, avail] = execFileSync("df", ["--output=avail", "-B1", home], { encoding: "utf8" }).split("\n");
  expect(Math.abs(free.bytes! - Number(avail))).toBeLessThan(200e6);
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
