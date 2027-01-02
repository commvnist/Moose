// Whom a person can trust, and what they are told of it: two servers and the
// people on them, started here beside the usual ones.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { expect, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";
import { MOBILE, passkeys } from "./engine";
import type { StrictChoice } from "../src/shared/strict";
import { accountCode, signInCode } from "./settings";

const PASSWORD = "purple kettle runs north";

const urlOf = (db: string) => `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${db}`;

/// A server of its own, and the browsers of the people on it.
class Server {
  private readonly contexts: BrowserContext[] = [];
  private process: ChildProcess | undefined;
  readonly origin: string;
  readonly host: string;
  private readonly db: string;
  /// Every server started for a test, so that each reaches the others.
  others: Server[] = [this];

  constructor(
    private readonly browser: Browser,
    name: string,
    private readonly port: number,
    /// The name it says it has, where that is another server's.
    posing = name,
  ) {
    this.host = `${posing}.localhost`;
    this.origin = `http://${this.host}:${port}`;
    this.db = `trust_${name}`;
  }

  private env() {
    const media = `${tmpdir()}/trust_media_${this.db}`;
    mkdirSync(media, { recursive: true });
    return {
      ...process.env,
      MOOSE_DATABASE_URL: urlOf(this.db),
      MOOSE_DOMAIN: this.host,
      MOOSE_LISTEN: `127.0.0.1:${this.port}`,
      MOOSE_WEB_ORIGIN: this.origin,
      MOOSE_WEB_DIR: "dist",
      MOOSE_MEDIA_DIR: media,
      MOOSE_PEER_ORIGINS: this.others.map((s) => `${s.host}=http://127.0.0.1:${s.port}`).join(","),
    };
  }

  private async run(more: Record<string, string> = {}) {
    this.process = spawn("../target/debug/moosed", ["serve"], { env: { ...this.env(), ...more }, stdio: "ignore" });
    const up = () => fetch(`http://127.0.0.1:${this.port}/healthz`).then((r) => r.ok, () => false);
    await expect.poll(up, { timeout: 30_000, intervals: [25, 50, 100] }).toBe(true);
  }

  async start() {
    execFileSync("psql", [process.env.MOOSE_TEST_DATABASE_URL!, "-qc", `DROP DATABASE IF EXISTS ${this.db} WITH (FORCE)`, "-c", `CREATE DATABASE ${this.db}`]);
    await this.run();
  }

  async stop() {
    for (const c of this.contexts) await c.close().catch(() => {});
    this.process?.kill();
  }

  /// Runs on with its clock `ms` ahead: the system's own call answers so.
  async ahead(ms: number) {
    const dir = `${tmpdir()}/trust_clock_${this.db}`;
    mkdirSync(dir, { recursive: true });
    writeFileSync(
      `${dir}/clock.c`,
      `#define _GNU_SOURCE
#include <time.h>
#include <unistd.h>
#include <sys/syscall.h>
int clock_gettime(clockid_t id, struct timespec *t) { int r = syscall(SYS_clock_gettime, id, t); if (!r && id == CLOCK_REALTIME) t->tv_sec += ${Math.round(ms / 1000)}; return r; }
`,
    );
    execFileSync("cc", ["-shared", "-fPIC", "-o", `${dir}/clock.so`, `${dir}/clock.c`]);
    const gone = new Promise((done) => this.process!.once("exit", done));
    this.process!.kill();
    await gone;
    await this.run({ LD_PRELOAD: `${dir}/clock.so` });
  }

  async person(phone = false): Promise<Page> {
    const context = await this.browser.newContext(
      phone ? { viewport: { width: 390, height: 844 }, isMobile: MOBILE, hasTouch: true } : { viewport: { width: 1280, height: 800 } },
    );
    this.contexts.push(context);
    for (const s of this.others) {
      await context.route((url) => url.host === s.host, (route) => route.continue({ url: route.request().url().replace(`http://${s.host}/`, `${s.origin}/`) }));
    }
    const page = await context.newPage();
    page.setDefaultTimeout(30_000);
    return page;
  }

  /// Sets this server up with a community of `name`'s.
  async founded(community: string, name: string): Promise<Page> {
    const page = await this.person();
    const link = execFileSync("../target/debug/moosed", ["claim-link"], { env: this.env() }).toString();
    await page.goto(`${this.origin}/claim#${/claim#(\S+)/.exec(link)![1]}`);
    await page.getByLabel("Community name").fill(community);
    await page.getByLabel("What should people call you?").fill(name);
    await page.getByLabel("Choose a password").fill(PASSWORD);
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(box(page)).toBeVisible({ timeout: 60_000 });
    return page;
  }

  async joined(invite: string, community: string, name: string, phone = false): Promise<Page> {
    const page = await this.person(phone);
    await page.goto(invite);
    await page.getByLabel("What should people call you?").fill(name);
    await page.getByLabel("Choose a password").fill(PASSWORD);
    await page.getByRole("button", { name: `Join ${community}` }).click();
    await expect(box(page)).toBeVisible({ timeout: 60_000 });
    return page;
  }
}

/// The questions for who `name` at `server` is, to it or through one's home.
const asksFor = (name: string, server: Server) => (url: URL) => url.href.includes(server.host) && url.pathname.endsWith(`/id/${name}`);

const DAY = 24 * 3600 * 1000;

/// Has `page`'s person choose `choice` under "Make this stricter".
async function chooses(page: Page, choice: StrictChoice) {
  const engine = page.workers().find((w) => ENGINE.test(w.url()))!;
  await engine.evaluate((data) => void self.dispatchEvent(new MessageEvent("message", { data })), {
    ...{ id: 900_001, request: { op: "strict", choices: [choice], on: true } },
  });
}

/// The scripts whose clock decides what the app does.
const ENGINE = /\/assets\/worker-[^/]+\.js$/;

/// Opens the app on `page` again with its clock `ms` ahead.
async function ahead(page: Page, ms: number) {
  await page.context().route(ENGINE, async (route) => {
    const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z0-9]+\.localhost:/, "//127.0.0.1:") });
    const headers = { ...response.headers() };
    for (const h of ["content-encoding", "content-length"]) delete headers[h];
    await route.fulfill({ status: response.status(), headers, body: `(()=>{const n=Date.now.bind(Date);Date.now=()=>n()+${ms};})();` + (await response.text()) });
  });
  await page.reload();
}

const box = (page: Page, channel = "general") => page.getByRole("textbox", { name: `Message #${channel}` });
const said = (page: Page, text: string) => page.locator(".message:not(.pending)", { hasText: text });
async function says(page: Page, text: string, channel = "general") {
  await box(page, channel).fill(text);
  await box(page, channel).press("Enter");
  await expect(said(page, text).first()).toBeVisible({ timeout: 60_000 });
}

async function inviteOf(owner: Page): Promise<string> {
  await owner.getByRole("button", { name: "Invite people" }).click();
  const link = await owner.getByLabel("Community invite link").inputValue();
  await owner.keyboard.press("Escape");
  return link;
}

/// Has `page`, at home elsewhere, join by `invite`.
async function comes(page: Page, invite: string, community: string) {
  await page.getByRole("button", { name: "Add a server" }).click();
  await page.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(invite);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("button", { name: "Join with the account you have" }).click();
  const dialog = page.getByRole("dialog", { name: `Join ${community}` });
  await dialog.getByRole("button", { name: `Join ${community}` }).click();
  await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: new RegExp(`^${community}`) }).click({ timeout: 60_000 });
  await expect(page.getByRole("heading", { name: community, exact: true })).toBeVisible();
}

/// Has `page` look at `community`, and at nothing else before it goes on.
async function opens(page: Page, community: string) {
  await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: new RegExp(`^${community}`) }).click();
  await expect(page.getByRole("heading", { name: community, exact: true })).toBeVisible();
}

const cardOf = async (page: Page, name: string | RegExp) => {
  await page.getByRole("complementary", { name: "Members" }).getByRole("button", { name }).click();
};

const goHome = (page: Page) => page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();

/// Pictures for whoever looks at the screens, where MOOSE_SHOTS names a folder.
async function shot(page: Page, name: string) {
  if (process.env.MOOSE_SHOTS) await page.screenshot({ path: `${process.env.MOOSE_SHOTS}/${name}.png` });
}

/// Two servers: Ada's, with her community, and Ben's, who comes to it.
async function twoServers(browser: Browser, name: string, port: number, run: (a: Server, b: Server, ada: Page, ben: Page) => Promise<void>) {
  const [a, b] = [new Server(browser, `${name}a`, PORT + port), new Server(browser, `${name}b`, PORT + port + 1)];
  a.others = b.others = [a, b];
  try {
    await Promise.all([a.start(), b.start()]);
    const [ada, ben] = await Promise.all([a.founded("Book club", "Ada"), b.founded("Bens place", "Ben")]);
    await comes(ben, await inviteOf(ada), "Book club");
    await run(a, b, ada, ben);
  } finally {
    await Promise.all([a.stop(), b.stop()]);
  }
}

test("two people from two servers see one number on each other's card and as friends, and a check of it shows in both places", async ({ browser }) => {
  test.setTimeout(240_000);
  await twoServers(browser, "num", 300, async (_a, b, ada, ben) => {
    // Nothing tells yet who stands behind the key Ben takes part under.
    await cardOf(ada, /^No name yet \w{6}/);
    const card = ada.getByRole("dialog").last();
    await expect(card.getByText("You can verify them once this device has read something they wrote here")).toBeVisible();
    await expect(card.getByRole("button", { name: "Verify…" })).toHaveCount(0);
    await shot(ada, "2-not-known-yet");
    await ada.keyboard.press("Escape");
    await says(ada, "hello from Ada");
    await says(ben, "hello from Ben");
    await expect(said(ada, "hello from Ben")).toBeVisible({ timeout: 30_000 });
    await expect(said(ben, "hello from Ada")).toBeVisible({ timeout: 30_000 });

    const numberOf = async (page: Page, whose: string) => {
      const text = page.getByRole("dialog", { name: `Verify ${whose}` }).locator(".safety-number");
      await expect(text).toHaveText(/^Safety number: \d{5}( \d{5}){11}\s*$/);
      return (await text.textContent())!;
    };
    const onCard = async (page: Page, whose: string) => {
      await cardOf(page, new RegExp(whose));
      await page.getByRole("button", { name: "Verify…" }).click();
      return numberOf(page, whose);
    };
    const number = await onCard(ada, "Ben");
    expect(await onCard(ben, "Ada")).toBe(number);
    await ben.getByRole("dialog", { name: "Verify Ada" }).getByRole("button", { name: "Mark as verified" }).click();
    // It says so once it is kept.
    await expect(ben.getByRole("dialog", { name: "Verify Ada" }).getByText("You verified Ada.")).toBeVisible();
    await ada.reload();
    await ben.reload();

    await goHome(ada);
    await ada.getByLabel("Add a friend by their address").fill(`ben@${b.host}`);
    await ada.getByRole("button", { name: "Send request" }).click();
    await goHome(ben);
    await ben.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    await ben.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click();
    const verify = (page: Page, whose: string) =>
      page.getByRole("region", { name: "Your friends" }).getByRole("button", { name: `Verify ${whose}` }).click({ timeout: 60_000 });
    await verify(ada, "Ben");
    expect(await numberOf(ada, "Ben")).toBe(number);
    await verify(ben, "Ada");
    expect(await numberOf(ben, "Ada")).toBe(number);
    // Checked on the card, it counts for the friend, and the other way round.
    await expect(ben.getByRole("dialog", { name: "Verify Ada" }).getByText("You verified Ada.")).toBeVisible();
    await ada.getByRole("dialog", { name: "Verify Ben" }).getByRole("button", { name: "Mark as verified" }).click();
    // It says so once it is kept.
    await expect(ada.getByRole("dialog", { name: "Verify Ben" }).getByText("You verified Ben.")).toBeVisible();
    await ada.reload();
    await ada.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Book club/ }).click();
    await cardOf(ada, /Ben/);
    await expect(ada.getByRole("dialog").last().getByText("You made sure it's really Ben you're writing to.")).toBeVisible();
    await shot(ada, "2-verified");
  });
});

const friendsOf = async (page: Page) => {
  await goHome(page);
  const list = page.getByRole("button", { name: "Conversations", exact: true });
  if (await list.isVisible()) await list.click();
  await page.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
};
const adds = async (page: Page, who: string) => {
  await friendsOf(page);
  await page.getByLabel("Add a friend by their address").fill(who);
  await page.getByRole("button", { name: "Send request" }).click();
};
const accepts = async (page: Page, whose: string) => {
  await friendsOf(page);
  await page.getByRole("region", { name: "Friend requests" }).locator("li", { hasText: whose }).getByRole("button", { name: "Accept" }).click({ timeout: 60_000 });
};
/// The two of them have a conversation with each other.
const befriended = (page: Page, whose: string) =>
  expect(page.getByRole("region", { name: "Your friends" }).locator("li", { hasText: whose }).getByRole("button", { name: "Message" })).toBeVisible({ timeout: 60_000 });
const twoKeys = (page: Page) => page.getByRole("region", { name: /^Two keys for / });

test("a home that gives a key of its own for somebody is found out, as they are added and once they are a friend", async ({ browser }) => {
  test.setTimeout(300_000);
  // It says it is Ada's home, and has an Ada of its own.
  const posing = new Server(browser, "lieposing", PORT + 312, "liea");
  try {
    await posing.start();
    await twoServers(browser, "lie", 310, async (a, b, ada, ben) => {
      await posing.founded("Book club", "Ada");
      const false_ = Buffer.from(await (await fetch(`http://127.0.0.1:${PORT + 312}/.well-known/moose/id/ada`)).arrayBuffer());
      const lookup = asksFor("ada", a);
      const lies = () => ben.context().route(lookup, (route) => route.fulfill({ status: 200, contentType: "application/x-protobuf", headers: { "access-control-allow-origin": "*" }, body: false_ }));
      await says(ada, "hello from Ada");
      await expect(said(ben, "hello from Ada")).toBeVisible({ timeout: 30_000 });
      const address = `ada@${a.host}`;

      await lies();
      await adds(ben, address);
      const asks = ben.getByRole("dialog", { name: "This may be someone else" });
      await expect(asks).toContainText(`${a.host} gives another key for ${address} than someone called Ada in Book club shows. Someone may be posing as Ada.`, { timeout: 30_000 });
      await shot(ben, "24-adding");
      await asks.getByRole("button", { name: "Cancel" }).click();
      await expect(ben.getByRole("region", { name: "Sent requests" })).toHaveCount(0);

      // What is agreed to holds for the key warned of, and no other.
      await adds(ben, address);
      await expect(asks).toBeVisible({ timeout: 30_000 });
      await ben.context().unroute(lookup);
      await asks.getByRole("button", { name: "Add anyway" }).click();
      await expect(ben.getByText(`${address} belongs to someone else now, or they changed their keys.`)).toBeVisible({ timeout: 30_000 });
      await expect(ben.getByRole("region", { name: "Sent requests" })).toHaveCount(0);
      await lies();

      // Her link has her own key.
      await friendsOf(ada);
      await ada.evaluate(() => {
        navigator.clipboard.writeText = async (text) => void ((globalThis as unknown as { copied: string }).copied = text);
      });
      await ada.getByRole("region", { name: "Your friend link" }).getByRole("button", { name: "Copy" }).click();
      await shot(ada, "24-friends");
      const link = await ada.evaluate(() => (globalThis as unknown as { copied: string }).copied);
      const reach = (await settingsAt(ada, "Privacy and security")).getByRole("region", { name: "Your friend link" });
      await reach.scrollIntoViewIfNeeded();
      await expect(reach.getByRole("button", { name: "Copy" })).toBeVisible();
      await shot(ada, "24-reach");
      await ada.setViewportSize({ width: 390, height: 844 });
      await reach.scrollIntoViewIfNeeded();
      await shot(ada, "24-reach-phone");
      await ada.setViewportSize({ width: 1280, height: 800 });
      await ada.keyboard.press("Escape");
      expect(link).toMatch(new RegExp(`/friend#ada\\.[\\w-]{43}$`));
      await adds(ben, link);
      await expect(ben.getByText(/^This link doesn't match the key /)).toBeVisible({ timeout: 30_000 });
      await shot(ben, "24-link-refused");
      await expect(ben.getByRole("region", { name: "Sent requests" })).toHaveCount(0);

      // From the true home, both go.
      await ben.context().unroute(lookup);
      await adds(ben, link);
      await expect(ben.getByRole("region", { name: "Sent requests" })).toBeVisible({ timeout: 30_000 });
      await accepts(ada, "Ben");
      await befriended(ben, "Ada");
      await expect(twoKeys(ben)).toHaveCount(0);

      // It lies again later, and is told of by itself.
      await lies();
      await adds(ben, address);
      await asks.getByRole("button", { name: "Cancel" }).click({ timeout: 30_000 });
      await expect(twoKeys(ben)).toContainText(`Your friend Ada is still the one you added, and nothing was changed. But ${a.host} now gives another key for ${address}: someone may be posing as Ada.`, { timeout: 30_000 });
      await shot(ben, "24-notice");
      await twoKeys(ben).getByRole("button", { name: "Verify…" }).click();
      const which = ben.getByRole("dialog", { name: "Which one is Ada?" });
      await expect(which.locator(".safety-number")).toHaveCount(2);
      const [mine, theirs] = await which.locator(".safety-number").allTextContents();
      expect(mine).not.toBe(theirs);
      await shot(ben, "24-verify");
      await which.getByRole("button", { name: "It's this one" }).first().click();
      await expect(which).toContainText(`${a.host} isn't telling the truth about them.`);
      await ben.setViewportSize({ width: 390, height: 844 });
      await shot(ben, "24-verify-phone");
      await which.getByRole("button", { name: "Done" }).click();
      await expect(twoKeys(ben)).toHaveCount(0);

      // Opened where nobody is signed in, the link says how to use it.
      const guest = await a.person(true);
      await guest.goto(link.replace(/^http:\/\/[^/]+/, a.origin));
      await expect(guest.getByRole("heading", { name: `Add ${address} as a friend` })).toBeVisible();
      await shot(guest, "24-link-opened");
      void b;
    });
  } finally {
    await posing.stop();
  }
});

test("a group goes on while its owner is away for nine days, once each person said so", async ({ browser }) => {
  test.setTimeout(420_000);
  const server = new Server(browser, "away", PORT + 320);
  try {
    await server.start();
    const ada = await server.founded("Book club", "Ada");
    const invite = await inviteOf(ada);
    const names = ["Ben", "Cleo", "Dan", "Eve"];
    const people = await Promise.all(names.map((name, i) => server.joined(invite, "Book club", name, i === 0)));
    for (const name of names) await adds(ada, `${name.toLowerCase()}@${server.host}`);
    await Promise.all(people.map((p) => accepts(p, "Ada")));
    for (const name of names) await befriended(ada, name);
    const groups: [string, number][] = [["Two", 1], ["Three", 2], ["Five", 4]];
    for (const [group, n] of groups) {
      await ada.getByRole("button", { name: "Start a group" }).click();
      const dialog = ada.getByRole("dialog", { name: "Start a group" });
      await dialog.getByLabel("Group name").fill(group);
      for (const name of names.slice(0, n)) await dialog.getByLabel(name).check();
      await dialog.getByRole("button", { name: "Start group" }).click();
      await expect(dialog).toHaveCount(0, { timeout: 30_000 });
      const field = ada.getByRole("textbox", { name: `Message ${group}` });
      await field.fill(`welcome to ${group}`);
      await field.press("Enter");
      await expect(said(ada, `welcome to ${group}`).first()).toBeVisible({ timeout: 30_000 });
    }
    const opens = async (page: Page, group: string) => {
      await goHome(page);
      const list = page.getByRole("button", { name: "Conversations", exact: true });
      if (await list.isVisible()) await list.click();
      await page.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: new RegExp(`^${group}`) }).click({ timeout: 60_000 });
    };
    for (const [group, n] of groups) {
      for (const p of people.slice(0, n)) {
        await opens(p, group);
        await expect(said(p, `welcome to ${group}`).first()).toBeVisible({ timeout: 60_000 });
      }
    }

    await ada.goto("about:blank");
    await server.ahead(9 * DAY);
    await Promise.all(people.map((p) => ahead(p, 9 * DAY)));
    const writes = async (page: Page, group: string, text: string) => {
      const field = page.getByRole("textbox", { name: `Message ${group}` });
      await field.fill(text);
      await field.press("Enter");
    };
    const asks = (page: Page) => page.getByRole("button", { name: "Send anyway" });
    const [ben, cleo] = people;

    // Only he and the owner are there: nobody could have been removed.
    await opens(ben, "Two");
    await writes(ben, "Two", "still here");
    await expect(said(ben, "still here").first()).toBeVisible({ timeout: 30_000 });
    await expect(asks(ben)).toHaveCount(0);

    for (const [group, n] of groups.slice(1)) {
      const here = people.slice(0, n);
      for (const [i, page] of here.entries()) {
        await opens(page, group);
        await writes(page, group, `${names[i]} in ${group}`);
        await expect(asks(page)).toBeVisible({ timeout: 30_000 });
        if (i < 2) await shot(page, `3-asked-${group}-${names[i]}`);
        await asks(page).click();
        await expect(asks(page)).toHaveCount(0);
        // Asked once: the next goes by itself.
        await writes(page, group, `${names[i]} again in ${group}`);
      }
      for (const page of here) {
        for (const [i] of here.entries()) await expect(said(page, `${names[i]} again in ${group}`).first()).toBeVisible({ timeout: 60_000 });
        await expect(asks(page)).toHaveCount(0);
      }
    }
    await shot(cleo, "3-went-on");

    // Whoever chose never to send meanwhile isn't asked: it waits.
    const eve = people[3];
    await chooses(eve, "ownerAway");
    await expect(eve.getByText(/What you write here waits until Ada is back, as you chose in your settings\./)).toBeVisible();
    await writes(eve, "Five", "for later");
    await expect(eve.locator(".message", { hasText: "for later" })).toBeVisible();
    await expect(asks(eve)).toHaveCount(0);
    await shot(eve, "3-strict");
    await writes(cleo, "Five", "and Cleo goes on");
    await expect(said(eve, "and Cleo goes on").first()).toBeVisible({ timeout: 30_000 });
    await expect(said(eve, "for later")).toHaveCount(0);
    await expect(said(cleo, "for later")).toHaveCount(0);
  } finally {
    await server.stop();
  }
});

/// Opens the app on `page` again, whose question about who in charge was seen
/// never reaches the server.
async function unanswered(page: Page) {
  await page.context().route(ENGINE, async (route) => {
    const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z0-9]+\.localhost:/, "//127.0.0.1:") });
    const headers = { ...response.headers() };
    for (const h of ["content-encoding", "content-length"]) delete headers[h];
    // GetAttestations: field 25, empty, the last of its frame.
    const lost = `(()=>{const send=WebSocket.prototype.send;WebSocket.prototype.send=function(d){const b=d instanceof Uint8Array?d.slice(-3):[];if(b[0]===202&&b[1]===1&&b[2]===0)return;return send.call(this,d)};})();`;
    await route.fulfill({ status: response.status(), headers, body: lost + (await response.text()) });
  });
  await page.reload();
}

test("a message says that the server doesn't answer, can be removed, and counts at signing out", async ({ browser }) => {
  test.setTimeout(240_000);
  const server = new Server(browser, "mute", PORT + 390);
  try {
    await server.start();
    const ada = await server.founded("Book club", "Ada");
    const ben = await server.joined(await inviteOf(ada), "Book club", "Ben");
    await adds(ada, `ben@${server.host}`);
    await accepts(ben, "Ada");
    await befriended(ada, "Ben");
    await ada.getByRole("button", { name: "Start a group" }).click();
    const start = ada.getByRole("dialog", { name: "Start a group" });
    await start.getByLabel("Group name").fill("Two");
    await start.getByLabel("Ben").check();
    await start.getByRole("button", { name: "Start group" }).click();
    await expect(start).toHaveCount(0, { timeout: 30_000 });
    const field = (page: Page) => page.getByRole("textbox", { name: "Message Two" });
    await field(ada).fill("welcome");
    await field(ada).press("Enter");
    const opens = async () => {
      await goHome(ben);
      await ben.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Two/ }).click({ timeout: 60_000 });
      await expect(said(ben, "welcome").first()).toBeVisible({ timeout: 60_000 });
    };
    await opens();

    await unanswered(ben);
    await opens();
    for (const text of ["never mind", "this one"]) {
      await field(ben).fill(text);
      await field(ben).press("Enter");
    }
    const row = (text: string) => ben.locator(".message", { hasText: text });
    for (const text of ["never mind", "this one"]) await expect(row(text).getByText("Not sent yet: waiting for the server to answer")).toBeVisible({ timeout: 30_000 });
    await shot(ben, "3-no-answer");
    await ben.setViewportSize({ width: 390, height: 844 });
    await shot(ben, "3-no-answer-phone");
    await ben.setViewportSize({ width: 1280, height: 800 });
    await row("never mind").getByRole("button", { name: "Remove" }).click();
    await expect(row("never mind")).toHaveCount(0);

    await ben.getByRole("button", { name: "Settings", exact: true }).click();
    await ben.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Account" }).click();
    await ben.getByRole("button", { name: "Sign out of this device…" }).first().click();
    await expect(ben.getByRole("dialog", { name: "Sign out of this device?" }).getByText("1 message you wrote hasn't been sent, and is deleted too.")).toBeVisible();

    // Answered again, it goes by itself, and what was removed doesn't.
    await ben.context().unroute(ENGINE);
    await ben.reload();
    await expect(said(ada, "this one").first()).toBeVisible({ timeout: 60_000 });
    await expect(said(ada, "never mind")).toHaveCount(0);
    await opens();
    await expect(said(ben, "this one")).toBeVisible();
    await expect(row("never mind")).toHaveCount(0);
  } finally {
    await server.stop();
  }
});

test("nothing is said of an owner away for a day, of the server of a chat across servers, or of saved lists after a sign-in", async ({ browser }) => {
  test.setTimeout(300_000);
  await twoServers(browser, "calm", 330, async (a, b, ada, ben) => {
    await adds(ada, `ben@${b.host}`);
    await accepts(ben, "Ada");
    await befriended(ada, "Ben");
    await ada.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click();
    const field = ada.getByRole("textbox", { name: "Message Ben" });
    await field.fill("hello across");
    await field.press("Enter");
    await expect(said(ada, "hello across").first()).toBeVisible({ timeout: 30_000 });
    await expect(ada.getByRole("region", { name: "Conversation's server" })).toHaveCount(0);
    await shot(ada, "4-across-servers");
    await ada.getByRole("button", { name: "Conversation details" }).click();
    await expect(ada.getByRole("dialog").getByRole("region", { name: "Conversation's server" })).toBeVisible();
    await shot(ada, "4-details");
    await ada.keyboard.press("Escape");

    // A new device after an ordinary sign-in, a second one to the account.
    const code = await accountCode(ada);
    const phone = await a.person(true);
    await phone.goto(a.origin);
    await phone.getByLabel(/^(User ?name|Address|Your name here)/i).fill("ada");
    await phone.getByLabel("Password", { exact: true }).fill(PASSWORD);
    await signInCode(phone, code);
    await phone.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(phone.getByRole("button", { name: "Channels" }).or(box(phone)).first()).toBeVisible({ timeout: 60_000 });
    await expect(phone.getByRole("region", { name: "Your saved lists" })).toHaveCount(0);
    await shot(phone, "4-signed-in");

    // Ada's devices are closed for 25 hours.
    await Promise.all([ada.goto("about:blank"), phone.goto("about:blank")]);
    await a.ahead(25 * 3600 * 1000);
    await ahead(ben, 25 * 3600 * 1000);
    await ben.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Book club/ }).click();
    await says(ben, "a day later");
    await expect(ben.getByText(/seen since|hasn't shown recent activity/)).toHaveCount(0);
    await shot(ben, "4-a-day-later");
  });
});

test("somebody who took a friend's address is found out by the community, and only by whom it matters to", async ({ browser }) => {
  test.setTimeout(420_000);
  const a = new Server(browser, "tella", PORT + 340);
  const b = new Server(browser, "tellb", PORT + 341);
  // It says it is Ada's home, and has an Ada of its own.
  const posing = new Server(browser, "tellposing", PORT + 342, "tella");
  a.others = b.others = [a, b];
  posing.others = [posing, b];
  try {
    await Promise.all([a.start(), b.start(), posing.start()]);
    const [ada, ben, eve] = await Promise.all([a.founded("Book club", "Ada"), b.founded("Bens place", "Ben"), posing.founded("Book club", "Ada")]);
    const invite = await inviteOf(ada);
    const cleo = await a.joined(invite, "Book club", "Cleo");
    await adds(cleo, `ben@${b.host}`);
    await accepts(ben, "Cleo");
    await befriended(cleo, "Ben");

    // Ben, who doesn't know Ada yet, is lied to about her, and accepts Eve.
    const address = `ada@${a.host}`;
    const lie = Buffer.from(await (await fetch(`http://127.0.0.1:${PORT + 342}/.well-known/moose/id/ada`)).arrayBuffer());
    const lookup = asksFor("ada", a);
    await ben.context().route(lookup, (route) => route.fulfill({ status: 200, contentType: "application/x-protobuf", headers: { "access-control-allow-origin": "*" }, body: lie }));
    await adds(eve, `ben@${b.host}`);
    await accepts(ben, "Ada");
    await expect(ben.getByRole("region", { name: "Your friends" }).locator("li", { hasText: "Ada" })).toBeVisible({ timeout: 30_000 });
    await expect(twoKeys(ben)).toHaveCount(0);

    // In Book club he meets the true Ada, whose own device signed who she is.
    await comes(ben, invite, "Book club");
    await says(ada, "hello from Ada");
    await says(ben, "hello from Ben");
    await expect(twoKeys(ben)).toContainText(`Your friend Ada is still the one you added, and nothing was changed. But someone called Ada in Book club says they are ${address}, with another key: someone may be posing as Ada.`, { timeout: 60_000 });

    // Cleo knows neither. She meets the false one in Ben's place, and is asked
    // once she is about to verify one of them. Nothing tells her that Ben
    // knows Ada.
    await ben.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Bens place/ }).click();
    const place = await inviteOf(ben);
    await comes(eve, place, "Bens place");
    await says(eve, "hello from the other one");
    await comes(cleo, place, "Bens place");
    await says(eve, "are you there, Cleo?");
    await expect(said(cleo, "are you there, Cleo?")).toBeVisible({ timeout: 60_000 });
    // Longer than between two of her app's comparisons.
    await cleo.waitForTimeout(12_000);
    await expect(twoKeys(cleo)).toHaveCount(0);
    await cardOf(cleo, /Ada/);
    await cleo.getByRole("button", { name: "Verify…" }).click();
    await expect(cleo.getByRole("dialog", { name: "Verify Ada" }).locator(".safety-number")).toBeVisible();
    await cleo.keyboard.press("Escape");
    if (await cleo.getByRole("dialog").count()) await cleo.keyboard.press("Escape");
    await expect(twoKeys(cleo)).toContainText(`The Ada you know is still the same, and nothing was changed. But someone called Ada in Book club says they are ${address}, with another key: someone may be posing as Ada.`, { timeout: 30_000 });
    await shot(cleo, "24-verifying");
    await cleo.setViewportSize({ width: 390, height: 844 });
    await shot(cleo, "24-verifying-phone");

    // Asked, Ada reads out the number Book club shows.
    await ben.context().unroute(lookup);
    await twoKeys(ben).getByRole("button", { name: "Verify…" }).click();
    const which = ben.getByRole("dialog", { name: "Which one is Ada?" });
    await which.getByRole("button", { name: "It's this one" }).nth(1).click();
    await expect(which).toContainText("Your friend entry isn't Ada");
    await shot(ben, "24-wrong-friend");
    await which.getByRole("button", { name: "Add Ada again" }).click({ timeout: 30_000 });
    await expect(which).toHaveCount(0, { timeout: 30_000 });
    await friendsOf(ben);
    await expect(ben.getByRole("region", { name: "Your friends" }).locator("li", { hasText: "Ada" })).toHaveCount(0);
    await accepts(ada, "Ben");
    await befriended(ben, "Ada");
    await expect(twoKeys(ben)).toHaveCount(0);
  } finally {
    await Promise.all([a.stop(), b.stop(), posing.stop()]);
  }
});

/// Shows `page`'s person their recovery key, and reads it.
async function recoveryOf(page: Page): Promise<string> {
  await settingsAt(page, "Privacy and security");
  await page.getByRole("button", { name: "Save recovery key…" }).click();
  const key = page.getByRole("dialog", { name: "Save your recovery key" });
  const recovery = (await key.locator("code.recovery-key").textContent())!.trim();
  await key.getByRole("button", { name: "Later" }).click();
  await page.getByRole("dialog", { name: "Settings", exact: true }).getByRole("button", { name: /^Close/ }).click();
  return recovery;
}

const settingsAt = async (page: Page, part: string) => {
  await page.getByRole("button", { name: "Settings", exact: true }).or(page.getByRole("button", { name: /^Your status and settings/ })).first().click();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await settings.getByRole("button", { name: part, exact: true }).click();
  return settings;
};

async function changesKeys(page: Page, recovery: string, password: string) {
  const settings = await settingsAt(page, "Privacy and security");
  await settings.getByRole("button", { name: "Change keys…" }).click();
  const dialog = page.getByRole("dialog", { name: "Change keys" });
  await dialog.getByLabel("New password").fill(password);
  await dialog.getByLabel("Recovery key").fill(recovery);
  await dialog.getByRole("button", { name: "Change keys" }).click();
  await expect(dialog).toHaveCount(0, { timeout: 60_000 });
  await page.keyboard.press("Escape");
}

/// Hands the account over to the server chosen in `dialog`, "Move home", and
/// answers its page there.
async function moveHome(dialog: Locator): Promise<Page> {
  const page = dialog.page();
  await dialog.getByRole("button", { name: "Make this my home" }).click();
  const agreeing = page.getByRole("dialog", { name: /^Make .* your home\?$/ });
  await agreeing.getByLabel("Your password").fill(PASSWORD);
  await agreeing.getByRole("button", { name: "Next" }).click();
  const [moving] = await Promise.all([
    page.context().waitForEvent("page"),
    agreeing.getByRole("button", { name: "Hand over my account" }).click(),
  ]);
  await moving.getByRole("button", { name: "Move it here" }).click();
  return moving;
}

const changed = (page: Page) => page.getByRole("status").filter({ hasText: "Ada's safety number changed" });

test("someone verified who changes keys twice is asked about each time, also where the app was closed meanwhile", async ({ browser }) => {
  test.setTimeout(300_000);
  // From another server she takes part under a key made for the community, and
  // only her profile says who stands behind it.
  await twoServers(browser, "twice", 360, async (_a, server, ada, ben) => {
    await ben.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Bens place/ }).click();
    const invite = await inviteOf(ben);
    const cleo = await server.joined(invite, "Bens place", "Cleo");
    await comes(ada, invite, "Bens place");
    await says(ada, "hello from Ada");
    const card = (page: Page) => page.getByRole("dialog").last();
    for (const page of [ben, cleo]) {
      await expect(said(page, "hello from Ada")).toBeVisible({ timeout: 30_000 });
      await cardOf(page, /Ada/);
      await page.getByRole("button", { name: "Verify…" }).click();
      await page.getByRole("dialog", { name: "Verify Ada" }).getByRole("button", { name: "Mark as verified" }).click();
      // Shown once it is kept, which a reload mustn't come before.
      await expect(page.getByText("You verified Ada.")).toBeVisible();
      await page.reload();
      await expect(box(page)).toBeVisible({ timeout: 60_000 });
    }
    await cleo.goto("about:blank");

    await passkeys(ada);
    const recovery = await recoveryOf(ada);
    for (const [i, word] of ["first", "second"].entries()) {
      await changesKeys(ada, recovery, `staple horse battery ${i}`);
      await opens(ada, "Bens place");
      await says(ada, `after the ${word} change`);
      await expect(said(ben, `after the ${word} change`)).toBeVisible({ timeout: 60_000 });
      await cardOf(ben, /Ada/);
      await expect(card(ben).getByText(/safety number changed/)).toBeVisible({ timeout: 30_000 });
      await ben.keyboard.press("Escape");
    }
    await cleo.goto(server.origin);
    await expect(said(cleo, "after the second change")).toBeVisible({ timeout: 60_000 });
    await cardOf(cleo, /Ada/);
    await expect(card(cleo).getByText(/safety number changed/)).toBeVisible({ timeout: 30_000 });
    await shot(cleo, "2-changed-twice");
  });
});

test("someone verified is asked about too where the key they take part under stayed as they changed theirs", async ({ browser }) => {
  test.setTimeout(240_000);
  await twoServers(browser, "stay", 390, async (_a, server, ada, ben) => {
    await ben.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Bens place/ }).click();
    const invite = await inviteOf(ben);
    // In no other community with her, whose log would tell.
    const cleo = await server.joined(invite, "Bens place", "Cleo");
    await comes(ada, invite, "Bens place");
    await says(ada, "hello from Ada");
    await expect(said(cleo, "hello from Ada")).toBeVisible({ timeout: 30_000 });
    await cardOf(cleo, /Ada/);
    await cleo.getByRole("button", { name: "Verify…" }).click();
    await cleo.getByRole("dialog", { name: "Verify Ada" }).getByRole("button", { name: "Mark as verified" }).click();
    await expect(cleo.getByText("You verified Ada.")).toBeVisible();
    await cleo.reload();
    await expect(box(cleo)).toBeVisible({ timeout: 60_000 });

    // As where it is sealed to a recovery key she no longer has.
    await ada.route(/\/assets\/worker-[\w-]+\.js$/, async (route) => {
      const response = await route.fetch({ url: route.request().url().replace("staya.localhost", "127.0.0.1") });
      const body = await response.text();
      expect(body).toContain(".rotate_member(");
      await route.fulfill({ response, body: body.replaceAll(".rotate_member(", ".opens_nothing(") });
    });
    await ada.reload();
    await expect(box(ada)).toBeVisible({ timeout: 60_000 });
    await passkeys(ada);
    const recovery = await recoveryOf(ada);
    await changesKeys(ada, recovery, "staple horse battery");
    await opens(ada, "Bens place");
    await says(ada, "after the change");
    await expect(said(cleo, "after the change")).toBeVisible({ timeout: 60_000 });
    await cardOf(cleo, /Ada/);
    await expect(cleo.getByRole("dialog").last().getByText(/safety number changed/)).toBeVisible({ timeout: 30_000 });
    // There, and only there, leaving and joining again brings another key.
    const keyOf = () => ben.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /^Ada/ }).getAttribute("data-member");
    const stays = ada.getByText("Changing your keys doesn't lock a lost device out of Bens place");
    const before = await keyOf();
    expect(before).toBeTruthy();
    await settingsAt(ada, "Privacy and security");
    await expect(stays).toBeVisible();
    await ada.getByRole("dialog", { name: "Settings", exact: true }).getByRole("button", { name: /^Close/ }).click();
    await ada.getByRole("button", { name: "Community settings" }).click();
    await ada.getByRole("button", { name: "Leave Bens place" }).click();
    await ada.getByRole("alertdialog").getByRole("button", { name: /^Leave/ }).click();
    await expect(ben.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /^Ada/ })).toHaveCount(0, { timeout: 30_000 });
    await comes(ada, invite, "Bens place");
    await says(ada, "back again");
    await expect(said(ben, "back again")).toBeVisible({ timeout: 60_000 });
    await expect.poll(keyOf).not.toBe(before);
    expect(await keyOf()).toBeTruthy();
    await settingsAt(ada, "Privacy and security");
    await expect(ada.getByRole("button", { name: "Change keys…" })).toBeVisible();
    await expect(stays).toHaveCount(0);
  });
});

test("a friend who moved home and then changed keys while the app was closed is followed", async ({ browser }) => {
  test.setTimeout(300_000);
  await twoServers(browser, "gone", 370, async (_a, b, ada, ben) => {
    // Ada is a member at Ben's server, where she moves.
    await ben.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Bens place/ }).click();
    const invite = await inviteOf(ben);
    await comes(ada, invite, "Bens place");
    await says(ada, "hello from Ada");
    // Cleo stays, whose app hands the channels on to Ada's new keys.
    await b.joined(invite, "Bens place", "Cleo");
    await adds(ada, `ben@${b.host}`);
    await accepts(ben, "Ada");
    await befriended(ben, "Ada");
    await befriended(ada, "Ben");
    const recovery = await recoveryOf(ada);
    await ben.goto("about:blank");

    await (await settingsAt(ada, "Account")).getByRole("button", { name: "Move home…" }).click();
    const moving = await moveHome(ada.getByRole("dialog", { name: "Move home" }));
    await moving.getByLabel("Choose a password").fill("correct horse battery staple");
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Bens place" })).toBeVisible({ timeout: 60_000 });
    await expect(ada.getByRole("dialog", { name: "Move home" }).getByRole("status")).toContainText(`It's ada@${b.host} now.`, { timeout: 30_000 });
    await passkeys(moving);
    await changesKeys(moving, recovery, "staple horse battery");
    await opens(moving, "Bens place");
    await says(moving, "moved, with new keys");

    await ben.goto(b.origin);
    await friendsOf(ben);
    const friend = ben.getByRole("region", { name: "Your friends" }).locator("li", { hasText: "Ada" });
    await expect(friend).toContainText(`ada@${b.host}`, { timeout: 90_000 });
    await expect(friend).toHaveCount(1);
    await expect(twoKeys(ben)).toHaveCount(0);
    await friend.getByRole("button", { name: "Message" }).click();
    await expect(changed(ben)).toBeVisible();
    await shot(ben, "24-moved-and-changed");
  });
});

type Follow = { old: string; next: string; at: number };
type Account = { friends: { identity: string; address: string }[]; follows?: Follow[] };

/// The account `page`'s browser keeps, with `follows` put in it first where
/// they are given.
function accountOf(page: Page, follows?: Follow[]): Promise<Account> {
  return page.evaluate(async (follows) => {
    const done = <T,>(r: IDBRequest<T>) =>
      new Promise<T>((resolve, reject) => {
        r.onsuccess = () => resolve(r.result);
        r.onerror = () => reject(r.error);
      });
    const db = await done(indexedDB.open("moose"));
    const kv = (mode?: IDBTransactionMode) => db.transaction("kv", mode).objectStore("kv");
    const key = (await done(kv().get("key"))) as CryptoKey;
    const sealed = (await done(kv().get("account"))) as { iv: BufferSource; data: ArrayBuffer };
    const account = JSON.parse(new TextDecoder().decode(await crypto.subtle.decrypt({ name: "AES-GCM", iv: sealed.iv }, key, sealed.data)));
    if (follows) {
      account.follows = follows;
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new TextEncoder().encode(JSON.stringify(account)));
      await done(kv("readwrite").put({ iv, data }, "account"));
    }
    db.close();
    return account as Account;
  }, follows);
}

test("a key that a community and a home give a friend, but not their recovery key, never reaches the inbox, and is asked about for a month at most", async ({ browser }) => {
  test.setTimeout(300_000);
  const posing = new Server(browser, "kepposing", PORT + 382, "kepa");
  try {
    await posing.start();
    await twoServers(browser, "kep", 380, async (a, b, ada, ben) => {
      await adds(ben, `ada@${a.host}`);
      await accepts(ada, "Ben");
      await befriended(ben, "Ada");
      // Another Ada, whose key a friend of theirs knows.
      const other = await posing.founded("Book club", "Ada");
      const zoe = await posing.joined(await inviteOf(other), "Book club", "Zoe");
      await adds(zoe, `ada@${a.host}`);
      await accepts(other, "Zoe");
      await befriended(zoe, "Ada");
      const next = (await accountOf(zoe)).friends[0].identity;
      const lie = Buffer.from(await (await fetch(`http://127.0.0.1:${PORT + 382}/.well-known/moose/id/ada`)).arrayBuffer());

      const friends = () => accountOf(ben).then((s) => s.friends.map((f) => f.identity));
      const [old] = await friends();
      expect(next).not.toBe(old);
      await ben.context().route(asksFor("ada", a), (route) => route.fulfill({ status: 200, contentType: "application/x-protobuf", headers: { "access-control-allow-origin": "*" }, body: lie }));
      const letIn: string[] = [];
      await ben.context().route((url) => url.pathname.includes("/v1/inbox/contacts/"), (route) => {
        if (route.request().method() === "PUT") letIn.push(route.request().url());
        return route.continue();
      });
      const from = async (at: number) => {
        await ben.goto(`${b.origin}/healthz`);
        await accountOf(ben, [{ old, next, at }]);
        await ben.goto(b.origin);
      };
      await from(Date.now());
      await expect(twoKeys(ben)).toBeVisible({ timeout: 60_000 });
      // Longer than it takes to follow one.
      await ben.waitForTimeout(5_000);
      expect(letIn).toEqual([]);
      expect(await friends()).toEqual([old]);
      expect((await accountOf(ben)).follows).toHaveLength(1);

      await from(Date.now() - 31 * DAY);
      await expect.poll(async () => (await accountOf(ben)).follows, { timeout: 60_000 }).toEqual([]);
      expect(letIn).toEqual([]);
      expect(await friends()).toEqual([old]);
    });
  } finally {
    await posing.stop();
  }
});

test("a friend's changed keys hold messages back only for whoever chose so for every friend", async ({ browser }) => {
  test.setTimeout(240_000);
  const server = new Server(browser, "strict", PORT + 350);
  try {
    await server.start();
    const ada = await server.founded("Book club", "Ada");
    const invite = await inviteOf(ada);
    const [ben, cleo] = await Promise.all(["Ben", "Cleo"].map((name) => server.joined(invite, "Book club", name)));
    for (const name of ["ben", "cleo"]) await adds(ada, `${name}@${server.host}`);
    for (const page of [ben, cleo]) {
      await accepts(page, "Ada");
      await befriended(page, "Ada");
      await page.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click();
      await expect(page.getByRole("textbox", { name: "Message Ada" })).toBeEnabled();
    }
    await chooses(ben, "anyKeyChange");

    await passkeys(ada);
    await changesKeys(ada, await recoveryOf(ada), "staple horse battery");

    await expect(changed(ben)).toBeVisible({ timeout: 60_000 });
    await expect(ben.getByRole("textbox", { name: "Message Ada" })).toBeDisabled();
    await shot(ben, "strict-key-change");
    await expect(changed(cleo)).toBeVisible({ timeout: 60_000 });
    await expect(cleo.getByRole("textbox", { name: "Message Ada" })).toBeEnabled();
    await changed(ben).getByRole("button", { name: "Continue" }).click();
    await expect(ben.getByRole("textbox", { name: "Message Ada" })).toBeEnabled();
  } finally {
    await server.stop();
  }
});
