// Whom a person can trust, and what they are told of it: two servers and the
// people on them, started here beside the usual ones.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";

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
  ) {
    this.host = `${name}.localhost`;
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
    await expect.poll(up, { timeout: 30_000 }).toBe(true);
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
      phone ? { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true } : { viewport: { width: 1280, height: 800 } },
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
  await page.getByRole("dialog", { name: `Join ${community}` }).getByRole("button", { name: `Join ${community}` }).click();
  await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 60_000 });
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
    await cardOf(ada, /^Member /);
    const card = ada.getByRole("dialog").last();
    await expect(card.getByText("You can verify them once they have written here")).toBeVisible();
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
    await ada.reload();
    await ada.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Book club/ }).click();
    await cardOf(ada, /Ben/);
    await expect(ada.getByRole("dialog").last().getByText("You made sure it's really Ben you're writing to.")).toBeVisible();
    await shot(ada, "2-verified");
  });
});
