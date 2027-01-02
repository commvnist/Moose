// What the app promises as a whole: a friend is in with a few taps, a quiet
// month stays quiet, and a server that lies is still told of. Two servers and
// the people on them, started here beside the usual ones.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { expect, test, type Browser, type BrowserContext, type Locator, type Page, type Route } from "@playwright/test";
import { PORT } from "../playwright.config";
import { MOBILE, NAMED } from "./engine";
import { accountCode, signInCode } from "./settings";

const PASSWORD = "purple kettle runs north";
const DAY = 24 * 3600 * 1000;
const ANDROID = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

/// Whatever the app puts before somebody without being asked.
const NOTICES = ".banner, .notice, section.setup, dialog[open], [role=dialog], [role=alertdialog]";
/// While a page connects, it says so for a moment.
const CONNECTING = /^(You're offline\.|Connecting…|Loading…)/;

const urlOf = (db: string) => `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${db}`;

/// A notice shown to somebody: over the app, or in the chat called `at`.
type Told = { who: string; day: number; text: string; at: string; beside: string };

/// Servers on one clock, and what their people were told.
class World {
  day = 0;
  watching = false;
  readonly told: Told[] = [];
  readonly servers: Server[] = [];

  constructor(readonly browser: Browser) {}

  async server(name: string, port: number, posing = name): Promise<Server> {
    const server = new Server(this, name, PORT + port, posing);
    if (posing === name) this.servers.push(server);
    return server;
  }

  /// Everybody closes the app, and `day` days have passed since the start.
  async goTo(day: number) {
    for (const s of this.servers) for (const c of s.contexts) for (const p of c.pages()) await p.goto("about:blank");
    this.day = day;
    await Promise.all(this.servers.map((s) => s.restart()));
  }

  async end() {
    await Promise.all(this.servers.map((s) => s.stop()));
  }
}

class Server {
  readonly contexts: BrowserContext[] = [];
  private process: ChildProcess | undefined;
  readonly origin: string;
  readonly host: string;
  private readonly db: string;
  /// Its own copy of the app's files, which an update changes.
  private readonly app: string;

  constructor(
    private readonly world: World,
    name: string,
    readonly port: number,
    /// The name it says it has, where that is another server's.
    posing: string,
  ) {
    this.host = `${posing}.localhost`;
    this.origin = `http://${this.host}:${port}`;
    this.db = `seamless_${name}`;
    this.app = `${tmpdir()}/seamless_app_${name}`;
  }

  private env(): NodeJS.ProcessEnv {
    const media = `${tmpdir()}/seamless_media_${this.db}`;
    mkdirSync(media, { recursive: true });
    return {
      ...process.env,
      MOOSE_DATABASE_URL: urlOf(this.db),
      MOOSE_DOMAIN: this.host,
      MOOSE_LISTEN: `127.0.0.1:${this.port}`,
      MOOSE_WEB_ORIGIN: this.origin,
      MOOSE_WEB_DIR: this.app,
      MOOSE_MEDIA_DIR: media,
    };
  }

  async start() {
    rmSync(this.app, { recursive: true, force: true });
    cpSync("dist", this.app, { recursive: true });
    execFileSync("psql", [process.env.MOOSE_TEST_DATABASE_URL!, "-qc", `DROP DATABASE IF EXISTS ${this.db} WITH (FORCE)`, "-c", `CREATE DATABASE ${this.db}`]);
    await this.run();
  }

  private async run() {
    const env = this.env();
    if (this.world.day > 0) env.LD_PRELOAD = clockAhead(this.world.day * DAY);
    this.process = spawn("../target/debug/moosed", ["serve"], { env, stdio: "ignore" });
    const up = () => fetch(`http://127.0.0.1:${this.port}/healthz`).then((r) => r.ok, () => false);
    await expect.poll(up, { timeout: 30_000, intervals: [25, 50, 100] }).toBe(true);
  }

  private async halt() {
    const gone = new Promise((done) => this.process!.once("exit", done));
    this.process!.kill();
    await gone;
  }

  async restart() {
    await this.halt();
    await this.run();
  }

  async stop() {
    for (const c of this.contexts) await c.close().catch(() => {});
    if (this.process?.exitCode === null) await this.halt();
    rmSync(this.app, { recursive: true, force: true });
  }

  /// The next release: the app's scripts under new names, the old ones gone.
  update() {
    const names = readdirSync(`${this.app}/assets`).filter((f) => /^(index|worker)-[\w-]+\.js$/.test(f));
    expect(names.length).toBeGreaterThan(1);
    const next = (text: string) => names.reduce((t, name) => t.replaceAll(name, name.replace(/-[\w-]+\.js$/, "-nextrelease.js")), text);
    for (const file of readdirSync(this.app, { recursive: true, encoding: "utf8" })) {
      const path = `${this.app}/${file}`;
      // Made of the files as they were.
      if (/\.(br|gz|zst)$/.test(file)) rmSync(path);
      else if (/\.(js|html)$/.test(file)) writeFileSync(path, next(readFileSync(path, "utf8")));
    }
    for (const name of names) renameSync(`${this.app}/assets/${name}`, `${this.app}/assets/${next(name)}`);
  }

  sql(query: string): string {
    return execFileSync("psql", [urlOf(this.db), "-tAc", query]).toString().trim();
  }

  async person(who: string, { phone = false, lies = false } = {}): Promise<Page> {
    const context = await this.world.browser.newContext(
      phone ? { viewport: { width: 390, height: 844 }, isMobile: MOBILE, hasTouch: true, userAgent: ANDROID } : { viewport: { width: 1280, height: 800 }, ...NAMED },
    );
    this.contexts.push(context);
    for (const s of this.world.servers) {
      await context.route((url) => url.host === s.host, (route) => route.continue({ url: route.request().url().replace(`http://${s.host}/`, `${s.origin}/`) }));
    }
    // The scripts whose clock decides what is shown run on the world's.
    await context.route(/\/assets\/(index|worker)-[\w-]+\.js$/, async (route) => {
      const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z0-9]+\.localhost:/, "//127.0.0.1:") });
      const headers = { ...response.headers() };
      for (const h of ["content-encoding", "content-length"]) delete headers[h];
      const before = lies && /\/worker-/.test(route.request().url()) ? HIDING_SERVER : "";
      await route.fulfill({ status: response.status(), headers, body: `${before}(()=>{const n=Date.now.bind(Date);Date.now=()=>n()+${this.world.day * DAY};})();` + (await response.text()) });
    });
    await context.exposeBinding("toldOf", (_, text: string, at: string, beside: string) => {
      const { day, told, watching } = this.world;
      // Still there after a reload, it is the same one.
      const known = told.some((t) => t.who === who && t.day === day && t.text === text && t.at === at);
      if (watching && !known && !CONNECTING.test(text)) told.push({ who, day, text, at, beside });
    });
    await context.addInitScript((all) => {
      const before = new Set<string>();
      const look = () => {
        const now = [...document.querySelectorAll<HTMLElement>(all)]
          .filter((e) => e.checkVisibility() && !e.parentElement?.closest(all))
          .map((e) => ({
            text: `${e.getAttribute("aria-label") ?? ""} ${e.innerText}`.replace(/\s+/g, " ").trim(),
            at: (e.closest("main") && document.querySelector("main h1")?.textContent) || "",
          }));
        for (const { text, at } of now) {
          if (!text || before.has(at + text)) continue;
          before.add(at + text);
          const beside = now.filter((t) => t.text !== text).map((t) => t.text.slice(0, 30)).join(" + ");
          void (globalThis as unknown as { toldOf(text: string, at: string, beside: string): void }).toldOf(text, at, beside);
        }
      };
      new MutationObserver(look).observe(document, { subtree: true, childList: true, characterData: true, attributes: true });
    }, NOTICES);
    const page = await context.newPage();
    page.setDefaultTimeout(30_000);
    return page;
  }

  /// Sets this server up with a community of `name`'s.
  async founded(community: string, name: string): Promise<Page> {
    const page = await this.person(name);
    const link = execFileSync("../target/debug/moosed", ["claim-link"], { env: this.env() }).toString();
    await page.goto(`${this.origin}/claim#${/claim#(\S+)/.exec(link)![1]}`);
    await page.getByLabel("Community name").fill(community);
    await page.getByLabel("What should people call you?").fill(name);
    await page.getByLabel("Choose a password").fill(PASSWORD);
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(box(page)).toBeVisible({ timeout: 60_000 });
    return page;
  }

  async joined(invite: string, community: string, name: string, as?: { lies: boolean }): Promise<Page> {
    const page = await this.person(name, as);
    await page.goto(invite);
    await page.getByLabel("What should people call you?").fill(name);
    await page.getByLabel("Choose a password").fill(PASSWORD);
    await page.getByRole("button", { name: `Join ${community}` }).click();
    await expect(box(page)).toBeVisible({ timeout: 60_000 });
    return page;
  }
}

/// A library that has the system's clock answer `ms` ahead.
function clockAhead(ms: number): string {
  const at = `${tmpdir()}/seamless_clock_${ms}`;
  if (existsSync(`${at}.so`)) return `${at}.so`;
  writeFileSync(
    `${at}.c`,
    `#define _GNU_SOURCE
#include <time.h>
#include <unistd.h>
#include <sys/syscall.h>
int clock_gettime(clockid_t id, struct timespec *t) { int r = syscall(SYS_clock_gettime, id, t); if (!r && id == CLOCK_REALTIME) t->tv_sec += ${ms / 1000}; return r; }
`,
  );
  execFileSync("cc", ["-shared", "-fPIC", "-o", `${at}.so`, `${at}.c`]);
  return `${at}.so`;
}

/// Put before the app's worker: what the server says goes through one that
/// hides, from this device alone, the community's changes from number
/// `self.hidesFrom` on, and refuses those the device gives back
/// (`Double` in crates/server/tests/client.rs, in a browser).
const HIDING_SERVER = `(() => {
  self.hidesFrom = Infinity;
  const read = (bytes) => {
    const fields = [];
    let at = 0;
    const number = () => { let n = 0, by = 1, b; do { b = bytes[at++]; n += (b & 127) * by; by *= 128; } while (b & 128); return n; };
    while (at < bytes.length) {
      const from = at, tag = number(), no = Math.floor(tag / 8), kind = tag % 8;
      let value;
      if (kind === 0) value = number();
      else if (kind === 2) { const n = number(); value = bytes.subarray(at, at += n); }
      else at += kind === 1 ? 8 : 4;
      fields.push({ no, value, raw: bytes.subarray(from, at) });
    }
    return fields;
  };
  const varint = (n) => { const out = []; do { out.push(n % 128 + (n >= 128 ? 128 : 0)); n = Math.floor(n / 128); } while (n > 0); return out; };
  const put = (no, value) => typeof value === "number" ? [...varint(no * 8), ...varint(value)] : [...varint(no * 8 + 2), ...varint(value.length), ...value];
  const get = (fields, no) => fields.find((f) => f.no === no)?.value;
  const write = (fields) => fields.flatMap((f) => f.changed ? put(f.no, f.changed) : [...f.raw]);
  const hidden = (signed) => (get(read(get(read(signed), 1)), 1) ?? 0) >= self.hidesFrom;
  /// What the device gets of \`frame\`, or null.
  const passed = (frame) => {
    const fields = read(frame);
    if (get(fields, 4)) return frame;
    const event = get(fields, 3), response = fields.find((f) => f.no === 2);
    if (event) { const entry = get(read(event), 1); return entry && hidden(entry) ? null : frame; }
    if (!response) return frame;
    const parts = read(response.value), entries = parts.find((f) => f.no === 12);
    if (!entries) return frame;
    const kept = read(entries.value).filter((f) => f.no !== 1 || !hidden(f.value));
    for (const f of kept) {
      if (f.no !== 2) continue;
      const head = read(f.value), last = head.find((h) => h.no === 2);
      if (last?.value >= self.hidesFrom) { last.changed = self.hidesFrom - 1; f.changed = write(head); }
    }
    entries.changed = write(kept);
    response.changed = write(parts);
    return new Uint8Array(write(fields));
  };
  const Real = WebSocket;
  self.WebSocket = class extends Real {
    constructor(url, protocols) {
      super(url, protocols);
      if (!String(url).endsWith("/v1/gateway")) return;
      this.addEventListener("message", (event) => {
        if (event.ours || !(event.data instanceof ArrayBuffer) || self.hidesFrom === Infinity) return;
        const frame = new Uint8Array(event.data), left = passed(frame);
        if (left === frame) return;
        event.stopImmediatePropagation();
        if (left) this.answers(left);
      });
    }
    answers(bytes) {
      this.dispatchEvent(Object.assign(new MessageEvent("message", { data: bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.length) }), { ours: true }));
    }
    send(data) {
      if (self.hidesFrom !== Infinity && typeof data !== "string") {
        const fields = read(new Uint8Array(data.buffer ?? data, data.byteOffset ?? 0, data.byteLength));
        const entry = get(fields, 13);
        // Given back: not permitted.
        if (entry && !get(fields, 2) && get(read(entry), 3)) {
          const refusal = put(2, [...put(1, get(fields, 1)), ...put(2, put(1, 6))]);
          return void setTimeout(() => this.answers(new Uint8Array(refusal)));
        }
      }
      super.send(data);
    }
  };
})();
`;

const box = (page: Page, where = "#general") => page.getByRole("textbox", { name: `Message ${where}`, exact: true });
const said = (page: Page, text: string) => page.locator(".message:not(.pending)", { hasText: text }).first();
async function says(page: Page, text: string, where?: string) {
  await box(page, where).fill(text);
  await box(page, where).press("Enter");
  await expect(said(page, text)).toBeVisible({ timeout: 60_000 });
}

async function inviteOf(owner: Page): Promise<string> {
  await owner.getByRole("button", { name: "Invite people" }).click();
  const link = await owner.getByLabel("Community invite link").inputValue();
  await owner.getByRole("dialog").getByRole("button", { name: "Close" }).click();
  return link;
}

const rail = (page: Page, name: RegExp) => page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name });
const chats = (page: Page) => page.getByRole("navigation", { name: "Conversations" });
const opens = async (page: Page, conversation: RegExp) => {
  await rail(page, /^Home/).click();
  await chats(page).getByRole("button", { name: conversation }).click({ timeout: 60_000 });
};

async function befriend(asks: Page, address: string, accepts: Page, asker: string, name: string) {
  await opens(asks, /^Friends/);
  await asks.getByLabel("Add a friend by their address").fill(address);
  await asks.getByRole("button", { name: "Send request" }).click();
  await opens(accepts, /^Friends/);
  await accepts.getByRole("region", { name: "Friend requests" }).locator("li", { hasText: asker }).getByRole("button", { name: "Accept" }).click({ timeout: 60_000 });
  await expect(asks.getByRole("region", { name: "Your friends" }).locator("li", { hasText: name }).getByRole("button", { name: "Message" })).toBeVisible({ timeout: 60_000 });
}

/// Pictures for whoever looks at the screens, where MOOSE_SHOTS names a folder.
async function shot(page: Page, name: string) {
  if (process.env.MOOSE_SHOTS) await page.screenshot({ path: `${process.env.MOOSE_SHOTS}/seamless-${name}.png` });
}

test("an invited friend is at their first message after 2 fields and 4 taps, with nothing in between", async ({ browser }) => {
  test.setTimeout(120_000);
  const world = new World(browser);
  try {
    const a = await world.server("sa", 340);
    await a.start();
    const ada = await a.founded("Book club", "Ada");
    await says(ada, "welcome to the club");
    const invite = await inviteOf(ada);

    const ben = await a.person("Ben", { phone: true });
    // Counted by the browser: what is pressed, and what is typed in.
    await ben.addInitScript(() => {
      const did = { taps: 0, fields: new Set<string>() };
      Object.assign(globalThis, { did });
      addEventListener("click", (e) => void (e.isTrusted && (did.taps += 1)), true);
      addEventListener("input", (e) => void (e.target instanceof HTMLInputElement && did.fields.add(e.target.labels![0].innerText)), true);
    });
    const did = () =>
      ben.evaluate(() => {
        const { taps, fields } = (globalThis as unknown as { did: { taps: number; fields: Set<string> } }).did;
        return { taps, fields: fields.size };
      });
    const lines = new Set<string>();
    const reads = async () => {
      for (const line of (await ben.locator("body").innerText()).split("\n")) if (line.trim()) lines.add(line.trim());
    };
    world.watching = true;
    await ben.goto(invite);
    await expect(ben.getByRole("heading", { name: "Book club" })).toBeVisible();
    await reads();
    const types = async (field: Locator, text: string) => {
      await field.tap();
      await field.fill(text);
    };
    await types(ben.getByLabel("What should people call you?"), "Ben");
    await types(ben.getByLabel("Choose a password"), PASSWORD);
    await reads();
    await ben.getByRole("button", { name: "Join Book club" }).tap();
    await expect(box(ben)).toBeVisible({ timeout: 60_000 });
    await expect(said(ben, "welcome to the club")).toBeVisible({ timeout: 60_000 });
    await reads();
    await shot(ben, "1-in");
    await types(box(ben), "hi, it's Ben");
    expect(await did()).toEqual({ taps: 4, fields: 2 });
    expect(world.told.filter((t) => t.who === "Ben")).toEqual([]);
    await ben.getByRole("button", { name: "Send", exact: true }).tap();
    await expect(said(ada, "hi, it's Ben")).toBeVisible({ timeout: 30_000 });
    const words = [...lines].join(" ").split(/\s+/).length;
    console.log(`words shown to an invited friend: ${words}`);
    expect(words).toBeLessThan(130);
    await shot(ben, "1-sent");
  } finally {
    await world.end();
  }
});

/// The questions of a quiet month that are about security: to whom, on which
/// day. Each is asked once, and nothing else of the kind is shown.
const QUESTIONS: { who: string; day: number; at: string; text: RegExp }[] = [
  { who: "Ada", day: 2, at: "", text: /^New sign-in Your account was signed in to on another device/ },
  // Whoever writes while the owner is away for over a week, where only some
  // people read.
  ...["Ben", "Cleo"].flatMap((who) => ["circle", "Three"].map((at) => ({ who, day: 13, at, text: /^Ada hasn't been seen since / }))),
];
/// How long the first message after opening the app may take to reach
/// everyone who has it open (ms). Where the machine is so busy that the app
/// took longer than that just to open, a message may take as long as that
/// took.
const ARRIVES_MS = 5_000;
/// What a new account is reminded of until it is done or put off.
const REMINDERS = /^(Finish setting up|Recovery key) /;

test("a quiet month in a group brings no security notice but the questions meant for it", async ({ browser }) => {
  test.setTimeout(900_000);
  const late: string[] = [];
  const world = new World(browser);
  try {
    const a = await world.server("qa", 342);
    await a.start();
    const ada = await a.founded("Book club", "Ada");
    const invite = await inviteOf(ada);
    const [ben, cleo] = [await a.joined(invite, "Book club", "Ben"), await a.joined(invite, "Book club", "Cleo")];
    await befriend(ada, `ben@${a.host}`, ben, "Ada", "Ben");
    await befriend(ada, `cleo@${a.host}`, cleo, "Ada", "Cleo");
    await ada.getByRole("button", { name: "Start a group" }).click();
    const dialog = ada.getByRole("dialog", { name: "Start a group" });
    await dialog.getByLabel("Group name").fill("Three");
    for (const name of ["Ben", "Cleo"]) await dialog.getByLabel(name).check();
    await dialog.getByRole("button", { name: "Start group" }).click();
    await expect(dialog).toHaveCount(0, { timeout: 30_000 });
    await says(ada, "welcome, you two", "Three");

    // A private channel that both are let into.
    await rail(ada, /^Book club/).click();
    await ada.getByRole("button", { name: "Create channel", exact: true }).click();
    await ada.getByLabel("Channel name").fill("circle");
    await ada.getByRole("checkbox", { name: /^Private/ }).check();
    await ada.getByRole("button", { name: "Create channel" }).last().click();
    await expect(ada.getByRole("dialog")).toHaveCount(0, { timeout: 30_000 });
    await ada.getByRole("button", { name: "Edit #circle" }).click();
    await ada.getByRole("button", { name: "Permissions", exact: true }).click();
    for (const name of ["Ben", "Cleo"]) {
      const add = ada.getByLabel("Add a role or member");
      await add.selectOption((await add.locator("option", { hasText: name }).getAttribute("value"))!);
      await ada.getByRole("button", { name: "Add", exact: true }).click();
      await expect(ada.getByRole("button", { name: `Permissions of ${name}` })).toBeVisible({ timeout: 30_000 });
    }
    await ada.getByRole("dialog").getByRole("button", { name: "Close" }).click();
    // Closing it goes back in the page's history, which would call off the
    // next page asked for meanwhile.
    await expect.poll(() => ada.evaluate(() => (history.state as { layers?: number } | null)?.layers ?? 0)).toBe(0);

    const people = { Ada: ada, Ben: ben, Cleo: cleo };
    type Name = keyof typeof people;
    const all: Name[] = ["Ada", "Ben", "Cleo"];
    const inBookClub = (channel: string) => async (page: Page) => {
      await rail(page, /^Book club/).click({ timeout: 60_000 });
      await page.getByRole("navigation", { name: "Channels" }).getByRole("button", { name: new RegExp(`^${channel}`) }).click({ timeout: 60_000 });
    };
    /// Where they write: `asks` while the owner is away.
    const places: { name: string; box: (who: Name) => string; open: (page: Page, who: Name) => Promise<void>; readers: Name[]; asks?: true }[] = [
      { name: "general", box: () => "#general", open: inBookClub("general"), readers: all },
      { name: "circle", box: () => "#circle", open: inBookClub("circle"), readers: all, asks: true },
      { name: "Three", box: () => "Three", open: (page) => opens(page, /^Three/), readers: all, asks: true },
      ...(["Ben", "Cleo"] as const).map((other) => {
        const from = (who: Name) => (who === "Ada" ? other : "Ada");
        const open = (page: Page, who: Name) => opens(page, new RegExp(`^${from(who)}`));
        return { name: `Ada and ${other}`, box: from, open, readers: ["Ada", other] as Name[] };
      }),
    ];
    let round = 0;
    const opened: Partial<Record<Name, number>> = {};
    /// All write at once at each place, then once more. Each opens the app
    /// anew each day, at another place each time. `ownerAway`: they are
    /// asked, and send it anyway.
    const together = async (names: Name[], ownerAway = false) => {
      const first = round++ % places.length;
      let slow = 0;
      for (const place of [...places.slice(first), ...places.slice(0, first)]) {
        const there = place.readers.filter((n) => names.includes(n));
        await Promise.all(
          there.map(async (who) => {
            const from = Date.now();
            // Where only two write, the third opens it at the next place.
            if (world.day !== opened[who]) await people[who].goto(a.origin);
            opened[who] = world.day;
            await place.open(people[who], who);
            await expect(box(people[who], place.box(who))).toBeVisible({ timeout: 30_000 });
            slow = Math.max(slow, Date.now() - from);
          }),
        );
        for (const n of [1, 2]) {
          await Promise.all(
            there.map(async (who) => {
              const text = `${who} on day ${world.day}, ${n}`;
              const field = box(people[who], place.box(who));
              await field.fill(text);
              await field.press("Enter");
              if (ownerAway && place.asks && n === 1) await people[who].getByRole("button", { name: "Send anyway" }).click();
              const from = Date.now();
              await Promise.all(there.map((other) => expect(said(people[other], text)).toBeVisible({ timeout: 90_000 })));
              const took = Date.now() - from;
              const line = `day ${world.day}, ${place.name}, ${who}'s message ${n}: ${took} ms`;
              console.log(line);
              if (took > Math.max(ARRIVES_MS, slow)) late.push(`${line}, the app took ${slow} ms to open`);
            }),
          );
        }
        for (const who of there) await shot(people[who], `2-day-${world.day}-${place.name.replaceAll(" ", "-")}-${who}`);
      }
    };
    const code = await accountCode(ada);
    world.watching = true;
    await together(all);

    await world.goTo(2);
    const phone = await a.person("Ada's phone", { phone: true });
    await phone.goto(a.origin);
    await phone.getByLabel("Your name here").fill("ada");
    await phone.getByRole("textbox", { name: "Password" }).fill(PASSWORD);
    await signInCode(phone, code);
    await phone.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(phone.getByRole("button", { name: "Channels" })).toBeVisible({ timeout: 60_000 });
    await phone.waitForTimeout(3_000);
    await shot(phone, "2-day-2-phone");
    await together(all);
    const signIn = ada.getByRole("region", { name: "New sign-in" });
    await signIn.getByRole("button", { name: /^(Yes|It was me)$/ }).click();
    await expect(signIn).toHaveCount(0);

    await world.goTo(4);
    await together(all);

    // Ada is away, and nobody else could have removed anyone.
    await world.goTo(8);
    await together(["Ben", "Cleo"]);
    await world.goTo(13);
    await together(["Ben", "Cleo"], true);

    await world.goTo(14);
    await together(all);
    await phone.goto(a.origin);
    await expect(phone.getByRole("button", { name: "Channels" })).toBeVisible({ timeout: 60_000 });

    for (const s of world.servers) s.update();
    await world.goTo(20);
    await together(all);
    for (const day of [25, 30]) {
      await world.goTo(day);
      await together(all);
    }
    await phone.goto(a.origin);
    await expect(phone.getByRole("button", { name: "Channels" })).toBeVisible({ timeout: 60_000 });
    await phone.waitForTimeout(3_000);
  } finally {
    for (const t of world.told) console.log(`${t.who}, day ${t.day}${t.at && ` in ${t.at}`}: ${t.text}${t.beside && ` [beside ${t.beside}]`}`);
    await world.end();
  }
  expect(late).toEqual([]);
  const others = world.told.filter((t) => !REMINDERS.test(t.text));
  const asked = (q: (typeof QUESTIONS)[number]) => others.filter((t) => t.who === q.who && t.day === q.day && t.at === q.at && q.text.test(t.text));
  expect(others.filter((t) => !QUESTIONS.some((q) => asked(q).includes(t)))).toEqual([]);
  for (const q of QUESTIONS) expect(asked(q), `${q.who}, day ${q.day}, ${q.at}: ${q.text}`).toHaveLength(1);
});

test("a sign-in answered for is not asked about again, though the app was closed before the server had the answer", async ({ browser }) => {
  test.setTimeout(180_000);
  const world = new World(browser);
  try {
    const a = await world.server("ya", 344);
    await a.start();
    const ada = await a.founded("Book club", "Ada");
    const code = await accountCode(ada);
    const phone = await a.person("Ada's phone", { phone: true });
    await phone.goto(a.origin);
    await phone.getByLabel("Your name here").fill("ada");
    await phone.getByRole("textbox", { name: "Password" }).fill(PASSWORD);
    await signInCode(phone, code);
    await phone.getByRole("button", { name: "Sign in", exact: true }).click();
    const asked = ada.getByRole("region", { name: "New sign-in" });
    await expect(asked).toBeVisible({ timeout: 60_000 });
    const answers = () => a.sql("SELECT count(*) FROM account_notices WHERE kind = 'sign-in' AND answered_by IS NOT NULL");
    const path = "**/v1/account/notices/seen";

    // Refused for good, it stands again.
    await ada.context().route(path, (route) => route.fulfill({ status: 400, contentType: "application/json", body: JSON.stringify({ code: "MALFORMED", message: "No." }) }));
    await asked.getByRole("button", { name: "Yes" }).click();
    await expect(ada.getByText("No.", { exact: true })).toBeVisible();
    await expect(asked).toBeVisible();
    await ada.context().unroute(path);

    const held: Route[] = [];
    await ada.context().route(path, (route) => void held.push(route));
    await asked.getByRole("button", { name: "Yes" }).click();
    await expect(asked).toHaveCount(0);
    await ada.goto("about:blank");
    // Cut off first: one still held goes on to the server once nothing holds it,
    // where the worker outlives its page by a moment.
    await Promise.all(held.map((route) => route.abort().catch(() => {})));
    await ada.context().unroute(path);
    expect(answers(), `kept from the server, ${held.length} times`).toBe("0");
    const ids = (route: Route) => JSON.stringify((route.request().postDataJSON() as { ids: number[] }).ids);
    const again: string[] = [];
    await ada.context().route(path, (route) => {
      again.push(ids(route));
      return route.continue();
    });
    world.watching = true;
    await ada.goto(a.origin);
    await expect(box(ada)).toBeVisible({ timeout: 60_000 });
    await expect.poll(answers, { timeout: 30_000 }).toBe("1");
    // The same answer, however often it was sent.
    expect(new Set([...held.map(ids), ...again]).size).toBe(1);
    expect(again.length).toBeGreaterThan(0);
    expect(world.told.filter((t) => !REMINDERS.test(t.text)).map((t) => t.text)).toEqual([]);
    await ada.reload();
    await expect(box(ada)).toBeVisible({ timeout: 60_000 });
    await ada.waitForTimeout(3_000);
    await expect(asked).toHaveCount(0);
  } finally {
    await world.end();
  }
});

test("a server that hides a removal is found out by the next message, and nothing more is sent there", async ({ browser }) => {
  test.setTimeout(180_000);
  const world = new World(browser);
  try {
    const a = await world.server("ha", 345);
    await a.start();
    const ada = await a.founded("Book club", "Ada");
    const invite = await inviteOf(ada);
    const ben = await a.joined(invite, "Book club", "Ben", { lies: true });
    await a.joined(invite, "Book club", "Cleo");
    await says(ada, "all three are here");
    await says(ben, "so I see");
    const cleo = (page: Page) => page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /Cleo/ });
    await expect(cleo(ben)).toBeVisible();
    world.watching = true;
    const last = Number(a.sql("SELECT max(sequence) FROM governance_log WHERE space = 0"));
    await ben.workers().find((w) => /\/worker-/.test(w.url()))!.evaluate((from) => void Object.assign(self, { hidesFrom: from }), last + 1);

    await cleo(ada).click();
    await ada.getByRole("button", { name: "Remove…" }).click();
    await ada.getByRole("dialog", { name: "Remove or ban Cleo" }).getByRole("button", { name: /^Remove/ }).last().click();
    await expect(ada.getByRole("dialog")).toHaveCount(0, { timeout: 30_000 });
    await expect(cleo(ada)).toHaveCount(0, { timeout: 30_000 });
    await says(ada, "Cleo is out");
    const hiding = ben.getByText(`${new URL(a.origin).hostname} may be keeping something from you, such as that someone was removed.`);
    await expect(hiding).toBeVisible({ timeout: 60_000 });
    await expect(cleo(ben), "it did hide it").toBeVisible();
    await shot(ben, "3-hides-a-removal");
    await box(ben).fill("can Cleo read this?");
    await box(ben).press("Enter");
    await ben.waitForTimeout(5_000);
    await expect(said(ada, "can Cleo read this?")).toHaveCount(0);
    // It stays with Ben, who can take it elsewhere.
    await expect(hiding).toBeVisible();
    await expect(ben.getByRole("button", { name: "Copy", exact: true })).toBeVisible();
    await shot(ben, "3-hides-a-removal-unsent");
  } finally {
    await world.end();
  }
});

test("whoever is banned is still called by their name among the bans, the links and in the audit log", async ({ browser }) => {
  test.setTimeout(180_000);
  const world = new World(browser);
  try {
    const a = await world.server("bans", 352);
    await a.start();
    const ada = await a.founded("Book club", "Ada");
    const cleo = await a.joined(await inviteOf(ada), "Book club", "Cleo");
    await says(cleo, "hello from Cleo");
    await expect(said(ada, "hello from Cleo")).toBeVisible();
    const members = ada.getByRole("complementary", { name: "Members" });
    await members.getByRole("button", { name: /Cleo/ }).click();
    await ada.getByRole("button", { name: "Remove…" }).click();
    const asked = ada.getByRole("dialog", { name: "Remove or ban Cleo" });
    await asked.getByText("Ban", { exact: true }).click();
    await asked.getByRole("button", { name: /^Ban/ }).last().click();
    await expect(members.getByRole("button", { name: /Cleo/ })).toHaveCount(0, { timeout: 30_000 });
    await ada.getByRole("button", { name: "Community settings" }).click();
    const settings = ada.getByRole("dialog");
    await settings.getByText("Bans", { exact: true }).click();
    await expect(settings.getByRole("button", { name: "Unban Cleo", exact: true })).toBeVisible();
    await settings.getByText("Invites", { exact: true }).click();
    await settings.getByRole("button", { name: /^Show links that no longer work/ }).click();
    await expect(settings.getByText(/Cleo came by it/)).toBeVisible();
    await settings.getByText("Audit log", { exact: true }).click();
    await expect(settings.getByRole("list", { name: "Audit log" })).toContainText("Ada banned Cleo");
  } finally {
    await world.end();
  }
});

test("a server that gives another account for a friend is found out", async ({ browser }) => {
  test.setTimeout(240_000);
  const world = new World(browser);
  // One that says it is that server, and has an Ada of its own.
  const posing = await world.server("kposing", 349, "ka");
  try {
    const a = await world.server("ka", 347);
    await Promise.all([a.start(), posing.start()]);
    const ada = await a.founded("Book club", "Ada");
    const ben = await a.joined(await inviteOf(ada), "Book club", "Ben");
    await posing.founded("Book club", "Ada");
    await befriend(ben, `ada@${a.host}`, ada, "Ben", "Ada");
    world.watching = true;
    const other = Buffer.from(await (await fetch(`http://127.0.0.1:${posing.port}/.well-known/moose/id/ada`)).arrayBuffer());
    await ben.context().route(
      (url) => url.href.includes(a.host) && url.pathname.endsWith("/id/ada"),
      (route) => route.fulfill({ status: 200, contentType: "application/x-protobuf", headers: { "access-control-allow-origin": "*" }, body: other }),
    );
    // Looked up again, as when somebody asks for the address.
    await opens(ben, /^Friends/);
    await ben.getByLabel("Add a friend by their address").fill(`ada@${a.host}`);
    await ben.getByRole("button", { name: "Send request" }).click();
    const asks = ben.getByRole("dialog", { name: "This may be someone else" });
    await expect(asks).toContainText(`Your server gives another account for ada@${a.host} than the one you know as Ada.`);
    await shot(ben, "3-swaps-an-account");
    await asks.getByRole("button", { name: "Cancel" }).click();
    // The friend is still the one that was added.
    await expect(ben.getByRole("region", { name: "Your friends" }).getByRole("listitem")).toHaveCount(1);
    await expect(ben.getByRole("region", { name: "Sent requests" })).toHaveCount(0);
  } finally {
    await posing.stop();
    await world.end();
  }
});

test("files of a conversation open with the one pass that both people there have", async ({ browser }) => {
  test.setTimeout(240_000);
  const world = new World(browser);
  try {
    const a = await world.server("fa", 355);
    await a.start();
    const ada = await a.founded("Book club", "Ada");
    const ben = await a.joined(await inviteOf(ada), "Book club", "Ben");
    await befriend(ada, `ben@${a.host}`, ben, "Ada", "Ben");
    const shown: (string | undefined)[] = [];
    for (const page of [ada, ben]) {
      page.context().on("request", (r) => r.method() === "GET" && r.url().includes("/v1/media/") && shown.push(r.headers()["moose-pass"]));
    }
    await ada.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click();
    await says(ada, "here you are", "Ben");
    await opens(ben, /^Ada/);
    await expect(said(ben, "here you are")).toBeVisible({ timeout: 60_000 });
    const minutes = Buffer.from("all agreed");
    for (const [from, to, whom] of [[ada, ben, "Ben"], [ben, ada, "Ada"]] as const) {
      await from.locator('form input[type="file"]').setInputFiles({ name: "minutes.txt", mimeType: "text/plain", buffer: minutes });
      await says(from, `for ${whom}`, whom);
      const kept = to.waitForEvent("download");
      await said(to, `for ${whom}`).getByRole("button", { name: /^Download/ }).click({ timeout: 60_000 });
      expect(readFileSync((await (await kept).path())!).equals(minutes)).toBe(true);
    }
    expect(shown.length).toBeGreaterThan(1);
    expect(shown[0]).toBeTruthy();
    expect(new Set(shown).size).toBe(1);
  } finally {
    await world.end();
  }
});

test("a server that returns older saved lists is found out, and gets the newer ones back", async ({ browser }) => {
  test.setTimeout(180_000);
  const world = new World(browser);
  try {
    const a = await world.server("oa", 351);
    await a.start();
    const ada = await a.founded("Book club", "Ada");
    await a.joined(await inviteOf(ada), "Book club", "Cleo");
    const lists = () => a.sql("SELECT coalesce(string_agg(encode(piece, 'hex'), ' ' ORDER BY piece), '') FROM vault_pieces WHERE name = 'ada'");
    await expect.poll(lists, { timeout: 30_000 }).not.toBe("");
    await ada.waitForTimeout(3_000);
    a.sql("CREATE TABLE older AS SELECT * FROM vault_pieces; CREATE TABLE older_version AS SELECT * FROM vault_versions");
    const before = lists();
    await ada.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /Cleo/ }).click();
    await ada.getByRole("button", { name: /^Block/ }).click();
    await ada.getByRole("alertdialog").or(ada.getByRole("dialog")).last().getByRole("button", { name: /^Block/ }).click();
    await expect.poll(lists, { timeout: 30_000 }).not.toBe(before);
    await ada.waitForTimeout(3_000);
    const newer = lists();
    await ada.goto("about:blank");
    a.sql(`DELETE FROM vault_pieces; INSERT INTO vault_pieces SELECT * FROM older;
      UPDATE vault_versions v SET version = o.version FROM older_version o WHERE o.name = v.name`);
    expect(lists()).not.toBe(newer);
    await ada.goto(a.origin);
    await expect(ada.getByText("Your server had an old copy of your lists of friends and blocked people.")).toBeVisible({ timeout: 60_000 });
    await shot(ada, "3-returns-old-lists");
    await expect.poll(lists, { timeout: 30_000 }).not.toBe(before);
  } finally {
    await world.end();
  }
});
