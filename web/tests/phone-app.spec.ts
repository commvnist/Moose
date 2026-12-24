// What the Android app adds to its pages, on the built app: its worker and
// the phone's side are stood in for.

import { readFileSync } from "node:fs";
import { test, expect, type Page } from "@playwright/test";
import type { Screen } from "../src/protocol";
import { watchConsole } from "./console";
import { baseScreen } from "./fake/screen";
import { initSync, qr_svg } from "../src/wasm/moose_wasm.js";

watchConsole();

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
/// Android app; `more`: what else the worker answers, or fails with; `at`: more of its home screen.
async function open(page: Page, path: string, account: boolean, phone = true, more: Record<string, unknown> = {}, at: object = {}) {
  const shows = { ...screen, home: { ...home, ...at } };
  if (phone)
    await page.addInitScript(() => {
      const told: string[] = [];
      Object.assign(globalThis, {
        told,
        mooseKeys: { postMessage() {}, onmessage: null },
        mooseServers: { signedIn: () => void told.push("signed in"), show: (server: string) => void told.push(`show ${server}`) },
      });
    });
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `self.asked = [];
        const values = { init: { account: ${account} }, lockState: { pin: null, passkey: null, idle: 0, remote: false },
          preview: { name: "Book club", member_count: 3 }, linkAccept: { address: "ada@here.example" },
          userName: "ada", passwordRegister: "ada", ...${JSON.stringify(more)} };
        onmessage = ({ data }) => {
          if (!("id" in data)) return;
          self.asked.push(data.request);
          const value = values[data.request.op] ?? null;
          postMessage({ id: data.id, reply: value?.fails ? { ok: false, message: value.fails } : { ok: true, value } });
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
    ["/invite#abc", "This invite doesn't work", { preview: { fails: "This invite has expired." } }],
    ["/invite#abc", "Book club", {}],
  ] as const) {
    const each = await context.newPage();
    await open(each, path, false, true, more);
    await expect(each.getByRole("heading", { name: heading })).toBeVisible();
    await another(each).click();
    expect(await told(each), path).toEqual(["show "]);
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
  await expect(page.getByText("A passkey works only in a browser.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy the invite" })).toHaveCount(0);
  const website = await context.newPage();
  await open(website, "/join?server=b.example#abc", false, false, { linkTo: { link: "x", needsDoor: false } });
  await expect(website.getByText("A passkey works only in a browser.")).toHaveCount(0);
  await website.getByRole("button", { name: "Copy the invite" }).click();
  await expect.poll(() => website.evaluate(() => navigator.clipboard.readText())).toBe("http://b.example/invite#abc");
  // A private server's, whose door this page doesn't have, would open nothing.
  const closed = await context.newPage();
  await open(closed, "/join?server=b.example#abc", false, false, { linkTo: { link: "x", needsDoor: true } });
  await expect(closed.getByRole("heading", { name: "Sign in to join" })).toBeVisible();
  await closed.waitForTimeout(300);
  await expect(closed.getByRole("button", { name: "Copy the invite" })).toHaveCount(0);
});

test("an invite that doesn't work still lets someone with an account sign in", async ({ page }) => {
  await open(page, "/invite#abc", false, true, { preview: { fails: "This invite has expired." } });
  await expect(page.getByRole("heading", { name: "Already have an account at" })).toBeVisible();
  await page.getByLabel("Your name here").fill("ada");
  await page.getByLabel("Password", { exact: true }).fill("a long secret of hers");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect.poll(() => told(page)).toEqual(["signed in"]);
  expect(await asked(page, "signInPassword")).toEqual([{ op: "signInPassword", name: "ada", password: "a long secret of hers" }]);
  expect(new URL(page.url()).pathname + new URL(page.url()).hash).toBe("/");
});

test("someone with only a passkey is told in the app to set a password, once a month at most", async ({ page, context }) => {
  const needs = { keyChangeNeeds: { password: false, names: ["ada"], keyHere: true } };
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
  expect(await asked(page, "changePassword")).toEqual([{ op: "changePassword", current: "", next: "lantern harbour quiet 9", recovery: "the key" }]);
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
  const moved = { address: "ada@b.example", host: "b.example", untold: false, unsure: false };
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

test("the Android app says where to move an account instead, and hands nothing over", async ({ page }) => {
  await open(page, "/", true, true, { mayMove: true, canTellHome: true });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("dialog", { name: "Settings" }).getByRole("button", { name: "Account" }).click();
  await page.getByRole("button", { name: "Move home…" }).click();
  const dialog = page.getByRole("dialog", { name: "Move home" });
  await expect(dialog).toContainText("The Android app can't move your account.");
  await expect(dialog.getByRole("button", { name: "Make this my home" })).toHaveCount(0);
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
  await expect(page.getByRole("dialog", { name: "Join Book club" })).toBeVisible();
  expect(await asked(page, "preview")).toEqual([{ op: "preview", inviteCode: "abc", host: "b.example" }]);
});

const nameField = (page: Page) => page.getByLabel("What should people call you?");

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
  await settings.getByRole("button", { name: "Devices" }).click();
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
