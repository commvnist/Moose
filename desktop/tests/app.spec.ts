// The desktop app from its first start to people chatting, driven as
// people use it, against a real server.

import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { _electron as electron, expect, test, type ElectronApplication, type Page } from "@playwright/test";
import { DOMAIN_B, PORT, PORT_B } from "../playwright.config";
import { accountCode } from "./keyring";

const ORIGIN = `http://localhost:${PORT}`;
const ORIGIN_B = `http://${DOMAIN_B}:${PORT_B}`;
const DB = process.env.E2E_DB ?? "moose_desktop";
/// The entry script of the app's own build; the server's website build has another.
const PACKAGED_ENTRY = readFileSync(path.resolve(import.meta.dirname, "../web/index.html"), "utf8").match(
  /<script type="module"[^>]* src="([^"]+)"/,
)![1];

/// The entry script the page runs.
function entry(page: Page) {
  return page.locator('script[type="module"]').getAttribute("src");
}

/// The app as one person's computer runs it: its own settings folder,
/// kept across restarts.
async function launch(home: string): Promise<{ app: ElectronApplication; page: Page }> {
  const app = await electron.launch({
    // Stand-in microphone and camera, for the call check.
    args: [".", "--use-fake-device-for-media-stream"],
    cwd: path.resolve(import.meta.dirname, ".."),
    env: { ...process.env, XDG_CONFIG_HOME: home },
  });
  // The main process is evaluated in only once the app has served its
  // first page. An evaluation runs wherever the main process has got to
  // (the inspector interrupts it), and Playwright's first one reads the
  // global `performance`: read while Node is still loading perf_hooks for
  // the app's first request, that global stays undefined for good and the
  // app can serve no page.
  const page = await app.firstWindow();
  await page.waitForURL((url) => url.protocol !== "about:", { waitUntil: "domcontentloaded" });
  // Links the app opens in the browser are recorded instead.
  await app.evaluate(({ shell }) => {
    const opened: string[] = [];
    Object.assign(globalThis, { opened });
    shell.openExternal = async (url: string) => void opened.push(url);
  });
  return { app, page };
}

function opened(app: ElectronApplication): Promise<string[]> {
  return app.evaluate(() => (globalThis as unknown as { opened: string[] }).opened);
}

/// The setup link of the server at `origin`, named `domain`, on `db`.
function setupLink(db = DB, domain = "localhost", origin = ORIGIN): string {
  const out = execFileSync("../target/debug/moosed", ["claim-link"], {
    env: {
      ...process.env,
      MOOSE_DATABASE_URL: `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${db}`,
      MOOSE_DOMAIN: domain,
    },
  }).toString();
  const token = out.match(/claim#(\S+)/)?.[1];
  if (!token) throw new Error(`no setup link in: ${out}`);
  return `${origin}/claim#${token}`;
}

/// Clicks File › `label`, as the person would.
async function fileMenu(app: ElectronApplication, label: string) {
  const found = await app.evaluate(({ Menu }, label) => {
    const item = Menu.getApplicationMenu()
      ?.items.find((i) => i.label === "File")
      ?.submenu?.items.find((i) => i.label === label);
    item?.click();
    return Boolean(item);
  }, label);
  expect(found, `File › ${label}`).toBe(true);
}

function log(page: Page) {
  return page.getByRole("log", { name: "Messages in general" });
}

async function send(page: Page, text: string) {
  const box = page.getByRole("textbox", { name: "Message #general" });
  await box.fill(text);
  await box.press("Enter");
}

test.describe.serial("the desktop app", () => {
  const ownerHome = mkdtempSync(path.join(tmpdir(), "moose-owner-"));
  let owner: { app: ElectronApplication; page: Page };
  let erin: { app: ElectronApplication; page: Page };
  let invite: string;
  /// To the community of the second server.
  let inviteB: string;
  /// The name Erin signs in with.
  let erinsName: string;

  test.afterAll(async () => {
    await owner?.app.close();
    await erin?.app.close();
  });

  test("first start asks for a link and founds the community from the setup link, with a password", async () => {
    owner = await launch(ownerHome);
    const { page } = owner;
    await expect(page.getByRole("heading", { name: "Welcome to Moose" })).toBeVisible();
    // Closing keeps the app in the tray on Windows from the start; on Linux
    // only once the person turns it on, as some desktops show no tray.
    const keptInTray = await owner.app.evaluate(
      ({ Menu }) =>
        Menu.getApplicationMenu()
          ?.items.find((i) => i.label === "File")
          ?.submenu?.items.find((i) => i.label === "Keep Running in the Tray When Closed")?.checked,
    );
    expect(keptInTray).toBe(process.platform === "darwin" ? undefined : process.platform === "win32");
    const typed = page.getByLabel("Server address or link");
    await typed.fill("not a server");
    await page.getByRole("button", { name: "Continue" }).click();
    await expect(page.getByRole("alert")).toContainText("isn't a server's address or a link from one");
    await typed.fill("203.0.113.7");
    await page.getByRole("button", { name: "Continue" }).click();
    await expect(page.getByRole("alert")).toContainText("can't be opened by an IP address");
    await typed.fill("http://localhost:9");
    await page.getByRole("button", { name: "Continue" }).click();
    await expect(page.getByRole("alert")).toContainText("No Moose server answers at localhost:9");
    await expect(page.getByRole("alert")).not.toContainText("e-mail");
    await page.getByLabel("Server address or link").fill("ada@mail.localhost:9");
    await page.getByRole("button", { name: "Continue" }).click();
    await expect(page.getByRole("alert")).toContainText("An e-mail address doesn't lead to a server");

    await page.getByLabel("Server address or link").fill(setupLink());
    await page.getByRole("button", { name: "Continue" }).click();
    await page.getByLabel("Community name").fill("Book club");
    await page.getByLabel("What should people call you?").fill("Ada");
    // The app's own build asks for a password straight away: these pages
    // came from the app's files, not the server's.
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    expect(page.url()).toBe(`${ORIGIN}/`);

    await page.getByRole("button", { name: "Invite people" }).click();
    invite = await page.getByLabel("Community invite link").inputValue();
    expect(invite).toMatch(new RegExp(`^${ORIGIN}/invite#`));
    await page.getByRole("button", { name: "Close" }).click();
    await send(page, "the club starts here");
    await expect(log(page).getByText("the club starts here")).toBeVisible({ timeout: 30_000 });
  });

  test("the page has no reach into the computer and runs under the app's policy", async () => {
    const { page } = owner;
    expect(await page.evaluate(() => [typeof (globalThis as { require?: unknown }).require, typeof (globalThis as { process?: unknown }).process])).toEqual([
      "undefined",
      "undefined",
    ]);
    const policy = await page.evaluate(() => fetch("/").then((r) => r.headers.get("content-security-policy")));
    expect(policy).toContain("script-src 'self' 'wasm-unsafe-eval'");
    expect(policy).toContain("frame-ancestors 'none'");
  });

  test("calls get the microphone and camera on the app's page", async () => {
    const { page } = owner;
    const kinds = await page.evaluate(async () => {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true, video: true });
      const kinds = stream.getTracks().map((track) => track.kind).sort();
      for (const track of stream.getTracks()) track.stop();
      return kinds;
    });
    expect(kinds).toEqual(["audio", "video"]);
  });

  test("sharing a screen in a call asks in the app's picker, and shares nothing when the person cancels", async () => {
    const { app, page } = owner;
    const shared = page.evaluate(() =>
      navigator.mediaDevices.getDisplayMedia({ video: true, audio: true }).then(
        () => "shared",
        (e: Error) => e.name,
      ),
    );
    const picker = await app.waitForEvent("window");
    await expect(picker.getByRole("heading", { name: "Share your screen" })).toBeVisible();
    // A virtual display offers no screen to capture, so picking one can't
    // be played here.
    // The picker closes as the click lands, which can end the click's own
    // bookkeeping; its closing is what counts.
    const closed = picker.waitForEvent("close");
    await picker
      .getByRole("button", { name: "Cancel" })
      .click()
      .catch(() => undefined);
    await closed;
    // As the website's picker closed: the app shows no error for it.
    expect(await shared).toBe("AbortError");
  });

  test("the app's page sets and clears a mute key, and a key that types is refused", async () => {
    const { page } = owner;
    const set = (key: string | null) =>
      page.evaluate((key) => (globalThis as unknown as { mooseDesktop: { setMuteKey(k: string | null): Promise<boolean> } }).mooseDesktop.setMuteKey(key), key);
    expect(await set("KeyM")).toBe(false);
    expect(await set("Ctrl+Shift+KeyM")).toBe(true);
    expect(await set(null)).toBe(true);
  });

  test("web links open in the browser and the app stays put", async () => {
    const { app, page } = owner;
    await page.evaluate(() => window.open("https://news.example/story"));
    await page.evaluate(() => location.assign("https://news.example/"));
    await expect.poll(() => opened(app)).toEqual(["https://news.example/story", "https://news.example/"]);
    expect(await page.evaluate(() => location.href)).toBe(`${ORIGIN}/`);
    // Playwright keeps waiting on the navigation the app refused; a reload
    // settles it, and shows the app still signed in.
    await page.reload();
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
  });

  test("a second person joins from the invite link and they chat", async () => {
    erin = await launch(mkdtempSync(path.join(tmpdir(), "moose-erin-")));
    const { page } = erin;
    await page.getByLabel("Server address or link").fill(invite);
    await page.getByRole("button", { name: "Continue" }).click();
    await page.getByLabel("What should people call you?").fill("Erin");
    await page.getByLabel("Choose a password").fill("battery staple horse");
    const name = page.getByLabel("You'll sign in as");
    await expect(name).toHaveValue(/^erin/);
    erinsName = await name.inputValue();
    await page.getByRole("button", { name: "Join Book club" }).click();
    await send(page, "hello from the desktop");
    await expect(log(owner.page).getByText("hello from the desktop")).toBeVisible({ timeout: 60_000 });
    await expect(log(page).getByText("the club starts here")).toBeVisible({ timeout: 60_000 });
  });

  test("someone with an account signs in on another device by their server's name", async () => {
    const code = await accountCode(erin.page);
    const { app, page } = await launch(mkdtempSync(path.join(tmpdir(), "moose-second-")));
    try {
      await page.getByLabel("Server address or link").fill(ORIGIN_B);
      await page.getByRole("button", { name: "Continue" }).click();
      // The wrong one: nobody signed in there, so it isn't on the list.
      await page.getByRole("button", { name: "Use another server" }).click();
      await expect(page.getByRole("heading", { name: "Your servers" })).toBeHidden();
      await page.getByLabel("Server address or link").fill(ORIGIN);
      await page.getByRole("button", { name: "Continue" }).click();
      await page.getByLabel("Your name here").fill(erinsName);
      await page.getByLabel("Password", { exact: true }).fill("battery staple horse");
      await page.getByLabel("Account code", { exact: true }).fill(code);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      await expect(page.getByRole("button", { name: /^Book club/ })).toBeVisible({ timeout: 60_000 });
      expect(await entry(page)).toBe(PACKAGED_ENTRY);
    } finally {
      await app.close();
    }
  });

  test("the page learns for how long the computer wasn't used", async () => {
    const idle = () => owner.page.evaluate(() => (globalThis as unknown as { mooseDesktop: { systemIdle(): Promise<number | null> } }).mooseDesktop.systemIdle());
    // Nobody types at the test's display, so its count goes up.
    await expect.poll(idle, { timeout: 10_000 }).toBeGreaterThan(0);
    const before = (await idle())!;
    await expect.poll(idle, { timeout: 10_000 }).toBeGreaterThan(before);
  });

  test("a mention that arrives while the app isn't looked at is counted on its icon until read", async () => {
    // Not looked at, as when its window is behind another.
    await erin.page.evaluate(() => {
      document.hasFocus = () => false;
      window.dispatchEvent(new Event("blur"));
    });
    const box = owner.page.getByRole("textbox", { name: "Message #general" });
    await box.pressSequentially("@er");
    await box.press("Enter");
    await box.pressSequentially("chapter two is up");
    await box.press("Enter");
    const badge = () => erin.app.evaluate(({ app }) => app.getBadgeCount());
    await expect.poll(badge, { timeout: 30_000 }).toBe(1);
    // Looked at again: read, and the count goes.
    await erin.page.evaluate(() => {
      document.hasFocus = () => true;
      window.dispatchEvent(new Event("focus"));
    });
    await expect.poll(badge, { timeout: 30_000 }).toBe(0);
  });

  test("a file sent in a message is saved where the person picks in the save dialog", async () => {
    const bytes = Buffer.alloc(150_000);
    for (let i = 0; i < bytes.length; i++) bytes[i] = (i * 13 + (i >> 9)) & 0xff;
    await owner.page.locator('input[type="file"]').setInputFiles({ name: "minutes.pdf", mimeType: "application/pdf", buffer: bytes });
    const chips = owner.page.getByRole("list", { name: "Files to send" });
    await expect(chips.getByRole("listitem")).toHaveCount(1);
    await expect(chips.getByRole("progressbar")).toHaveCount(0, { timeout: 30_000 });
    await send(owner.page, "minutes attached");

    const target = path.join(mkdtempSync(path.join(tmpdir(), "moose-save-")), "picked.pdf");
    // The person picks a place in the system's dialog, which says what it offers.
    await erin.app.evaluate(({ session }, picked) => {
      const offered: string[] = [];
      Object.assign(globalThis, { offered });
      session.defaultSession.on("will-download", (_event, item) => {
        offered.push(item.getSaveDialogOptions().defaultPath ?? "");
        item.setSavePath(picked);
      });
    }, target);
    const card = log(erin.page).locator(".attachment.file", { hasText: "minutes.pdf" });
    await card.getByRole("button", { name: "Download" }).click({ timeout: 30_000 });
    await expect.poll(() => existsSync(target) && readFileSync(target).equals(bytes), { timeout: 30_000 }).toBe(true);
    const offered = await erin.app.evaluate(() => (globalThis as unknown as { offered: string[] }).offered);
    expect(offered).toHaveLength(1);
    expect(path.basename(offered[0])).toBe("minutes.pdf");
  });

  test("a link written in the app is previewed by the writer's device, and readers fetch nothing", async () => {
    // The page reaches the computer only through the preload's bridge
    // (the mute key, previews, the unread count on the app's icon, how long
    // the computer wasn't used, the system's key store, whether a restart would lose nothing, and the way to the servers), whose preview call refuses links on this machine.
    expect(await owner.page.evaluate(() => Object.keys((globalThis as { mooseDesktop?: object }).mooseDesktop ?? {}))).toEqual([
      "setMuteKey",
      "onMuteKey",
      "preview",
      "setBadge",
      "systemIdle",
      "keyStore",
      "sealKey",
      "openKey",
      "freeSpace",
      "mend",
      "restartable",
      "servers",
    ]);
    const local = await owner.page.evaluate(() =>
      (globalThis as unknown as { mooseDesktop: { preview(url: string): Promise<unknown> } }).mooseDesktop.preview(location.href),
    );
    expect(local).toBeNull();
    // The site, stood in for in the main process's own HTTPS requests: the
    // address is public, so no name lookup happens.
    const standIn = (_electron: unknown, answer: string | null) => {
      const fetched: string[] = [];
      Object.assign(globalThis, { fetched });
      const https = process.getBuiltinModule("node:https");
      const { PassThrough } = process.getBuiltinModule("node:stream");
      https.request = ((url: URL, _options: unknown, respond: (r: unknown) => void) => {
        fetched.push(String(url));
        const response = Object.assign(new PassThrough(), {
          statusCode: answer === null ? 500 : 200,
          headers: { "content-type": "text/html; charset=utf-8" },
        });
        const request = {
          on: () => request,
          end: () => setTimeout(() => (respond(response), response.end(answer ?? ""))),
        };
        return request;
      }) as unknown as typeof https.request;
    };
    await owner.app.evaluate(
      standIn,
      '<html><head><meta property="og:title" content="Chapter one notes"><meta property="og:site_name" content="Club wiki"></head></html>',
    );
    await erin.app.evaluate(standIn, null);
    const box = owner.page.getByRole("textbox", { name: "Message #general" });
    const fetched = () => owner.app.evaluate(() => (globalThis as unknown as { fetched: string[] }).fetched);
    // Off until it is turned on.
    await box.fill("see https://93.184.215.14/early");
    await owner.page.waitForTimeout(1500);
    expect(await fetched()).toEqual([]);
    await box.fill("");
    await owner.page.getByRole("button", { name: "Settings", exact: true }).click();
    const settings = owner.page.getByRole("dialog", { name: "Settings", exact: true });
    await settings.getByRole("button", { name: "Privacy and security", exact: true }).click();
    await settings.getByRole("checkbox", { name: /^Link previews/ }).check();
    await settings.getByRole("button", { name: "Close" }).click();
    await box.fill("notes at https://93.184.215.14/notes");
    await expect.poll(fetched).toEqual([
      "https://93.184.215.14/notes",
    ]);
    // Sent once the preview is in.
    await expect(owner.page.getByLabel("Link previews to send")).toContainText("Chapter one notes");
    await box.press("Enter");
    const card = log(erin.page).locator(".link-preview", { hasText: "Chapter one notes" });
    await expect(card).toBeVisible({ timeout: 30_000 });
    // The site the link opens, not the name the page gives itself.
    await expect(card).toContainText("93.184.215.14");
    await expect(card).not.toContainText("Club wiki");
    expect(await erin.app.evaluate(() => (globalThis as unknown as { fetched: string[] }).fetched)).toEqual([]);
  });

  test("after a restart the app opens straight into the community", async () => {
    await owner.app.close();
    owner = await launch(ownerHome);
    await expect(owner.page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(log(owner.page).getByText("hello from the desktop")).toBeVisible({ timeout: 30_000 });
    expect(await entry(owner.page)).toBe(PACKAGED_ENTRY);
  });

  test("an account on a second server leaves the first one a menu item away", async () => {
    const { app, page } = owner;
    await fileMenu(app, "Open a Server or Link…");
    await page.getByLabel("Server address or link").fill(setupLink(`${DB}_b`, DOMAIN_B, ORIGIN_B));
    await page.getByRole("button", { name: "Continue" }).click();
    await page.getByLabel("Community name").fill("Chess club");
    await page.getByLabel("What should people call you?").fill("Ada");
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Chess club" })).toBeVisible({ timeout: 30_000 });
    await page.getByRole("button", { name: "Invite people" }).click();
    inviteB = await page.getByLabel("Community invite link").inputValue();
    await page.getByRole("button", { name: "Close" }).click();

    await app.close();
    owner = await launch(ownerHome);
    await expect(owner.page.getByRole("heading", { name: "Chess club" })).toBeVisible({ timeout: 30_000 });
    await fileMenu(owner.app, `Open localhost:${PORT}`);
    await expect(owner.page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(log(owner.page).getByText("hello from the desktop")).toBeVisible({ timeout: 30_000 });
    expect(await entry(owner.page)).toBe(PACKAGED_ENTRY);
  });

  test("each server's page lists the other one, says what is unread there, and opens it", async () => {
    const { page } = owner;
    const rail = page.getByRole("navigation", { name: "Servers" });
    const other = (name: string) => rail.getByRole("button", { name: new RegExp(`^${name}, another server`) });
    const erins = erin.page.getByRole("textbox", { name: "Message #general" });
    await expect(other("Chess club")).toBeVisible();
    // Said while the page isn't looked at, and so unread as it is left.
    await page.evaluate(() => {
      document.hasFocus = () => false;
      window.dispatchEvent(new Event("blur"));
    });
    await erins.pressSequentially("@ad");
    await erins.press("Enter");
    await erins.pressSequentially("are you there?");
    await erins.press("Enter");
    await expect.poll(() => owner.app.evaluate(({ app }) => app.getBadgeCount()), { timeout: 30_000 }).toBe(1);
    await fileMenu(owner.app, `Open ${new URL(ORIGIN_B).host}`);
    await expect(page.getByRole("heading", { name: "Chess club" })).toBeVisible({ timeout: 30_000 });
    await expect(rail.getByRole("button", { name: "Book club, another server, news" })).toBeVisible();
    await expect(other("Chess club")).toHaveCount(0);
    await other("Book club").click();
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    expect(new URL(page.url()).origin).toBe(ORIGIN);
    expect(await entry(page)).toBe(PACKAGED_ENTRY);
  });

  test("an invite to another server opens that server's page, with the name filled in and the account here as it was", async () => {
    const { page } = erin;
    const rail = page.getByRole("navigation", { name: "Servers" });
    await rail.getByRole("button", { name: "Add a server" }).click();
    await page.getByLabel("Invite link").fill(inviteB);
    await page.getByRole("button", { name: "Continue" }).click();
    await page.getByRole("button", { name: /^Open / }).click();
    await expect(page.getByRole("heading", { name: "Chess club" })).toBeVisible({ timeout: 30_000 });
    expect(page.url()).toBe(inviteB);
    await expect(page.getByLabel("What should people call you?")).toHaveValue("Erin");
    await fileMenu(erin.app, `Open localhost:${PORT}`);
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(rail.getByRole("button", { name: /another server/ })).toHaveCount(0);
  });

  test("an account moves its home in a window of its own, and the app opens it there from then on", async () => {
    const { app, page } = erin;
    const rail = page.getByRole("navigation", { name: "Servers" });
    await rail.getByRole("button", { name: "Add a server" }).click();
    const adding = page.getByRole("dialog", { name: "Add a server" });
    // The server's address alone joins nothing, and says so.
    await adding.getByLabel("Invite link").fill(new URL(ORIGIN_B).host);
    await adding.getByRole("button", { name: "Continue" }).click();
    await expect(adding.getByRole("status")).toContainText("you need an invite link");
    // Without the http:// it is an invite all the same.
    await adding.getByLabel("Invite link").fill(inviteB.replace("http://", ""));
    await adding.getByRole("button", { name: "Continue" }).click();
    await page.getByRole("button", { name: "Join with the account you have" }).click();
    await page.getByRole("dialog", { name: "Join Chess club" }).getByRole("button", { name: "Join Chess club" }).click();
    await expect(page.getByRole("heading", { name: "Chess club" })).toBeVisible({ timeout: 30_000 });
    await rail.getByRole("button", { name: /^Home/ }).click();

    await page.getByRole("button", { name: /^Settings/ }).first().click();
    await page.getByRole("dialog", { name: "Settings" }).getByRole("button", { name: "Account" }).click();
    await page.getByRole("button", { name: "Move home…" }).click();
    const dialog = page.getByRole("dialog", { name: "Move home" });
    await dialog.getByRole("button", { name: "Make this my home" }).click();
    const agreeing = page.getByRole("dialog", { name: /^Make .* your home\?$/ });
    await agreeing.getByLabel("Your password").fill("battery staple horse");
    await agreeing.getByRole("button", { name: "Next" }).click();
    const opening = app.waitForEvent("window");
    await page.getByRole("button", { name: "Hand over my account" }).click();
    const moving = await opening;
    await expect(moving.getByText(ORIGIN, { exact: true })).toBeVisible({ timeout: 30_000 });
    await moving.getByRole("button", { name: "Move it here" }).click();
    await moving.getByLabel("Choose a password").fill("staple horse battery wagon");
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: /Chess club|Book club/ })).toBeVisible({ timeout: 60_000 });
    expect(new URL(moving.url()).origin).toBe(ORIGIN_B);
    expect(await entry(moving)).toBe(PACKAGED_ENTRY);
    await expect(dialog.getByRole("status")).toContainText(`@${DOMAIN_B} now.`, { timeout: 60_000 });
    await dialog.getByRole("button", { name: "Done" }).click();
    await page.keyboard.press("Escape");

    // The old home's page leads to the first page, with the new one filled in.
    await page.getByRole("button", { name: "Sign in there" }).first().click();
    await expect(page.getByLabel("Server address or link")).toHaveValue(`${ORIGIN_B}/`);
    await expect(page.getByRole("button", { name: `Open ${new URL(ORIGIN_B).host}` })).toBeVisible();
    expect(await opened(app)).toEqual([]);
    await moving.close();
    await page.getByRole("button", { name: "Continue" }).click();
    await expect(page.getByRole("heading", { name: /Chess club|Book club/ })).toBeVisible({ timeout: 60_000 });

    // The menu brings back a window that was closed to the tray.
    await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].hide());
    await fileMenu(app, "Open a Server or Link…");
    expect(await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isVisible())).toBe(true);
    await expect(page.getByLabel("Server address or link")).toBeVisible();
  });
});
