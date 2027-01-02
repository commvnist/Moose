// The app as a login with a keyring of its own runs it, for the tests that
// need the system's real key store (gnome-keyring and dbus-daemon).

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { _electron as electron, expect, type ElectronApplication, type Page } from "@playwright/test";

export const temp = (name: string) => mkdtempSync(path.join(tmpdir(), `moose-${name}-`));

/// The app with the keyring of `env`, or as with --password-store=basic,
/// which Playwright adds and real-store.cjs takes away.
export async function launch(home: string, env: Record<string, string> = {}, basic = false): Promise<{ app: ElectronApplication; page: Page }> {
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

/// A login's own message bus with a keyring on it, its keys in `data`: unlocked,
/// or as after a login without a password.
export async function keyring(data: string, unlocked = true) {
  const env = { ...process.env, XDG_DATA_HOME: data, XDG_RUNTIME_DIR: temp("run") } as Record<string, string>;
  const running: ChildProcess[] = [];
  const bus = spawn("dbus-daemon", ["--session", "--nofork", "--print-address=1"], { env, stdio: ["ignore", "pipe", "ignore"] });
  running.push(bus);
  const address = await new Promise<string>((done, failed) => {
    bus.once("error", failed);
    bus.stdout!.once("data", (text) => done(String(text).trim()));
  });
  env.DBUS_SESSION_BUS_ADDRESS = address;
  const daemon = spawn("gnome-keyring-daemon", ["--foreground", ...(unlocked ? ["--unlock"] : []), "--components=secrets"], { env, stdio: ["pipe", "ignore", "ignore"] });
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

export const has = (program: string) => {
  try {
    execFileSync("which", [program]);
    return true;
  } catch {
    return false;
  }
};

/// The account code, as the settings of `page`'s app show it; closed again.
export async function accountCode(page: Page): Promise<string> {
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  if (!(await settings.isVisible())) await page.getByRole("button", { name: "Settings", exact: true }).click();
  await settings.getByRole("button", { name: "Privacy and security", exact: true }).click();
  await settings.getByRole("button", { name: "Show account code" }).click();
  const code = await settings.locator("code.account-code").innerText({ timeout: 30_000 });
  await settings.getByRole("button", { name: "Close" }).click();
  await expect(settings).toHaveCount(0);
  return code;
}
