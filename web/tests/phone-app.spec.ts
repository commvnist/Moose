// What the Android app adds to its pages, on the built app: its worker and
// the phone's side are stood in for.

import { readFileSync } from "node:fs";
import { test, expect, type Page } from "@playwright/test";
import type { Screen } from "../src/shared/protocol";
import { watchConsole } from "./console";
import { CHROMIUM } from "./engine";
import { baseScreen } from "./fake/screen";
import { initSync, qr_svg } from "../src/wasm/moose_wasm.js";

watchConsole();

test.skip(!CHROMIUM, "the phone app's pages run in Android's WebView, which is Chromium");

const LINK = "https://here.example/link#0123456789abcdef.0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";

const home = {
  friends: [], requests: [], asked: [], conversations: [], conversation: null, dmsAtHome: false, devices: [],
  address: "ada@here.example", displayName: "Ada", moved: null, notice: null,
  passwordChanged: null, newSignIns: null, heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [],
};
const screen = {
  ...baseScreen(),
  host: "here.example",
  atHome: true,
  servers: [{ host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, home: true, member: true, out: null, confirmed: true, heard: true }],
  home,
} as unknown as Screen;

/// `account`: whether this device is signed in; `phone`: whether it is the
/// Android app; `more`: what else the worker answers, or fails with; `at`: more of its home screen; `all`: more of its screen.
async function open(page: Page, path: string, account: boolean, phone = true, more: Record<string, unknown> = {}, at: object = {}, all: object = {}) {
  const shows = { ...screen, ...all, home: { ...home, ...at } };
  if (phone)
    await page.addInitScript(() => {
      const told: string[] = [];
      const keys = {
        onmessage: null as ((event: { data: string }) => void) | null,
        // Nothing is damaged. The rest gets no answer.
        postMessage(text: string) {
          const [id, call] = text.split(" ");
          if (call === "mendStart") setTimeout(() => keys.onmessage?.({ data: JSON.stringify({ id, mended: 0, whole: true }) }));
        },
      };
      Object.assign(globalThis, {
        told,
        mooseKeys: keys,
        mooseServers: {
          signedIn: () => void told.push("signed in"),
          signedOut: () => void told.push("signed out"),
          called: (name: string) => void (name && told.push(`called ${name}`)),
          // As ServersBridge.java tells them.
          list: () => void dispatchEvent(new CustomEvent("mooseservers", { detail: JSON.stringify((globalThis as { others?: unknown }).others ?? []) })),
          open: (link: string) => void told.push(`open ${link}`),
          show: (server: string) => void told.push(`show ${server}`),
        },
      });
    });
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `self.asked = [];
        const values = { init: { account: ${account} }, lockState: { pin: null, passkey: null, idle: 0, remote: false },
          preview: { name: "Book club", member_count: 3 }, linkAccept: { address: "ada@here.example" }, linkTo: { link: "https://here.example/", needsDoor: false },
          userName: "ada", passwordRegister: "ada", ...${JSON.stringify(more)} };
        onmessage = ({ data }) => {
          if (!("id" in data) || data.request.op === "systemAnswer") return;
          self.asked.push(data.request);
          if (data.request.op === "init") postMessage({ type: "system", id: 1, call: "mendStart" });
          const value = (data.request.op === "preview" && self.later) || (values[data.request.op] ?? null);
          postMessage({ id: data.id, reply: value?.fails ? { ok: false, message: value.fails, code: value.code } : { ok: true, value } });
          if ((data.request.op === "init" && ${account}) || data.request.op === "passwordRegister") postMessage({ type: "screen", change: { set: ${JSON.stringify(shows)} } });
        };`,
    }),
  );
  await page.goto(path);
}

/// What the page told the app about servers.
const told = (page: Page) => page.evaluate(() => (globalThis as unknown as { told: string[] }).told);
const another = (page: Page) => page.getByRole("button", { name: "Use another server" });
const asked = (page: Page, op: string) =>
  page.workers()[0].evaluate((op) => (self as unknown as { asked: { op: string }[] }).asked.filter((r) => r.op === op), op);

test("every page of the app before sign-in leads back to the choice of a server, and only a signed-in one is kept", async ({ page, context }) => {
  for (const [path, heading, more] of [
    ["/", "Welcome to Moose", {}],
    ["/link#id.key", "Open this on your signed-in device", {}],
    ["/join?server=b.example#abc", "Sign in to join", {}],
    ["/claim#abc", "This setup link doesn't work", { setupLinkWorks: false }],
    ["/invite#abc", "This invite doesn't work", { preview: { fails: "This invite has expired.", code: "ENTRY_REFUSED" } }],
    ["/invite#abc", "Book club", {}],
  ] as const) {
    const each = await context.newPage();
    await open(each, path, false, true, more);
    await expect(each.getByRole("heading", { name: heading })).toBeVisible();
    await another(each).click();
    expect(await told(each), path).toEqual(["signed out", "show "]);
    await each.close();
  }
  await open(page, "/", true);
  await expect.poll(() => told(page)).toEqual(["signed in"]);
  const website = await context.newPage();
  await open(website, "/", false, false);
  await expect(website.getByRole("heading", { name: "Welcome to Moose" })).toBeVisible();
  await expect(another(website)).toHaveCount(0);
});

test("the app says how a passkey still leads in, and the website offers an invite to those signed in only in the app", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await open(page, "/join?server=b.example#abc", false);
  await expect(page.getByRole("button", { name: "Use your passkey in the browser" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy the invite" })).toHaveCount(0);
  const website = await context.newPage();
  await open(website, "/join?server=b.example#abc", false, false, { linkTo: { link: "x", needsDoor: false } });
  await expect(website.getByRole("button", { name: "Use your passkey in the browser" })).toHaveCount(0);
  await website.getByRole("button", { name: "Copy the invite" }).click();
  await expect.poll(() => website.evaluate(() => navigator.clipboard.readText())).toBe("http://b.example/invite#abc");
  // A private server's, whose door this page doesn't have, would open nothing.
  const closed = await context.newPage();
  await open(closed, "/join?server=b.example#abc", false, false, { linkTo: { link: "x", needsDoor: true } });
  await expect(closed.getByRole("heading", { name: "Sign in to join" })).toBeVisible();
  await closed.waitForTimeout(300);
  await expect(closed.getByRole("button", { name: "Copy the invite" })).toHaveCount(0);
});

for (const [agent, files] of [
  ["Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/140.0.0.0", ["moose-windows-x64.exe"]],
  ["Mozilla/5.0 (Linux; Android 15; Pixel 8) Chrome/140.0.0.0 Mobile", ["moose-android.apk"]],
  ["Mozilla/5.0 (X11; Linux x86_64) Chrome/140.0.0.0", ["moose-linux-amd64.deb", "moose-linux-x64.AppImage"]],
  ["Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Mobile/15E148 Safari/604.1", []],
] as const) {
  test(`the invite page offers the app for its visitor's system, and asks nobody else before a press: ${agent.slice(13, 30)}`, async ({ browser, baseURL }) => {
    const context = await browser.newContext({ userAgent: agent, baseURL });
    const page = await context.newPage();
    const elsewhere: string[] = [];
    context.on("request", (r) => new URL(r.url()).origin !== new URL(baseURL!).origin && elsewhere.push(r.url()));
    await open(page, "/invite#abc.root", false, false, { linkTo: { link: `${baseURL}/`, needsDoor: false } });
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible();
    const app = page.getByRole("region", { name: "The Moose app" });
    const get = app.getByRole("link", { name: /^Get the app/ });
    await expect(get).toHaveCount(files.length);
    if (files.length > 0) {
      expect(await get.evaluateAll((all) => all.map((a) => (a as HTMLAnchorElement).href))).toEqual(
        files.map((f) => `https://github.com/commvnist/Moose/releases/latest/download/${f}`),
      );
      await expect(app.getByRole("link", { name: "Open this invite in the app" })).toHaveAttribute("href", `moose://${new URL(baseURL!).host}/invite#abc.root`);
      for (const width of [1280, 390]) {
        await page.setViewportSize({ width, height: 900 });
        const shot = () => page.screenshot({ path: `test-results/offer-app-${files[0]}-${width}.png`, fullPage: true });
        // Chromium says now and then that it can't take one, and can the next moment.
        await shot().catch(shot);
      }
    } else await expect(app).toHaveCount(0);
    expect(elsewhere).toEqual([]);
    await context.close();
  });
}

test("an invite that doesn't work still lets someone with an account sign in", async ({ page }) => {
  await open(page, "/invite#abc", false, true, { preview: { fails: "This invite has expired.", code: "ENTRY_REFUSED" } });
  await expect(page.getByRole("heading", { name: "Already have an account at" })).toBeVisible();
  await page.getByLabel("Your name here").fill("ada");
  await page.getByLabel("Password", { exact: true }).fill("a long secret of hers");
  // Not without an account code.
  await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeDisabled();
  await page.getByLabel("Account code", { exact: true }).fill("0000-0000-0000-0000");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect.poll(() => told(page)).toEqual(["signed out", "signed in"]);
  expect(await asked(page, "signInPassword")).toEqual([{ op: "signInPassword", name: "ada", password: "a long secret of hers", code: "0000-0000-0000-0000" }]);
  expect(new URL(page.url()).pathname + new URL(page.url()).hash).toBe("/");
});

test("someone with only a passkey is told in the app to set a password, once a month at most", async ({ page, context }) => {
  const needs = { keyChangeNeeds: { password: false, names: ["ada"], keyHere: true }, passkeys: { passkeys: [], password: false } };
  await open(page, "/", true, true, needs, { noPassword: true });
  const banner = page.getByRole("region", { name: "You have no password" });
  await expect(banner).toContainText("You sign in with a passkey, which this app can't use.");
  await page.setViewportSize({ width: 390, height: 800 });
  await page.screenshot({ path: "test-results/phone-no-password.png" });
  await banner.getByRole("button", { name: "Set a password…" }).click();
  const dialog = page.getByRole("dialog", { name: "Set a password" });
  await expect(dialog.getByLabel("Current password")).toHaveCount(0);
  await expect(dialog.getByText("This device still has it")).toBeVisible();
  await dialog.getByLabel("Recovery key").fill("the key");
  await dialog.getByLabel("New password").fill("lantern harbour quiet 9");
  await page.screenshot({ path: "test-results/phone-set-password.png" });
  await dialog.getByRole("button", { name: "Set password" }).click();
  await expect(dialog).toHaveCount(0);
  expect(await asked(page, "changePassword")).toEqual([{ op: "changePassword", current: "", next: "lantern harbour quiet 9", recovery: "the key", compared: false }]);
  await banner.getByRole("button", { name: "Not now" }).click();
  await expect(banner).toHaveCount(0);
  await page.reload();
  await expect.poll(() => told(page)).toEqual(["signed in"]);
  await expect(banner).toHaveCount(0);
  const later = await context.newPage();
  await later.clock.install({ time: Date.now() + 31 * 24 * 60 * 60 * 1000 });
  await open(later, "/", true, true, needs, { noPassword: true });
  await expect(later.getByRole("region", { name: "You have no password" })).toBeVisible();
  // On the website the passkey works.
  await page.evaluate(() => localStorage.clear());
  const website = await context.newPage();
  await open(website, "/", true, false, needs, { noPassword: true });
  await expect(website.getByRole("button", { name: "Settings", exact: true })).toBeVisible();
  await expect(website.getByRole("region", { name: "You have no password" })).toHaveCount(0);
});

test("after a move the app leads to its first page with the new server filled in, and to paste a private one's link", async ({ page, context }) => {
  const moved = { address: "ada@b.example", host: "b.example", untold: false };
  await open(page, "/", true, true, { linkTo: { link: "https://b.example/", needsDoor: false } }, { moved });
  await page.getByRole("button", { name: "Sign in there" }).click();
  await expect.poll(() => told(page)).toEqual(["signed in", "show https://b.example/"]);
  const closed = await context.newPage();
  await open(closed, "/", true, true, { linkTo: { link: "https://b.example/", needsDoor: true } }, { moved });
  await closed.getByRole("button", { name: "Sign in there" }).click();
  await expect(closed.getByRole("alert")).toContainText("paste it on the next page");
  expect(await told(closed)).toEqual(["signed in"]);
  await closed.getByRole("button", { name: "Sign in there" }).click();
  await expect.poll(() => told(closed)).toEqual(["signed in", "show "]);
});

/// The dialog "Move home" of an account that is in a second server's community
/// too, whose private link this device has; `app`: whether the Android app has a
/// window for the move, whose answers `answer` gives.
async function moving(page: Page, app: boolean) {
  if (app)
    await page.addInitScript(() => {
      const asked: string[] = [];
      Object.assign(globalThis, { moveAsked: asked, mooseMove: { postMessage: (message: string) => void asked.push(message), onmessage: null } });
    });
  const there = { ...screen.servers[0], host: "there.example", name: "Chess club", home: false };
  const link = `http://there.example/${"0123456789abcdef".repeat(2)}/move`;
  const answers = { mayMove: true, canTellHome: true, moveAllow: true, linkTo: { link, needsDoor: false }, moveHandover: true, moveTold: true };
  await open(page, "/", true, true, answers, {}, { servers: [...screen.servers, there], notify: { on: true, text: true, levels: {}, push: null, refused: [] } });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("dialog", { name: "Settings" }).getByRole("button", { name: "Account" }).click();
  await page.getByRole("button", { name: "Move home…" }).click();
  return page.getByRole("dialog", { name: "Move home" });
}
const moveAsked = (page: Page) => page.evaluate(() => (globalThis as unknown as { moveAsked: string[] }).moveAsked);
const answer = (page: Page, data: string) =>
  page.evaluate((data) => (globalThis as unknown as { mooseMove: { onmessage(event: { data: string }): void } }).mooseMove.onmessage({ data }), data);

test("the Android app opens its one window for a move only once it is told where to, and goes on when the page is done", async ({ page, context }) => {
  await context.route("http://there.example/**", (route) =>
    route.fulfill({ contentType: "text/html", body: `<script>opener.postMessage({ type: "moose-move-ready" }, "*")</script>` }),
  );
  const dialog = await moving(page, true);
  const agree = async () => {
    await dialog.getByRole("button", { name: "Make this my home" }).last().click();
    const agreeing = page.getByRole("dialog", { name: /^Make .* your home\?$/ });
    await agreeing.getByLabel("Your password").fill("correct horse battery");
    await agreeing.getByRole("button", { name: "Next" }).click();
    await agreeing.getByRole("button", { name: "Hand over my account" }).click();
  };
  const url = `http://there.example/move#!${"0123456789abcdef".repeat(2)}`;
  await agree();
  await expect.poll(() => moveAsked(page)).toEqual([`open ${url}`]);
  expect(context.pages().length, "a window before the app is ready").toBe(1);
  await answer(page, "refused");
  await expect(dialog.getByRole("alert")).toContainText("The window for the move couldn't open.");
  expect([context.pages().length, await asked(page, "moveHandover")]).toEqual([1, []]);

  await agree();
  await expect.poll(() => moveAsked(page)).toHaveLength(2);
  const [there] = await Promise.all([context.waitForEvent("page"), answer(page, "ready")]);
  await expect(dialog.getByRole("status")).toContainText("Finish in the window that opened");
  expect(there.url()).toBe(url);
  // The new home's page has the phone's notifications from here on.
  await expect.poll(async () => (await moveAsked(page)).slice(2)).toEqual(["done"]);
  expect(await asked(page, "moveHandover")).toHaveLength(1);
  expect(await asked(page, "notify")).toEqual([{ op: "notify", on: false }]);
  await page.setViewportSize({ width: 390, height: 800 });
  await page.screenshot({ path: "test-results/phone-move.png" });
  // Stopped in the app, the person may choose again.
  await answer(page, "ended");
  await expect(dialog.getByRole("button", { name: "Make this my home" }).last()).toBeVisible();
});

test("an Android app without a window for a move says what to do instead, and hands nothing over", async ({ page }) => {
  const dialog = await moving(page, false);
  await expect(dialog).toContainText("This phone's Android System WebView is too old to move your account.");
  await expect(dialog.getByRole("button", { name: "Make this my home" })).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 800 });
  await page.screenshot({ path: "test-results/phone-move-old.png" });
});

test("the page an account moves to stays where it is while the app has another account there", async ({ page }) => {
  await open(page, "/move", true);
  await expect(page.getByRole("heading", { name: "This app already has an account here" })).toBeVisible();
  await expect(page.getByText("sign out of the one here first")).toBeVisible();
  // The app takes a page that leaves this address for one that made the account (Moves.java).
  await page.waitForTimeout(500);
  expect(new URL(page.url()).pathname).toBe("/move");
});

test("a server's bare address under Add a server is explained, and an invite works without its https://", async ({ page }) => {
  await page.route("http://b.example/.well-known/moose/server", (route) =>
    route.fulfill({ contentType: "application/x-protobuf", headers: { "access-control-allow-origin": "*" }, body: "" }),
  );
  await page.route("http://mail.example/**", (route) => route.abort());
  await open(page, "/", true);
  const adding = page.getByRole("dialog", { name: "Add a server" });
  await page.getByRole("button", { name: "Add a server" }).click();
  for (const typed of ["b.example", "http://b.example/", "eve@b.example"]) {
    await adding.getByLabel("Invite link").fill(typed);
    await adding.getByRole("button", { name: "Continue" }).click();
    await expect(adding.getByRole("status")).toContainText("b.example is a server's address.");
  }
  await adding.getByRole("button", { name: "sign in to it" }).click();
  await expect.poll(() => told(page)).toEqual(["signed in", "show b.example"]);
  await adding.getByLabel("Invite link").fill("eve@mail.example");
  await adding.getByRole("button", { name: "Continue" }).click();
  await expect(adding.getByRole("alert")).toContainText("No Moose server answers at mail.example.");
  await expect(adding.getByRole("alert")).toContainText("An e-mail address doesn't lead to one.");
  await expect(adding.getByRole("button", { name: "sign in to it" })).toHaveCount(0);
  await adding.getByLabel("Invite link").fill("b.example/invite#abc");
  await adding.getByRole("button", { name: "Continue" }).click();
  expect(await asked(page, "preview")).toEqual([]);
  await page.getByRole("button", { name: "Join with the account you have" }).click();
  await expect(page.getByRole("dialog", { name: "Join Book club" })).toBeVisible();
  expect(await asked(page, "preview")).toEqual([{ op: "preview", inviteCode: "abc", host: "b.example" }]);
});

test("a server too busy or out of reach says nothing against an invite or a link, which can be tried again", async ({ page, context }) => {
  const preview = (page: Page, value: unknown) => page.workers()[0].evaluate((value) => void ((self as unknown as { later: unknown }).later = value), value);
  await open(page, "/invite#abc", false, true, { preview: { fails: "Slow down. Try again in a moment.", code: "RATE_LIMITED" } });
  await expect(page.getByRole("heading", { name: "This invite can't be opened right now" })).toBeVisible();
  await expect(page.getByText("Slow down. Try again in a moment.")).toBeVisible();
  await expect(page.getByText("Ask whoever sent it")).toHaveCount(0);
  await preview(page, { name: "Book club", member_count: 3 });
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible();
  expect(await asked(page, "preview")).toHaveLength(2);

  const inside = await context.newPage();
  await inside.route("http://busy.example/**", (route) => route.fulfill({ status: 503, headers: { "access-control-allow-origin": "*" }, body: "" }));
  await open(inside, "/", true, true, { preview: { fails: "b.example can't be reached right now." }, door: { leads: false, known: false, refused: false } });
  await inside.getByRole("button", { name: "Add a server" }).click();
  const adding = inside.getByRole("dialog", { name: "Add a server" });
  const field = adding.getByLabel("Invite link");
  for (const [typed, says] of [["busy.example", "busy.example can't be reached right now."], [`b.example/${"ab".repeat(16)}/`, "b.example can't be reached right now."]]) {
    await field.fill(typed);
    await adding.getByRole("button", { name: "Continue" }).click();
    await expect(adding.getByRole("alert")).toContainText(says);
    await expect(field).toHaveValue(typed);
  }
  await field.fill("b.example/invite#abc");
  await adding.getByRole("button", { name: "Continue" }).click();
  await inside.getByRole("button", { name: "Join with the account you have" }).click();
  const joining = inside.getByRole("dialog", { name: "Join a server" });
  await expect(joining.getByRole("alert")).toContainText("can't be reached right now");
  await preview(inside, { name: "Book club", member_count: 3 });
  await joining.getByRole("button", { name: "Try again" }).click();
  await expect(inside.getByRole("dialog", { name: "Join Book club" }).getByRole("button", { name: "Join Book club" })).toBeEnabled();
});

test("the apps' rail lists the other servers with a mark for news, and a press opens one", async ({ page, context }) => {
  const others = [
    { origin: "https://chess.example", name: "Chess club", news: false },
    { origin: "https://b.example:8443", name: "", news: false },
  ];
  await page.addInitScript((others) => void Object.assign(globalThis, { others }), others);
  await open(page, "/", true);
  const rail = page.getByRole("navigation", { name: "Servers" });
  const chess = rail.getByRole("button", { name: "Chess club, another server", exact: true });
  await expect(chess).toHaveAttribute("title", "Chess club (chess.example)");
  const b = rail.getByRole("button", { name: /^b\.example, another server/ });
  await expect(b).toHaveAccessibleName("b.example, another server");
  await expect(b.locator(".dot")).toHaveCount(0);
  await page.evaluate((others) => {
    dispatchEvent(new CustomEvent("mooseservers", { detail: JSON.stringify(others.map((o) => ({ ...o, news: o.name === "" }))) }));
  }, others);
  await expect(b).toHaveAccessibleName("b.example, another server, news");
  await expect(b.locator(".dot")).toBeVisible();
  await b.click();
  await expect.poll(() => told(page)).toEqual(["signed in", "open https://b.example:8443/"]);
  // None of them is sent anywhere, the worker included.
  expect(JSON.stringify(await page.workers()[0].evaluate(() => (self as unknown as { asked: unknown[] }).asked))).not.toMatch(/chess|b\.example/);
  const website = await context.newPage();
  await open(website, "/", true, false);
  await expect(website.getByRole("button", { name: "Add a server" })).toBeVisible();
  await expect(website.getByRole("button", { name: /another server/ })).toHaveCount(0);
});

test("the app is told this server's name for the other servers' pages, unless names are to show nowhere", async ({ page, context, baseURL }) => {
  const servers = [{ ...screen.servers[0], host: new URL(baseURL!).host }];
  await open(page, "/", true, true, {}, {}, { servers });
  await expect.poll(async () => (await told(page)).includes("called Book club")).toBe(true);
  const hides = await context.newPage();
  await open(hides, "/", true, true, {}, {}, { servers, strict: { ...screen.strict, hidePush: true } });
  await expect(hides.getByRole("button", { name: "Add a server" })).toBeVisible();
  await hides.waitForTimeout(300);
  expect(await told(hides)).toEqual(["signed in"]);
});

test("an invite to another server opens that server's page with the name suggested, and it hears nothing before", async ({ page, context }) => {
  const invite = `b.example/${"ab".repeat(16)}/invite#abc`;
  const link = `http://${invite}&name=Ada`;
  const heard: string[] = [];
  context.on("request", (r) => r.url().includes("b.example") && heard.push(r.url()));
  const pastes = async (page: Page) => {
    await page.getByRole("button", { name: "Add a server" }).click();
    await page.getByLabel("Invite link").fill(invite);
    await page.getByRole("button", { name: "Continue" }).click();
    const dialog = page.getByRole("dialog", { name: "An invite to another server" });
    await expect(dialog).toContainText("b.example isn't told of this account. Your name, Ada, is filled in there");
    for (const op of ["preview", "door"]) expect(await asked(page, op)).toEqual([]);
    return dialog;
  };
  await open(page, "/", true);
  await (await pastes(page)).getByRole("button", { name: "Open b.example" }).click();
  await expect.poll(() => told(page)).toEqual(["signed in", `open ${link}`]);
  const website = await context.newPage();
  await open(website, "/", true, false);
  const way = (await pastes(website)).getByRole("link", { name: "Open b.example in a new tab" });
  await expect(way).toHaveAttribute("href", link);
  await expect(way).toHaveAttribute("target", "_blank");
  await expect(way).toHaveAttribute("rel", "noopener noreferrer");
  expect(heard).toEqual([]);
});

const nameField = (page: Page) => page.getByLabel("What should people call you?");

test("an invite fills in the name it suggests, which can be changed and isn't left in the address", async ({ context }) => {
  for (const [written, name] of [
    [encodeURIComponent("Zoë & Co. 🫎"), "Zoë & Co. 🫎"],
    ["Ada%21", "Ada!"],
    ["%E2%80%AEadA%0A", "adA"],
    ["x".repeat(500), "x".repeat(64)],
    ["%E0%A4%A", ""],
    ["", ""],
  ]) {
    const page = await context.newPage();
    await open(page, `/invite#abc&name=${written}`, false);
    await expect(nameField(page)).toHaveValue(name);
    expect(new URL(page.url()).hash).toBe("#abc");
    expect(await asked(page, "preview")).toEqual([{ op: "preview", inviteCode: "abc" }]);
    await nameField(page).fill("Somebody else");
    await expect(nameField(page)).toHaveValue("Somebody else");
    await page.close();
  }
});

test("the name typed at an invite is there when the app opens it again, and the password isn't", async ({ page, context }) => {
  await open(page, "/invite#abc", false);
  await nameField(page).fill("Ada");
  await page.getByLabel("Choose a password").fill("a long secret of hers");
  await page.waitForTimeout(300);
  // The process ends: nothing of the page gets to run.
  const again = await context.newPage();
  await open(again, "/invite#abc", false);
  await expect(nameField(again)).toHaveValue("Ada");
  await expect(again.getByLabel("Choose a password")).toHaveValue("");
  const kept = await again.evaluate(async () => {
    const all: string[] = [JSON.stringify({ ...localStorage }), JSON.stringify({ ...sessionStorage })];
    for (const { name } of await indexedDB.databases()) {
      const db = await new Promise<IDBDatabase>((done) => {
        const opening = indexedDB.open(name!);
        opening.onsuccess = () => done(opening.result);
      });
      for (const store of db.objectStoreNames)
        all.push(await new Promise((done) => {
          const read = db.transaction(store).objectStore(store).getAll();
          read.onsuccess = () => done(JSON.stringify(read.result));
        }));
      db.close();
    }
    return all.join(" ");
  });
  expect(kept).toContain("Ada");
  expect(kept).not.toContain("secret");
  // Emptied by the person, it stays empty.
  await nameField(again).fill("");
  await again.waitForTimeout(300);
  await again.reload();
  await expect(nameField(again)).toBeVisible();
  await again.waitForTimeout(300);
  await expect(nameField(again)).toHaveValue("");
});

/// How many names are kept.
const keptNames = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<number>((done) => {
        const opening = indexedDB.open("moose-typed", 1);
        // Before the app has made it: looking makes none, or the app finds it empty.
        opening.onupgradeneeded = () => opening.transaction!.abort();
        opening.onerror = () => done(0);
        opening.onsuccess = () => {
          const count = opening.result.transaction("names").objectStore("names").count();
          count.onsuccess = () => (opening.result.close(), done(count.result));
        };
      }),
  );

test("the name shows at no other invite, a day at most, and is gone once they are in", async ({ page, context }) => {
  await open(page, "/invite#abc", false);
  await nameField(page).fill("Ada");
  await expect.poll(() => keptNames(page)).toBe(1);
  const other = await context.newPage();
  await open(other, "/invite#def", false);
  await expect(nameField(other)).toBeVisible();
  await other.waitForTimeout(300);
  await expect(nameField(other)).toHaveValue("");
  const late = await context.newPage();
  await late.clock.install({ time: Date.now() + 25 * 60 * 60 * 1000 });
  await open(late, "/invite#abc", false);
  await expect.poll(() => keptNames(late)).toBe(0);
  await expect(nameField(late)).toHaveValue("");
  // Wherever the app opens next.
  await nameField(page).fill("Ada K");
  await expect.poll(() => keptNames(page)).toBe(1);
  const elsewhere = await context.newPage();
  // The clock is all the pages' one.
  await elsewhere.clock.install({ time: Date.now() + 51 * 60 * 60 * 1000 });
  await open(elsewhere, "/", true);
  await expect.poll(() => keptNames(elsewhere)).toBe(0);

  await nameField(page).fill("Ada L");
  await expect.poll(() => keptNames(page)).toBe(1);
  await page.getByLabel("Choose a password").fill("a long secret of hers");
  await page.getByRole("button", { name: "Join Book club" }).click();
  await expect(nameField(page)).toHaveCount(0);
  await expect.poll(() => keptNames(page)).toBe(0);
});

test("the website keeps no name", async ({ page, context }) => {
  await open(page, "/invite#abc", false, false);
  await nameField(page).fill("Ada");
  await page.waitForTimeout(300);
  const again = await context.newPage();
  await open(again, "/invite#abc", false, false);
  await expect(nameField(again)).toBeVisible();
  await again.waitForTimeout(300);
  await expect(nameField(again)).toHaveValue("");
  expect(await again.evaluate(async () => (await indexedDB.databases()).map((each) => each.name))).not.toContain("moose-typed");
});

/// The first reader breaks, or stops answering after its first picture; or
/// every one does.
for (const reader of ["works", "breaks", "hangs"] as const)
  test(`a new device's code is scanned in the app, and the camera is asked for only then${reader === "works" ? "" : `, also where the reader ${reader}`}`, async ({ page }) => {
    await scans(page, reader);
  });

for (const reader of ["always breaks", "never loads"] as const)
  test(`where the reader ${reader}, that is said and the camera ends`, async ({ page }) => {
    test.setTimeout(90_000);
    await scans(page, reader);
  });

async function scans(page: Page, reader: "works" | "breaks" | "hangs" | "always breaks" | "never loads") {
  await page.addInitScript(() => {
    // An Android WebView has a reader that ends the app.
    Object.assign(globalThis, {
      BarcodeDetector: class {
        constructor() {
          Object.assign(globalThis, { ended: true });
        }
        detect = async () => [];
      },
    });
    const tracks: MediaStreamTrack[] = [];
    Object.assign(globalThis, { cameras: tracks });
    navigator.mediaDevices.getUserMedia = async (wanted) => {
      if (wanted?.audio) throw new Error("the microphone was asked for");
      const canvas = document.createElement("canvas");
      canvas.width = 640;
      canvas.height = 480;
      const at = canvas.getContext("2d")!;
      const code = (globalThis as unknown as { code: HTMLImageElement }).code;
      let turned = 0;
      const draw = () => {
        at.fillStyle = "#777";
        at.fillRect(0, 0, 640, 480);
        // First nothing, then the code, somewhat turned.
        if (turned++ > 40) {
          at.save();
          at.translate(320, 240);
          at.rotate(0.15);
          at.drawImage(code, -170, -170, 340, 340);
          at.restore();
        }
      };
      draw();
      setInterval(draw, 50);
      const stream = canvas.captureStream(20);
      tracks.push(...stream.getTracks());
      return stream;
    };
  });
  initSync({ module: readFileSync(new URL("../src/wasm/moose_wasm_bg.wasm", import.meta.url)) });
  await open(page, "/", true);
  const cameras = () => page.evaluate(() => (globalThis as unknown as { cameras: MediaStreamTrack[] }).cameras.map((t) => t.readyState));
  await page.evaluate(async (svg) => {
    const image = new Image();
    image.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
    await image.decode();
    Object.assign(globalThis, { code: image });
  }, qr_svg(LINK));
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await settings.getByRole("button", { name: "Privacy and security" }).click();
  await settings.getByRole("button", { name: /Link a device/ }).click();
  const dialog = page.getByRole("dialog", { name: "Link a device" });
  const scan = dialog.getByRole("button", { name: "Scan the code" });
  await expect(scan).toBeVisible();
  await page.setViewportSize({ width: 390, height: 800 });
  await page.screenshot({ path: "test-results/phone-scan.png" });
  expect(await cameras()).toEqual([]);
  // Only now: the page got the engine for itself before.
  let first = true;
  if (reader === "breaks" || reader === "hangs")
    await page.route(reader === "breaks" ? /\.wasm$/ : /\/assets\/scan\.worker-[\w-]+\.js$/, (route) => {
      if (!first) return route.fallback();
      first = false;
      if (reader === "breaks") return route.fulfill({ contentType: "application/wasm", body: "nothing of the kind" });
      return route.fulfill({
        contentType: "text/javascript",
        body: "let said = false; onmessage = ({ data }) => { if (!('engine' in data) && !said) { said = true; postMessage({ text: null }); } };",
      });
    });
  if (reader === "always breaks") await page.route(/\.wasm$/, (route) => route.fulfill({ contentType: "application/wasm", body: "nothing of the kind" }));
  if (reader === "never loads") await page.route(/\.wasm$/, () => {});
  await scan.click();
  if (reader === "always breaks" || reader === "never loads") {
    await expect(dialog.getByText("Codes can't be read here just now. Try again later, or paste the link.")).toBeVisible({ timeout: 75_000 });
    await expect(scan).toBeVisible();
    expect(await cameras()).toEqual(["ended"]);
    return;
  }
  await expect.poll(cameras).toEqual(["live"]);
  await page.waitForTimeout(500);
  expect(await page.evaluate(() => "ended" in globalThis)).toBe(false);
  await expect(dialog.getByText("Only continue if the new device is in front of you.")).toBeVisible({ timeout: 15_000 });
  const asked = await page.workers()[0].evaluate(() => (self as unknown as { asked: { op: string; link?: string }[] }).asked.filter((r) => r.op === "linkAccept"));
  expect(asked).toEqual([{ op: "linkAccept", link: LINK }]);
  expect(await cameras()).toEqual(["ended"]);
  expect(first).toBe(reader === "works");
}

test("the Android app is told the theme as the page opens and whenever it is chosen", async ({ page }) => {
  await page.addInitScript(() => {
    const themes: string[] = [];
    Object.assign(globalThis, { themes, mooseTheme: { chosen: (theme: string) => void themes.push(theme) } });
  });
  const themes = () => page.evaluate(() => (globalThis as unknown as { themes: string[] }).themes);
  await open(page, "/", true);
  expect(await themes()).toEqual(["system"]);
  await page.evaluate(() => localStorage.setItem("moose.appearance", JSON.stringify({ theme: "dark" })));
  await page.reload();
  await expect.poll(themes).toEqual(["dark"]);
});

test("an invite whose server is still collecting what changed since its backup opens by itself later", async ({ page }) => {
  await page.clock.install();
  const says = "This server was put back to a backup and is still collecting what changed since. Try again in a few minutes.";
  await open(page, "/invite#abc", false, true, { preview: { fails: says, code: "RATE_LIMITED" } });
  await expect(page.getByRole("heading", { name: "This invite can't be opened right now" })).toBeVisible();
  await expect(page.getByText(says)).toBeVisible();
  await page.clock.runFor(31_000);
  await expect.poll(async () => (await asked(page, "preview")).length).toBe(2);
  await expect(page.getByText(says)).toBeVisible();
  await page.workers()[0].evaluate(() => void ((self as unknown as { later: unknown }).later = { name: "Book club", member_count: 3 }));
  await page.clock.runFor(31_000);
  await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible();
});
