// A server that is updated, taken back to the release before and updated again,
// with its web app, while the people on it go on: 0.17.1 and this version, each
// with its own server program and app, on one database and in the same browsers.
//
// E2E_OLD_APP: the web app of 0.17.1, built. MOOSE_OLD_SERVER: its server.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { closeSync, mkdirSync, openSync, readFileSync, rmSync } from "node:fs";
import { createServer, request } from "node:http";
import { connect, type Socket } from "node:net";
import { tmpdir } from "node:os";
import type { Duplex } from "node:stream";
import { expect as expects, test, type Browser, type BrowserContext, type Locator, type Page } from "@playwright/test";
import config, { PORT, PREFERENCES } from "../playwright.config";
import { watchConsole } from "./console";
import { CHROMIUM, FIREFOX, passkeys, WEBKIT } from "./engine";

watchConsole();


// What goes from server to server may take some seconds.
const expect = expects.configure({ timeout: 30_000 });

const HOSTS = { ra: PORT + 360, rb: PORT + 361, rc: PORT + 362 };
test.use({
  // As in life: the app's own service worker answers, and each server is at
  // its domain alone.
  serviceWorkers: "allow",
  launchOptions: CHROMIUM
    ? {
        args: [
          ...config.use!.launchOptions!.args!,
          `--host-resolver-rules=${Object.entries(HOSTS)
            .map(([name, port]) => `MAP ${name}.localhost:80 127.0.0.1:${port}`)
            .join(",")}`,
        ],
      }
    : { proxy: { server: `http://127.0.0.1:${PORT + 363}` }, ...(FIREFOX ? { firefoxUserPrefs: { ...PREFERENCES, "network.proxy.allow_hijacking_localhost": true } } : {}) },
});

/// The port of the server at `host`.
const portOf = (host: string): number | undefined => HOSTS[new URL(`http://${host}`).hostname.split(".")[0] as keyof typeof HOSTS];
/// Leads Firefox and WebKit, which can't be told where a name is, to each
/// server, and what the browser itself asks of the internet nowhere.
const proxy = createServer((from, to) => {
  if (!portOf(from.headers.host!)) return void to.destroy();
  const onward = request({ host: "127.0.0.1", port: portOf(from.headers.host!), method: from.method, path: from.url!.replace(/^http:\/\/[^/]+/, ""), headers: from.headers }, (answer) => {
    to.writeHead(answer.statusCode!, answer.headers);
    answer.pipe(to);
  });
  // As where nothing listens. WebKit's is answered, as its network process
  // can crash on a connection cut short, and a private session's storage,
  // the account in it, goes with that process.
  onward.on("error", () => (WEBKIT && !to.headersSent ? to.writeHead(502, { connection: "close", "access-control-allow-origin": "*" }).end() : to.destroy()));
  to.on("close", () => onward.destroy());
  from.pipe(onward);
})
  // A WebSocket: Firefox asks for a way through, WebKit for the socket itself.
  .on("connect", (from, socket, head) => through(portOf(from.url!), socket, head, () => socket.write("HTTP/1.1 200 OK\r\n\r\n")))
  .on("upgrade", (from, socket, head) =>
    through(portOf(from.headers.host!), socket, head, (onward) => {
      const lines = from.rawHeaders.flatMap((name, i) => (i % 2 ? [] : [`${name}: ${from.rawHeaders[i + 1]}`]));
      onward.write([`${from.method} ${from.url!.replace(/^\w+:\/\/[^/]+/, "")} HTTP/1.1`, ...lines, "", ""].join("\r\n"));
    }),
  );
/// Joins `socket` to the server at `port`, once `first` has said what comes before.
function through(port: number | undefined, socket: Duplex, head: Buffer, first: (onward: Socket) => void) {
  if (!port) return void socket.destroy();
  const onward = connect(port, "127.0.0.1", () => {
    first(onward);
    onward.write(head);
    onward.pipe(socket).pipe(onward);
  });
  // Ended, not cut short: see above.
  onward.on("error", () => socket.end()).on("close", () => socket.end());
  socket.on("error", () => onward.destroy()).on("close", () => onward.destroy());
}
test.beforeAll(async () => {
  if (!CHROMIUM) await new Promise<void>((done) => proxy.listen(PORT + 363, "127.0.0.1", done));
});
test.afterAll(() => {
  proxy.close();
  proxy.closeAllConnections();
});

const PASSWORD = "purple kettle runs north";
/// What Ada and Dot ask for from a signed-in device, and what Ada takes
/// instead with the other version.
const NEXT_PASSWORD = "lantern harbour quiet 9";
const OTHER_PASSWORD = "copper thimble on Sunday";
const DAY = 24 * 3600 * 1000;
const urlOf = (db: string) => `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${db}`;

type Version = "old" | "new";
const PROGRAM = () => ({ old: process.env.MOOSE_OLD_SERVER!, new: "../target/debug/moosed" });
const APP = () => ({ old: process.env.E2E_OLD_APP!, new: "dist" });
/// The script a page of each version's app starts with.
const scriptOf = (app: Version) => /src="(\/assets\/index-[^"]+)"/.exec(readFileSync(`${APP()[app]}/index.html`, "utf8"))![1];

class Server {
  readonly origin: string;
  readonly host: string;
  private readonly db: string;
  private readonly media: string;
  private readonly log: string;
  private process: ChildProcess | undefined;
  private read = 0;

  constructor(readonly name: keyof typeof HOSTS) {
    this.host = `${name}.localhost`;
    this.origin = `http://${this.host}`;
    this.db = `rollback_${name}`;
    this.media = `${tmpdir()}/${this.db}_media`;
    this.log = `${tmpdir()}/${this.db}.log`;
    execFileSync("psql", [process.env.MOOSE_TEST_DATABASE_URL!, "-qc", `DROP DATABASE IF EXISTS ${this.db} WITH (FORCE)`, "-c", `CREATE DATABASE ${this.db}`]);
    for (const path of [this.media, this.log]) rmSync(path, { recursive: true, force: true });
    mkdirSync(this.media);
  }

  private env(app: Version): NodeJS.ProcessEnv {
    return {
      ...process.env,
      MOOSE_DATABASE_URL: urlOf(this.db),
      MOOSE_DOMAIN: this.host,
      MOOSE_LISTEN: `127.0.0.1:${HOSTS[this.name]}`,
      MOOSE_WEB_ORIGIN: this.origin,
      MOOSE_WEB_DIR: APP()[app],
      MOOSE_MEDIA_DIR: this.media,
      MOOSE_PEER_ORIGINS: Object.entries(HOSTS)
        .map(([name, port]) => `${name}.localhost=http://127.0.0.1:${port}`)
        .join(","),
    };
  }

  /// Runs this server as `program` with `app`, in place of what ran before.
  async run(program: Version, app: Version = program) {
    await this.stop();
    const out = openSync(this.log, "a");
    this.process = spawn(PROGRAM()[program], ["serve"], { env: this.env(app), stdio: ["ignore", out, out] });
    closeSync(out);
    const up = () => fetch(`http://127.0.0.1:${HOSTS[this.name]}/healthz`).then((r) => r.ok, () => false);
    await expect.poll(up, { timeout: 30_000 }).toBe(true);
    // What the browser says of it comes a moment later.
    setTimeout(() => stopped.delete(this.name), 1_000);
  }

  async stop() {
    if (this.process?.exitCode !== null) return;
    stopped.add(this.name);
    const gone = new Promise((done) => this.process!.once("exit", done));
    this.process.kill();
    await gone;
  }

  /// What went wrong in its log since this was last asked.
  wrong(): string[] {
    const all = readFileSync(this.log, "utf8").replace(/\x1b\[[0-9;]*m/g, "");
    const since = all.slice(this.read);
    this.read = all.length;
    return since.split("\n").filter((l) => /\b(ERROR|WARN)\b|panicked/.test(l));
  }

  sql(query: string): string {
    return execFileSync("psql", [urlOf(this.db), "-tAc", query]).toString().trim();
  }

  accounts(program: Version, ...args: string[]) {
    execFileSync(PROGRAM()[program], ["accounts", ...args], { env: this.env(program) });
  }

  setupLink(program: Version): string {
    const link = execFileSync(PROGRAM()[program], ["claim-link"], { env: this.env(program) }).toString();
    return `${this.origin}/claim#${/claim#(\S+)/.exec(link)![1]}`;
  }
}

/// What the pages said was wrong, and what they asked of a server that hasn't
/// got it.
const troubles: string[] = [];
const asked = new Map<string, number>();
/// What Firefox says of things that no other browser mentions and nobody loses
/// anything by: that a page loaded again, as this test does, had something of
/// its databases under way, and that one found nobody at a server this test
/// has just stopped.
const FIREFOX_SAYS = /An IndexedDB transaction that was not yet complete has been aborted due to page navigation\./;
const NOBODY = /can.t establish a connection to the server at ws:\/\/(\w+)\.localhost\/v1\/gateway/;
/// What WebKit says that no other browser does: it doesn't know this word of
/// the page's viewport, and its page's console also tells what the worker's
/// requests were refused. Chromium's worker is refused the same: its lists'
/// index where it read them while it saved that, a change of keys nobody
/// made, and what Vera asks once she is suspended.
const WEBKIT_SAYS = /^Viewport argument key "interactive-widget" not recognized and ignored|^Failed to load resource: the server responded with a status of 4\d\d /;
/// The same of a server this test has just stopped: no answer, or the 502 of
/// the way there.
const GONE = /502|terminated unexpectedly|due to access control checks/;
/// The app's own word for an answer cut off half way by that.
const CUT_OFF = /^moose: the vault wasn't read: TypeError: Load failed/;
const stopped = new Set<string>();
const isFirefoxs = (text: string) => FIREFOX && (FIREFOX_SAYS.test(text) || stopped.has(NOBODY.exec(text)?.[1] ?? ""));
const isWebKits = (text: string) => WEBKIT && (WEBKIT_SAYS.test(text) || (stopped.size > 0 && CUT_OFF.test(text)) || (GONE.test(text) && [...stopped].some((name) => text.includes(`//${name}.localhost`))));

async function person(browser: Browser, who: string, contexts: BrowserContext[]): Promise<Page> {
  const context = await browser.newContext({ viewport: { width: 1280, height: 1600 } });
  contexts.push(context);
  context.setDefaultTimeout(60_000);
  const page = await context.newPage();
  await passkeys(page);
  page.on("pageerror", (e) => troubles.push(`${who} uncaught ${e.message}`));
  page.on("console", (m) => {
    if (m.type() !== "error" && m.type() !== "warning") return;
    const text = `${m.text()} ${m.text().startsWith("Failed to load") ? m.location().url : ""}`;
    if (!isFirefoxs(text) && !isWebKits(text)) troubles.push(`${who} ${m.type()} ${text}`);
  });
  context.on("request", (r) => {
    const what = `${who} ${r.method()} ${new URL(r.url()).pathname}`;
    asked.set(what, (asked.get(what) ?? 0) + 1);
  });
  return page;
}

const box = (page: Page, where = "#general") => page.getByRole("textbox", { name: `Message ${where}`, exact: true });
const said = (page: Page, text: string) => page.locator(".message:not(.pending)", { hasText: text }).first();
async function says(page: Page, text: string, where?: string) {
  await box(page, where).fill(text);
  await box(page, where).press("Enter");
  await expect(said(page, text)).toBeVisible({ timeout: 60_000 });
}

const rail = (page: Page, name: RegExp) => page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name });
const chats = (page: Page) => page.getByRole("navigation", { name: "Conversations" });
const channels = (page: Page) => page.getByRole("navigation", { name: "Channels" });
/// A channel in the list, which may say that something in it is unread.
const channel = (page: Page, name: string) => channels(page).getByRole("button", { name: new RegExp(`^${name}(\\W|$)`) });
const openChat = async (page: Page, name: string) => {
  await rail(page, /^Home/).click();
  await chats(page).getByRole("button", { name: new RegExp(`^${name}`) }).click();
};
const openChannel = async (page: Page, name: string, community = "Quilting") => {
  await rail(page, new RegExp(`^${community}`)).click();
  await channel(page, name).click();
};
/// Opens Privacy and security in the settings of this version.
async function privacy(page: Page) {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Settings", exact: true });
  await dialog.getByRole("button", { name: "Privacy and security", exact: true }).click();
  return dialog.getByRole("region", { name: "Privacy and security", exact: true });
}
const shutSettings = (page: Page) => page.getByRole("dialog", { name: "Settings", exact: true }).getByRole("button", { name: "Close" }).click();

async function inviteOf(owner: Page, community = "Quilting"): Promise<string> {
  await rail(owner, new RegExp(`^${community}`)).click();
  await owner.getByRole("button", { name: "Invite people" }).click();
  const link = await owner.getByLabel("Community invite link").inputValue();
  await owner.getByRole("dialog").getByRole("button", { name: "Close" }).click();
  return link;
}

async function founds(page: Page, link: string, community: string, name: string) {
  await page.goto(link);
  await page.getByLabel("Community name").fill(community);
  await page.getByLabel("What should people call you?").fill(name);
  await page.getByLabel("Choose a password").fill(PASSWORD);
  await page.getByRole("button", { name: "Create community" }).click();
  await expect(box(page)).toBeVisible();
}

async function joins(page: Page, invite: string, name: string, passkey = false) {
  await page.goto(invite);
  await page.getByLabel("What should people call you?").fill(name);
  if (passkey) await page.getByRole("button", { name: "Use a passkey instead" }).click();
  else await page.getByLabel("Choose a password").fill(PASSWORD);
  await page.getByRole("button", { name: "Join Quilting" }).click();
  await expect(box(page)).toBeVisible();
}

/// `asker` and `friend` become friends, who verifies the asker's key, and open
/// their chat.
async function befriends(asker: Page, askerName: string, address: string, friend: Page, name: string) {
  await openChat(asker, "Friends");
  await asker.getByLabel("Add a friend by their address").fill(address);
  await asker.getByRole("button", { name: "Send request" }).click();
  await openChat(friend, "Friends");
  await friend.getByRole("region", { name: "Friend requests" }).locator("li", { hasText: askerName }).getByRole("button", { name: "Accept" }).click();
  // In 0.17.1 the button moves as the chat turns up in the list, from under a
  // press if it comes just then.
  await expect(async () => {
    if (!(await box(friend, askerName).isVisible())) await friend.getByRole("region", { name: "Your friends" }).locator("li", { hasText: askerName }).getByRole("button", { name: "Message" }).click({ timeout: 5_000 });
    await expect(box(friend, askerName)).toBeVisible({ timeout: 5_000 });
  }).toPass({ timeout: 30_000 });
  await says(friend, `${name} is here`, askerName);
  await asker.getByRole("region", { name: "Your friends" }).locator("li", { hasText: name }).getByRole("button", { name: `Verify ${name}` }).click();
  await asker.getByRole("dialog", { name: `Verify ${name}` }).getByRole("button", { name: "Mark as verified" }).click();
  await asker.keyboard.press("Escape");
  await expect(asker.getByRole("dialog")).toHaveCount(0);
  await openChat(asker, name);
  await expect(said(asker, `${name} is here`)).toBeVisible();
}

/// Opens the app anew on `page`: the app of `version`, for one whose device is
/// locked by its PIN.
async function opens(page: Page, version: Version, pin?: string) {
  // Where the app is just going back in its history, that calls a reload off.
  await expect(async () => {
    await page.reload({ timeout: 15_000 });
    const script = await page.locator('script[src^="/assets/index-"]').first().getAttribute("src", { timeout: 5_000 });
    expect(script).toBe(scriptOf(version));
  }).toPass({ timeout: 60_000 });
  if (pin) {
    await page.getByLabel("Your PIN").fill(pin);
    await page.getByRole("button", { name: "Unlock" }).click();
  }
  await expect(rail(page, /^Home/)).toBeVisible();
}

/// What `page`'s device keeps of its account, where it has no lock, changed by
/// `set` first while the app doesn't run.
function kept(page: Page, set?: Record<string, unknown>): Promise<Record<string, unknown>> {
  return page.evaluate(async (set) => {
    const done = <T,>(r: IDBRequest<T>) => new Promise<T>((ok, no) => ((r.onsuccess = () => ok(r.result)), (r.onerror = () => no(r.error))));
    const db = await done(indexedDB.open("moose"));
    const store = () => db.transaction("kv", "readwrite").objectStore("kv");
    const key = (await done(store().get("key"))) as CryptoKey;
    const sealed = (await done(store().get("account"))) as { iv: Uint8Array<ArrayBuffer>; data: ArrayBuffer };
    const account = JSON.parse(new TextDecoder().decode(await crypto.subtle.decrypt({ name: "AES-GCM", iv: sealed.iv }, key, sealed.data)));
    if (set) {
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new TextEncoder().encode(JSON.stringify({ ...account, ...set })));
      await done(store().put({ iv, data }, "account"));
    }
    db.close();
    return account as Record<string, unknown>;
  }, set);
}

/// A photo of `page`'s making, with a secret beside the picture.
const SECRET = "taken at home";
async function photo(page: Page): Promise<Buffer> {
  const plain = Buffer.from(
    await page.evaluate(async () => {
      const canvas = new OffscreenCanvas(40, 24);
      canvas.getContext("2d")!.fillRect(5, 5, 20, 12);
      return [...new Uint8Array(await (await canvas.convertToBlob({ type: "image/jpeg" })).arrayBuffer())];
    }),
  );
  const comment = Buffer.concat([Buffer.from([0xff, 0xfe, 0, SECRET.length + 2]), Buffer.from(SECRET)]);
  return Buffer.concat([plain.subarray(0, 2), comment, plain.subarray(2)]);
}

/// Signs `page`, a browser that keeps nothing of an account, in with a password.
async function signsIn(page: Page, origin: string, name: string, password = PASSWORD) {
  await page.goto(origin);
  await page.getByLabel("Your name here").fill(name);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
}

/// Forgets on `page` whatever the app kept, and signs in with the passkey.
async function comesBack(page: Page, origin: string) {
  await page.goto(`${origin}/healthz`);
  await page.evaluate(async () => {
    for (const { name } of await indexedDB.databases()) await new Promise((done) => (indexedDB.deleteDatabase(name!).onsuccess = done));
  });
  await page.goto(origin);
  const instead = page.getByRole("button", { name: "Sign in with a passkey instead" });
  const use = page.getByRole("button", { name: "Sign in with your passkey" });
  await expect(instead.or(use)).toBeVisible();
  if (await instead.isVisible()) await instead.click();
  await use.click();
  await expect(box(page)).toBeVisible();
}

/// What Ada chooses, which each version keeps.
const STRICTER = [
  "Hold messages after any friend's key change",
  "Ask for my password every 90 days",
  "Hide text and sender in notifications",
  "No friend requests from strangers",
  "Remove hidden data from songs too",
  "Start new direct chats with disappearing messages",
];

/// Makes a new recovery key in the settings of `page`, which stay open, and
/// saves it.
async function replacesKey(page: Page): Promise<string> {
  await (await privacy(page)).getByRole("button", { name: "Replace recovery key…" }).click();
  await page.getByRole("dialog", { name: "New recovery key" }).getByRole("button", { name: "Make a new key" }).click();
  const shown = page.getByRole("dialog", { name: "Save your recovery key" });
  const key = (await shown.locator("code.recovery-key").textContent())!.trim();
  await shown.getByRole("button", { name: "I've saved it" }).click();
  await shown.getByLabel("Last group of your key").fill(key.split("-").at(-1)!);
  await shown.getByRole("button", { name: "Done" }).click();
  await expect(shown).toHaveCount(0);
  return key;
}

/// The devices' own ways between the two versions, one after another: the
/// server's program with the app it serves.
const COURSE: { name: string; server: Version; app: Version }[] = [
  { name: "updated", server: "new", app: "new" },
  { name: "rolled back", server: "old", app: "old" },
  { name: "updated again", server: "new", app: "new" },
  { name: "with apps of 0.17.1", server: "new", app: "old" },
  { name: "with newer apps", server: "old", app: "new" },
  { name: "updated for good", server: "new", app: "new" },
];

test("a server goes from 0.17.1 to this version and back, twice, and nobody on it loses anything", async ({ browser }) => {
  test.skip(!process.env.MOOSE_OLD_SERVER || !process.env.E2E_OLD_APP, "needs the server and the web app of 0.17.1");
  test.setTimeout(1_200_000);
  troubles.length = 0;
  const contexts: BrowserContext[] = [];
  const [a, b] = [new Server("ra"), new Server("rb")];
  try {
    await Promise.all([a.run("old"), b.run("old")]);
    const [ada, ben, cleo, pam, dot] = [
      await person(browser, "Ada", contexts),
      await person(browser, "Ben", contexts),
      await person(browser, "Cleo", contexts),
      await person(browser, "Pam", contexts),
      await person(browser, "Dot", contexts),
    ];
    // -- With 0.17.1: a password, a passkey, and a friend on another server.
    await founds(ada, a.setupLink("old"), "Quilting", "Ada");
    await founds(cleo, b.setupLink("old"), "Rook club", "Cleo");
    const invite = await inviteOf(ada);
    await joins(ben, invite, "Ben");
    await joins(pam, invite, "Pam", true);
    await joins(dot, invite, "Dot");
    await says(ada, "the very first");
    let pin = "482913";

    // A channel that only Ada and Ben see.
    await ada.getByRole("button", { name: "Create channel", exact: true }).click();
    await ada.getByLabel("Channel name").fill("plans");
    await ada.getByRole("button", { name: "Create channel" }).last().click();
    await ada.getByRole("button", { name: "Edit #plans" }).click();
    await ada.getByRole("button", { name: "Permissions", exact: true }).click();
    await ada.getByRole("checkbox", { name: /Private channel/ }).check();
    await expect(channel(ben, "plans")).toHaveCount(0);
    await ada.getByLabel("Add a role or member").selectOption({ label: "Ben (ben@ra.localhost)" });
    await ada.getByRole("button", { name: "Add", exact: true }).click();
    await expect(ada.getByText("Member · Can see it")).toBeVisible();
    await ada.getByRole("dialog").getByRole("button", { name: "Close" }).click();
    await openChannel(ada, "plans");
    await says(ada, "for the two of us", "#plans");
    await openChannel(ben, "plans");
    await expect(said(ben, "for the two of us")).toBeVisible();
    await expect(channel(pam, "plans")).toHaveCount(0);

    await befriends(ada, "Ada", "cleo@rb.localhost", cleo, "Cleo");
    // Ada is in the community there too, which knows her by another key.
    await ada.getByRole("button", { name: "Add a server" }).click();
    await ada.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(await inviteOf(cleo, "Rook club"));
    await ada.getByRole("button", { name: "Continue" }).click();
    await ada.getByRole("dialog", { name: "Join Rook club" }).getByRole("button", { name: "Join Rook club" }).click();
    await expect(rail(ada, /^Rook club/)).toBeVisible();
    await befriends(ada, "Ada", "ben@ra.localhost", ben, "Ben");
    await befriends(ada, "Ada", "dot@ra.localhost", dot, "Dot");
    await ada.getByRole("button", { name: "Conversation details", exact: true }).click();
    const timer = ada.getByRole("dialog");
    await timer.getByLabel("Disappearing messages").selectOption("7 days");
    await timer.locator("form", { has: ada.getByLabel("Disappearing messages") }).getByRole("button", { name: "Save" }).click();
    await expect(timer.getByText(/^You last changed this today at /)).toBeVisible();
    await ada.keyboard.press("Escape");
    for (const page of [ada, dot]) await expect(page.getByText("Messages disappear 7 days after they are sent.")).toBeVisible();

    // A photo without what it hid.
    await openChannel(ada, "general");
    const dirty = await photo(ada);
    const chooser = ada.waitForEvent("filechooser");
    await ada.getByRole("button", { name: "Attach files" }).click();
    await (await chooser).setFiles({ name: "quilt.jpg", mimeType: "image/jpeg", buffer: dirty });
    await expect(ada.getByRole("list", { name: "Files to send" }).getByRole("progressbar")).toHaveCount(0);
    await says(ada, "the quilt");

    // Ben's device opens with his PIN.
    const devices = await privacy(ben);
    await devices.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await devices.getByLabel("PIN or password").fill(pin);
    await devices.getByLabel("Again").fill(pin);
    await devices.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(devices.getByText(/^This device is locked with a PIN/)).toBeVisible();
    await shutSettings(ben);

    const everyone: Record<string, Page> = { Ada: ada, Ben: ben, Cleo: cleo, Pam: pam, Dot: dot };
    /// Everyone writes everywhere, and everyone reads it.
    const talk = async (what: string) => {
      const step = async (name: string, run: () => Promise<unknown>) => void (await test.step(`${what}: ${name}`, run));
      await step("in the community", async () => {
        const { Cleo: _, ...all } = everyone;
        for (const page of Object.values(all)) await openChannel(page, "general");
        for (const [name, page] of Object.entries(all)) await says(page, `${what}, ${name} says`);
        for (const page of Object.values(all)) for (const name of Object.keys(all)) await expect(said(page, `${what}, ${name} says`)).toBeVisible();
      });
      await step("in the private channel", async () => {
        for (const page of [ada, ben]) await openChannel(page, "plans");
        await says(ada, `${what}, a plan`, "#plans");
        await says(ben, `${what}, agreed`, "#plans");
        for (const text of ["for the two of us", `${what}, a plan`, `${what}, agreed`]) for (const page of [ada, ben]) await expect(said(page, text)).toBeVisible();
        await expect(channel(pam, "plans")).toHaveCount(0);
      });
      await step("in a community on another server", async () => {
        for (const page of [ada, cleo]) await openChannel(page, "general", "Rook club");
        await says(ada, `${what}, from afar`);
        await says(cleo, `${what}, welcome`);
        for (const page of [ada, cleo]) for (const text of [`${what}, from afar`, `${what}, welcome`]) await expect(said(page, text)).toBeVisible();
      });
      for (const [name, page] of [["Cleo", cleo], ["Dot", dot], ["Ben", ben]] as const) {
        await step(`with ${name}`, async () => {
          await openChat(ada, name);
          await openChat(page, "Ada");
          await says(ada, `${what}, to ${name}`, name);
          await says(page, `${what}, from ${name}`, "Ada");
          for (const text of [`${name} is here`, `${what}, to ${name}`, `${what}, from ${name}`]) for (const p of [ada, page]) await expect(said(p, text)).toBeVisible();
          await expect(ada.getByRole("heading", { name: new RegExp(`^${name}\\W+verified$`) })).toBeVisible();
          if (name === "Dot") for (const p of [ada, dot]) await expect(p.getByText("Messages disappear 7 days after they are sent.")).toBeVisible();
        });
      }
    };
    /// Nothing went wrong unseen, and no app asks for the same without end.
    const quiet = (what: string) => {
      expect.soft([...a.wrong(), ...b.wrong()], `${what}: the servers' logs`).toEqual([]);
      expect.soft(troubles.splice(0), `${what}: the pages' consoles`).toEqual([]);
      expect.soft([...asked].filter(([, n]) => n > 150), `${what}: requests`).toEqual([]);
      asked.clear();
    };
    await talk("at first");
    quiet("at first");

    let adas: Page | null = null;
    const settingsHold = async () => {
      for (const on of adas ? [ada, adas] : [ada]) {
        const region = await privacy(on);
        await region.getByRole("button", { name: "Make this stricter: choose…" }).click();
        const stricter = on.getByRole("dialog", { name: "Make this stricter" });
        for (const name of STRICTER) await expect(stricter.getByRole("checkbox", { name })).toBeChecked();
        await expect(stricter.getByRole("checkbox", { checked: true })).toHaveCount(STRICTER.length);
        await stricter.getByRole("button", { name: "Done" }).click();
        await shutSettings(on);
      }
      await expect(ada.getByRole("region", { name: "Recovery key", exact: true })).toHaveCount(0);
      await expect(ada.locator(".me-open .status-mark.dnd")).toBeVisible();
    };
    const atHome = async () => {
      const region = await privacy(ada);
      // Their names stand in its line, and open it.
      await region.locator("summary", { hasText: "Cleo" }).click();
      await expect(region.getByRole("list", { name: "Friends who can get you back in" }).getByRole("listitem")).toHaveCount(3);
      await shutSettings(ada);
    };
    /// Asks for a new password without the old one, from someone's settings.
    const asksForPassword = async (region: Locator) => {
      const page = region.page();
      await region.getByRole("button", { name: "Change password…" }).click();
      await page.getByRole("dialog", { name: "Change password" }).getByRole("button", { name: "Set a new one with this device" }).click();
      const asking = page.getByRole("dialog", { name: "Set a new password" });
      await asking.getByLabel("New password").fill(NEXT_PASSWORD);
      await asking.getByRole("button", { name: "Set it in three days" }).click();
      return asking;
    };
    /// Whose new password waits.
    const waiting = () => a.sql("SELECT coalesce(string_agg(name, ' ' ORDER BY name), '') FROM password_requests");
    /// Ada's lists, as the server holds them.
    const lists = () => a.sql("SELECT item || ' ' || md5(ciphertext) FROM vault_items WHERE name = 'ada' AND item IN ('strict', 'helpers') ORDER BY item");
    let listed = "";
    /// Ben and Dot chose friends too, whose yes to a new device waits.
    const friendsAreAsked = () =>
      a.sql(`
        INSERT INTO helper_sets (name, set_id, needed, boxes, identity_key, recovery_key, address, asks_from)
          SELECT o.name, decode(md5(o.name), 'hex'), needed, boxes, o.identity_key, i.recovery_key, i.address, now() - interval '1 second'
          FROM helper_sets h, home_accounts o JOIN identities i USING (identity_key) WHERE h.name = 'ada' AND o.name IN ('ben', 'dot');
        INSERT INTO helper_slots (name, slot, token_hash, answer_hash, answer, share)
          SELECT o.name, slot, sha256(token_hash || o.set_id), sha256(answer_hash || o.set_id), answer, share
          FROM helper_slots s, helper_sets o WHERE s.name = 'ada' AND o.name <> 'ada';
        INSERT INTO helper_requests (name, id, set_id, state, key, site, wide, asked_at, waits_from)
          SELECT name, sha256(set_id), set_id, 'waiting', sha256('key'), 'site', 'wide', now(), now()
          FROM helper_sets WHERE name <> 'ada'`);
    /// Whose friends stand, each with how far a request to them is.
    const helped = () => a.sql("SELECT coalesce(string_agg(h.name || coalesce(' ' || state, ''), ', ' ORDER BY h.name), '') FROM helper_sets h LEFT JOIN helper_requests USING (name)");
    const meanwhile: Record<string, () => Promise<void>> = {
      async updated() {
        // Ada's sign-in is a week old, and gets its next token.
        const before = (await kept(ada)) as { token: string };
        await ada.goto(`${a.origin}/healthz`);
        await kept(ada, { signIn: { token: before.token, at: Date.now() - 9 * DAY, renewed: Date.now() - 8 * DAY } });
        await ada.goto(a.origin);
        await expect(rail(ada, /^Home/)).toBeVisible();
        await expect.poll(async () => (await kept(ada)).token, { timeout: 30_000 }).not.toBe(before.token);

        const region = await privacy(ada);
        await region.getByRole("button", { name: "Make this stricter: choose…" }).click();
        const stricter = ada.getByRole("dialog", { name: "Make this stricter" });
        for (const name of STRICTER) {
          await stricter.getByRole("checkbox", { name }).click();
          await expect(stricter.getByRole("checkbox", { name })).toBeChecked();
        }
        await stricter.getByRole("button", { name: "Done" }).click();
        await region.getByRole("button", { name: "Choose friends who can get you back in…" }).click();
        const choosing = ada.getByRole("dialog", { name: "Friends who can get you back in" });
        await choosing.getByRole("checkbox", { name: /^Only I have access/ }).check();
        for (const name of ["Ben", "Cleo", "Dot"]) await choosing.getByRole("checkbox", { name: new RegExp(`^${name}`) }).check();
        await choosing.getByRole("button", { name: "Choose", exact: true }).click();
        await expect(choosing).toHaveCount(0);
        // An account and a device long there may ask for a new password.
        a.sql("UPDATE home_accounts SET created_at = now() - interval '40 days'; UPDATE listed_devices SET listed_at = '-infinity'");
        await asksForPassword(region);
        await ada.getByRole("button", { name: "OK", exact: true }).click();
        await expect(region.getByText("counts from", { exact: false }).first()).toBeVisible();
        await asksForPassword(await privacy(dot));
        await dot.getByRole("button", { name: "OK", exact: true }).click();
        await shutSettings(dot);
        expect(waiting()).toBe("ada dot");
        await shutSettings(ada);
        await ada.locator(".me-open").click();
        await ada.getByRole("dialog", { name: "Your status" }).getByRole("radio", { name: /^Do not disturb/ }).check();
        await ada.keyboard.press("Escape");
        // What she put off stays so.
        // WebKit's also says that it deletes what isn't visited.
        for (const name of ["Your new password", ...(WEBKIT ? ["This device's data"] : []), "Recovery key"]) await ada.getByRole("region", { name, exact: true }).getByRole("button", { name: "Later" }).click();
        await settingsHold();
        await atHome();
        await expect.poll(lists).toMatch(/helpers .*\nstrict /);
        listed = lists();
        // Someone's account is suspended: Ada's app ends what they could
        // still send, by an entry the other version has to read as well.
        const vera = await person(browser, "Vera", contexts);
        await joins(vera, await inviteOf(ada), "Vera");
        const entries = () => Number(a.sql("SELECT count(*) FROM governance_log WHERE space = 0"));
        const entriesBefore = entries();
        a.accounts("new", "suspend", "vera");
        await expect.poll(entries, { timeout: 90_000 }).toBeGreaterThan(entriesBefore);
        await vera.context().close();
      },
      async "rolled back"() {
        // Ada's status was chosen with the other version.
        await expect(ada.locator(".me-open .status-mark.dnd")).toBeVisible();
        // Someone new, a new device by a password, one by a passkey, and
        // another PIN: all of it by 0.17.1 on what this version wrote.
        friendsAreAsked();
        expect(helped()).toBe("ada, ben waiting, dot waiting");
        const eve = (everyone.Eve = await person(browser, "Eve", contexts));
        await joins(eve, await inviteOf(ada), "Eve");
        const laptop = await person(browser, "Ben's laptop", contexts);
        await signsIn(laptop, a.origin, "ben");
        await expect(box(laptop)).toBeVisible();
        everyone["Ben's laptop"] = laptop;
        // His sign-in ended what his friends were asked for. Dot replaces the
        // recovery key that hers would give back, which ends it too, and the
        // new password that waits: she asks for it again.
        await expect.poll(helped).toBe("ada, ben ended, dot waiting");
        await replacesKey(dot);
        await shutSettings(dot);
        await expect.poll(helped).toBe("ada, ben ended");
        expect(waiting()).toBe("ada");
        await asksForPassword(await privacy(dot));
        await dot.getByRole("button", { name: "OK", exact: true }).click();
        await shutSettings(dot);
        expect(waiting()).toBe("ada dot");
        // Ada sets a password there while the one she asked for waits, which
        // ends that.
        await (await privacy(ada)).getByRole("button", { name: "Change password…" }).click();
        const change = ada.getByRole("dialog", { name: "Change password" });
        await change.getByLabel("Current password").fill(PASSWORD);
        await change.getByLabel("New password").fill(OTHER_PASSWORD);
        await change.getByRole("button", { name: "Change", exact: true }).click();
        await expect(change).toHaveCount(0);
        await shutSettings(ada);
        expect(waiting()).toBe("dot");
        adas = await person(browser, "Ada's laptop", contexts);
        await signsIn(adas, a.origin, "ada", OTHER_PASSWORD);
        await expect(box(adas)).toBeVisible();
        await comesBack(pam, a.origin);
        const its = await privacy(ben);
        await its.getByRole("button", { name: "Change PIN or password…" }).click();
        await its.getByLabel("Current PIN or password").fill(pin);
        pin = "775201";
        await its.getByLabel("New PIN or password").fill(pin);
        await its.getByLabel("Again", { exact: true }).fill(pin);
        await its.getByRole("button", { name: "Change", exact: true }).click();
        await expect(its.getByRole("button", { name: "Change PIN or password…" })).toBeVisible();
        await shutSettings(ben);
        expect(lists()).toBe(listed);
      },
      async "updated again"() {
        expect(waiting()).toBe("dot");
        await settingsHold();
        await atHome();
        expect(lists()).toBe(listed);
      },
      async "with apps of 0.17.1"() {
        await comesBack(pam, a.origin);
        const phone = (everyone["Eve's phone"] = await person(browser, "Eve's phone", contexts));
        await signsIn(phone, a.origin, "eve");
        await expect(box(phone)).toBeVisible();
      },
      async "with newer apps"() {
        await settingsHold();
        await atHome();
        await comesBack(pam, a.origin);
        const tablet = (everyone["Eve's tablet"] = await person(browser, "Eve's tablet", contexts));
        await signsIn(tablet, a.origin, "eve");
        await expect(box(tablet)).toBeVisible();
      },
      async "updated for good"() {
        await settingsHold();
        await atHome();
        expect(lists()).toBe(listed);
        // Dot's new password counts once its days are over.
        expect(waiting()).toBe("dot");
        a.sql("UPDATE password_requests SET due_at = now() - interval '1 second'");
        const dots = await person(browser, "Dot's phone", contexts);
        await signsIn(dots, a.origin, "dot", NEXT_PASSWORD);
        await expect(box(dots)).toBeVisible();
        const phone = await person(browser, "Ada's phone", contexts);
        await signsIn(phone, a.origin, "ada", OTHER_PASSWORD);
        await expect(box(phone)).toBeVisible();
        await openChat(phone, "Cleo");
        await expect(phone.getByRole("heading", { name: /^Cleo\W+verified$/ })).toBeVisible();
      },
    };

    const seen: string[] = ["at first"];
    for (const { name, server, app } of COURSE) {
      await Promise.all([a.run(server, app), b.run(server, app)]);
      // The app that was open goes on with the other server.
      await test.step(`${name}: the app still open`, async () => {
        await openChannel(ada, "general");
        await openChannel(dot, "general");
        await says(ada, `${name}, still open`);
        await expect(said(dot, `${name}, still open`)).toBeVisible();
      });
      await test.step(`${name}: opened anew`, async () => {
        for (const page of [...Object.values(everyone), ...(adas ? [adas] : [])]) await opens(page, app, page === ben ? pin : undefined);
        await openChannel(pam, "general");
        await openChannel(ada, "general");
        for (const what of ["the very first", "the quilt", ...seen.map((s) => `${s}, Ben says`), `${name}, still open`]) await expect(said(ada, what)).toBeVisible();
        await expect.poll(() => said(pam, "the quilt").locator("img").last().evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(40);
      });
      await test.step(`${name}: what only happens then`, async () => {
        await meanwhile[name]?.();
      });
      await talk(name);
      seen.push(name);
      quiet(name);
    }
  } finally {
    for (const context of contexts) await context.close();
    await Promise.all([a.stop(), b.stop()]);
  }
});

test("a recovery key that 0.17.1 changed something about still signs in, once the person says so", async ({ browser }) => {
  test.skip(!process.env.MOOSE_OLD_SERVER || !process.env.E2E_OLD_APP, "needs the server and the web app of 0.17.1");
  test.setTimeout(600_000);
  const contexts: BrowserContext[] = [];
  const c = new Server("rc");
  /// What the vault says the recovery key is for, as the server holds it.
  const named = () => c.sql("SELECT coalesce(string_agg(md5(ciphertext), ' '), '') FROM vault_items WHERE item = 'wrap/recovery/identity'");
  /// A new device of Ada's by her recovery key alone, which asks first where
  /// `asks`.
  const comesBackBy = async (key: string, password: string, asks: boolean) => {
    const phone = await person(browser, "Ada's phone", contexts);
    await phone.goto(c.origin);
    await phone.getByRole("button", { name: "Forgot your password?" }).click();
    await phone.getByRole("button", { name: "Use your recovery key" }).click();
    await phone.getByLabel("Your name here").fill("ada");
    await phone.getByLabel("Recovery key").fill(key);
    await phone.getByLabel("New password").fill(password);
    await phone.getByRole("button", { name: "Sign in", exact: true }).click();
    const anyway = phone.getByRole("button", { name: "Sign in anyway" });
    await expect(anyway.or(box(phone))).toBeVisible();
    expect(await anyway.isVisible()).toBe(asks);
    if (asks) await anyway.click();
    await expect(box(phone)).toBeVisible();
    await phone.context().close();
  };
  try {
    await c.run("new");
    const ada = await person(browser, "Ada", contexts);
    await founds(ada, c.setupLink("new"), "Quilting", "Ada");
    await expect.poll(named).not.toBe("");
    const first = named();

    // Another recovery key: 0.17.1 leaves what was said by the one before.
    await c.run("new", "old");
    await opens(ada, "old");
    const key = await replacesKey(ada);
    await shutSettings(ada);
    expect(named()).toBe(first);
    await c.run("new");
    await opens(ada, "new");
    await comesBackBy(key, NEXT_PASSWORD, true);

    // Other keys: 0.17.1 leaves nothing.
    await c.run("new", "old");
    await opens(ada, "old");
    await (await privacy(ada)).getByRole("region", { name: "How you're protected" }).getByRole("button", { name: "Change keys…" }).click();
    const change = ada.getByRole("dialog", { name: "Change keys" });
    await change.getByLabel("Recovery key").fill(key);
    await change.getByLabel("New password").fill(OTHER_PASSWORD);
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(change).toHaveCount(0, { timeout: 60_000 });
    await shutSettings(ada);
    expect(named()).toBe("");
    await c.run("new");
    await opens(ada, "new");
    await comesBackBy(key, NEXT_PASSWORD, true);

    // Once the key is typed into this version, it says so again.
    expect(named()).toBe("");
    await (await privacy(ada)).getByRole("button", { name: "Check recovery key…" }).click();
    const check = ada.getByRole("dialog", { name: "Check your recovery key" });
    await check.getByLabel("Recovery key").fill(key);
    await check.getByRole("button", { name: "Check", exact: true }).click();
    await expect(check.getByRole("status")).toContainText("it opens what your server keeps for you");
    await expect.poll(named).not.toBe("");
    await comesBackBy(key, OTHER_PASSWORD, false);
  } finally {
    for (const context of contexts) await context.close();
    await c.stop();
  }
});
