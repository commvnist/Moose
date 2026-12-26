// Private mode in the web app, through the Caddy and the Caddyfile that a
// server runs (deploy/): whoever has the link gets in and stays in, and the
// link's secret goes nowhere others read. And a call through the web's port.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { createECDH } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { networkInterfaces, tmpdir } from "node:os";
import path from "node:path";
import { chromium, expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";
import { watchConsole } from "./console";
import { CALLS as NO_CALLS, CHROMIUM, started, WEBKIT } from "./engine";

const ONE_ADDRESS = "Firefox and WebKit find every name below localhost at 127.0.0.1, and two servers here share a port";

watchConsole();

const FIRST = "11111111111111111111111111111111";
const SECOND = "22222222222222222222222222222222";
/// The call server of these two alone: another server there would take out
/// people it doesn't know.
const CALLS_PORT = PORT + 40;
/// The web's port that `shared` shares with calls, and a call server of its own.
const SHARED = { port: PORT + 23, calls: PORT + 45 };
const work = mkdtempSync(path.join(tmpdir(), "moose-doors-"));

/// A server with its Caddy, as `install.sh` sets them up.
class Site {
  private running: ChildProcess[] = [];
  private started = false;
  readonly origin: string;
  constructor(
    readonly name: string,
    private ip: string,
    private port: number,
    private shared?: typeof SHARED,
  ) {
    this.origin = `https://${name}`;
    const db = this.db;
    execFileSync("psql", [process.env.MOOSE_TEST_DATABASE_URL!, "-qc", `DROP DATABASE IF EXISTS ${db} WITH (FORCE)`, "-c", `CREATE DATABASE ${db}`]);
    const file = readFileSync("../deploy/Caddyfile", "utf8")
      .replace(/^\{\n/m, "{\n\tadmin off\n\tauto_https disable_redirects\n\tskip_install_trust\n")
      .replace(/dynamic a moosed 8080 \{[^}]*\}/, `to 127.0.0.1:${port}`)
      .replace("livekit:7880", `127.0.0.1:${shared?.calls ?? CALLS_PORT}`)
      .replace("servers :443 {", `servers ${ip}:443 {`)
      .replace("import /dev/shm/own-network", "allow 127.0.0.0/8")
      .replace("{$MOOSE_DOMAIN} {\n", `{$MOOSE_DOMAIN} {\n\tbind ${ip}\n`);
    const peers = `
http://127.0.0.1:${port + 10} {
	bind 127.0.0.1
	reverse_proxy https://${ip}:443 {
		header_up Host ${name}
		transport http {
			tls_insecure_skip_verify
			tls_server_name ${name}
		}
	}
}
`;
    writeFileSync(this.caddyfile, file + peers);
  }
  private get db() {
    return `moose_doors_${this.name.split(".")[0]}`;
  }
  private get caddyfile() {
    return path.join(work, `${this.name}.Caddyfile`);
  }
  private env(settings: { door: string; before?: string; private: boolean }) {
    const media = path.join(work, this.db);
    const { port, calls } = this.shared ?? { port: 443, calls: CALLS_PORT };
    mkdirSync(media, { recursive: true });
    return {
      ...process.env,
      MOOSE_DATABASE_URL: `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${this.db}`,
      ...{ MOOSE_DOMAIN: this.name, MOOSE_LISTEN: `127.0.0.1:${this.port}`, MOOSE_WEB_ORIGIN: this.origin, MOOSE_WEB_DIR: "dist", MOOSE_MEDIA_DIR: media },
      ...{ MOOSE_LIVEKIT_URL: `wss://${this.name}${port === 443 ? "" : `:${port}`}/livekit`, MOOSE_LIVEKIT_API_URL: `http://127.0.0.1:${calls}` },
      ...{ MOOSE_LIVEKIT_API_KEY: "moose", MOOSE_LIVEKIT_API_SECRET: "e2e-livekit-secret-of-at-least-32-characters" },
      ...{ MOOSE_DOOR: settings.door, MOOSE_DOOR_BEFORE: settings.before ?? settings.door, MOOSE_PRIVATE: String(settings.private) },
      // Through each other's Caddy, whose certificates only a test takes.
      MOOSE_PEER_ORIGINS: `hidden.localhost=http://127.0.0.1:${PORT + 30},open.localhost=http://127.0.0.1:${PORT + 31}`,
      MOOSE_CALLS_ON_443: this.shared ? "true" : "",
      ...{ MOOSE_BOTS: "yes", MOOSE_TLS: "internal", XDG_DATA_HOME: work, XDG_CONFIG_HOME: work },
    };
  }
  /// Runs it with `settings`, in place of how it ran before. Answers its
  /// setup link the first time.
  async run(settings: { door: string; before?: string; private: boolean }): Promise<string> {
    await this.stop();
    const env = this.env(settings);
    this.running = [
      spawn("../target/debug/moosed", ["serve"], { env, stdio: "ignore" }),
      spawn(process.env.MOOSE_TEST_CADDY!, ["run", "--adapter", "caddyfile", "--config", this.caddyfile], { env, stdio: "ignore" }),
    ];
    if (this.shared) {
      // LiveKit knows a call by which of its addresses it came to: the one it
      // named to the browser.
      const own = Object.values(networkInterfaces()).flat().find((i) => i!.family === "IPv4" && !i!.internal)!.address;
      this.running.push(spawn("../target/debug/moosed", ["front", String(this.shared.port), `${this.ip}:443`, `${own}:${this.shared.calls + 1}`], { stdio: "ignore" }));
    }
    const up = () =>
      execFileSync("curl", ["-sk", "-o", "/dev/null", "-w", "%{http_code}", "--resolve", `${this.name}:443:${this.ip}`, `${this.origin}/${settings.door}/healthz`]).toString();
    await expect.poll(() => { try { return up(); } catch { return "none"; } }, { timeout: 30_000 }).toBe("200");
    if (this.started) return "";
    this.started = true;
    return execFileSync("../target/debug/moosed", ["claim-link"], { env }).toString().match(/https:\S+claim#\S+/)![0];
  }
  async stop() {
    // One that ended by itself, such as a Caddy that couldn't take its port, sends no other "exit".
    const run = this.running.filter((p) => p.exitCode === null && p.signalCode === null);
    await Promise.all(run.map((p) => new Promise<void>((done) => { p.once("exit", () => done()); p.kill(); })));
    this.running = [];
  }
}

test.use({
  // Other engines find the names as the machine does, by its hosts file.
  launchOptions: started([
    "--use-fake-ui-for-media-stream",
    "--use-fake-device-for-media-stream",
    "--ignore-certificate-errors",
    "--host-resolver-rules=MAP hidden.localhost 127.0.0.1, MAP open.localhost 127.0.0.2",
    "--disable-features=LocalNetworkAccessChecks",
  ]),
});

let calls: ChildProcess;
let hidden: Site;
let open: Site;
test.beforeAll(() => {
  if (!process.env.MOOSE_TEST_CADDY) throw new Error("set MOOSE_TEST_CADDY to a Caddy of the version deploy/compose.yaml names");
  calls = spawn("sh", ["scripts/e2e-livekit.sh"], { env: { ...process.env, E2E_LIVEKIT_PORT: String(CALLS_PORT), E2E_PORT: String(PORT + 20) }, stdio: "ignore" });
  hidden = new Site("hidden.localhost", "127.0.0.1", PORT + 20);
  open = new Site("open.localhost", "127.0.0.2", PORT + 21);
});
// Pages left open go on connecting to the servers of the next test, where
// they are strangers, of whom a server lets few in from one address.
test.afterEach(async ({ browser }) => {
  for (const context of browser.contexts()) await context.close();
});

test.afterAll(async () => {
  calls?.kill();
  await Promise.all([hidden?.stop(), open?.stop()]);
});

/// The browsers that tried the private server's door.
const heard = new Set<BrowserContext>();

/// What a browser asked of anyone but the door's own server, and logged.
const told: string[] = [];

async function browserOf(browser: Browser): Promise<BrowserContext> {
  const context = await browser.newContext({ serviceWorkers: "allow", ignoreHTTPSErrors: true });
  const holds = (text: string) => text.includes(FIRST) || text.includes(SECOND);
  context.on("request", (request) => {
    if (request.url() === `https://hidden.localhost/${FIRST}/enter`) heard.add(context);
    const elsewhere = new URL(request.url()).host !== "hidden.localhost" && holds(request.url());
    if (elsewhere || holds(request.headers().referer ?? "")) told.push(`asked ${request.url()}`);
  });
  // A request that failed is the browser's own line, which names its address.
  context.on("console", (message) => holds(message.text()) && !/^Failed to load resource|^WebSocket connection to/.test(message.text()) && told.push(message.text()));
  return context;
}

const box = (page: Page) => page.getByRole("textbox", { name: "Message #general" });
const log = (page: Page) => page.getByRole("log", { name: "Messages in general" });
async function send(page: Page, text: string) {
  await box(page).fill(text, { timeout: 30_000 });
  await box(page).press("Enter");
}

async function shots(page: Page, name: string) {
  const dir = process.env.E2E_SHOTS;
  if (!dir) return;
  for (const [size, width] of [["", 1280], ["-phone", 390]] as const) {
    await page.setViewportSize({ width, height: 800 });
    for (const colorScheme of ["light", "dark"] as const) {
      await page.emulateMedia({ colorScheme });
      await page.waitForTimeout(300);
      await page.screenshot({ path: `${dir}/${name}${size}${colorScheme === "dark" ? "-dark" : ""}.png` });
    }
  }
  await page.setViewportSize({ width: 1280, height: 720 });
}

async function found(page: Page, link: string, name: string, who: string) {
  await page.goto(link);
  await page.getByLabel("Community name").fill(name);
  await page.getByLabel("What should people call you?").fill(who);
  await page.getByLabel("Choose a password").fill("correct horse battery");
  await page.getByRole("button", { name: "Create community" }).click();
  await expect(page.getByRole("heading", { name, exact: true })).toBeVisible({ timeout: 30_000 });
}

async function inviteFrom(page: Page): Promise<string> {
  await page.getByRole("button", { name: /^Invite/ }).first().click();
  const dialog = page.getByRole("dialog", { name: /^Invite/ });
  const link = await dialog.getByLabel("Community invite link").inputValue();
  if (link.includes(FIRST)) await shots(page, "100-private-invite");
  await dialog.getByRole("button", { name: /Close|Done/ }).first().click();
  return link;
}

async function devices(page: Page) {
  await page.getByRole("button", { name: "Settings", exact: true }).click({ timeout: 30_000 });
  const dialog = page.getByRole("dialog", { name: "Settings", exact: true });
  await dialog.getByRole("button", { name: "Privacy and security", exact: true }).click();
  return dialog;
}

const closeSettings = (page: Page) => page.getByRole("dialog", { name: "Settings", exact: true }).getByRole("button", { name: /Close/ }).first().click();

async function ownLink(page: Page, shot = false): Promise<string> {
  const settings = await devices(page);
  if (shot) await shots(page, "101-devices-private");
  await settings.getByRole("button", { name: "Open on another device…" }).click({ timeout: 15_000 });
  const dialog = page.getByRole("dialog", { name: "Open on another device" });
  const link = await dialog.getByLabel("This server's link").inputValue();
  if (shot) await shots(page, "102-own-link");
  await dialog.getByRole("button", { name: "Done" }).click();
  await settings.getByRole("button", { name: /Close/ }).first().click();
  return link;
}

const controlled = (page: Page) => expect.poll(() => page.evaluate(() => navigator.serviceWorker.controller !== null), { timeout: 30_000 }).toBe(true);
const plain = (page: Page) => {
  expect(page.url()).not.toMatch(/[0-9a-f]{32}/);
};

test("people of a private server sign up, link a device, share files and calls, and get in after the link changed", async ({ browser }) => {
  test.skip(WEBKIT, NO_CALLS);
  test.setTimeout(300_000);
  const setup = await hidden.run({ door: FIRST, private: true });
  expect(setup).toContain(`${hidden.origin}/${FIRST}/claim#`);

  const stranger = await (await browserOf(browser)).newPage();
  // Firefox shows an empty answer as an error.
  await stranger.goto(hidden.origin).catch(() => null);
  expect(await stranger.content()).not.toContain("Moose");

  const owners = await browserOf(browser);
  let owner = await owners.newPage();
  await found(owner, setup, "Night owls", "Ada");
  plain(owner);
  await send(owner, "owls only");
  await controlled(owner);
  expect(await ownLink(owner, true)).toBe(`${hidden.origin}/${FIRST}/`);
  const invite = await inviteFrom(owner);
  expect(invite).toContain(`${hidden.origin}/${FIRST}/invite#`);

  // Someone invited signs up.
  const beas = await browserOf(browser);
  let bea = await beas.newPage();
  await bea.goto(invite);
  plain(bea);
  // In the app it needs the way in as well, which this page has from its visitor.
  await expect(bea.getByRole("link", { name: "Open this invite in the app" })).toHaveAttribute("href", invite.replace("https:", "moose:"));
  await bea.getByLabel("What should people call you?").fill("Bea");
  await bea.getByLabel("Choose a password").fill("correct horse battery");
  await bea.getByRole("button", { name: /^Join/ }).last().click();
  await expect(bea.getByRole("heading", { name: "Night owls", exact: true })).toBeVisible({ timeout: 60_000 });
  await send(bea, "hoot");
  await expect(log(owner).getByText("hoot")).toBeVisible({ timeout: 30_000 });
  await controlled(bea);

  // A file goes there and comes back.
  const chooser = owner.waitForEvent("filechooser");
  await owner.getByRole("button", { name: "Attach files" }).click();
  await (await chooser).setFiles({ name: "owls.txt", mimeType: "text/plain", buffer: Buffer.from("barn, tawny") });
  await send(owner, "the list");
  await expect(log(bea).getByText("owls.txt")).toBeVisible({ timeout: 30_000 });
  const download = bea.waitForEvent("download");
  await log(bea).getByRole("button", { name: /owls\.txt/ }).first().click();
  expect(readFileSync((await (await download).path())!, "utf8")).toBe("barn, tawny");

  // A call's address has the door, for a browser that sends no cookie there.
  const calling = bea.waitForEvent("websocket", { predicate: (ws) => ws.url().includes("/livekit/"), timeout: 30_000 });
  await bea.getByRole("button", { name: "Join General" }).click();
  expect((await calling).url()).toContain(`wss://hidden.localhost/${FIRST}/livekit/`);
  await expect(bea.getByRole("region", { name: "Call" })).toContainText("Connected", { timeout: 30_000 });
  await bea.getByRole("button", { name: "Leave call" }).click({ timeout: 30_000 });

  // A second device of the owner's, from the server's link and then one of
  // its own.
  const laptops = await browserOf(browser);
  let laptop = await laptops.newPage();
  await laptop.goto(`${hidden.origin}/${FIRST}/`);
  await expect(laptop.getByRole("heading", { name: /^Welcome/ })).toBeVisible();
  plain(laptop);
  await laptop.getByRole("button", { name: "Use a signed-in device" }).click();
  const link = laptop.getByLabel("Link to open on your signed-in device");
  await expect(link).toHaveValue(/\/link#/, { timeout: 30_000 });
  const linking = await devices(owner);
  await linking.getByRole("button", { name: "Link a device…" }).click();
  const dialog = owner.getByRole("dialog", { name: "Link a device" });
  await dialog.getByLabel("Link from the new device").fill((await link.inputValue()).replace("/link", `/${FIRST}/link`));
  await dialog.getByRole("button", { name: "Continue" }).click();
  await dialog.getByLabel("Code shown on the new device").fill((await laptop.locator(".link-code").textContent({ timeout: 30_000 }))!.trim());
  await dialog.getByRole("button", { name: "Link device" }).click();
  await dialog.getByRole("button", { name: "Done" }).click({ timeout: 30_000 });
  await laptop.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(laptop.getByRole("heading", { name: "Night owls", exact: true })).toBeVisible({ timeout: 60_000 });
  await closeSettings(owner);
  await send(owner, "for the laptop");
  await expect(log(laptop).getByText("for the laptop")).toBeVisible({ timeout: 60_000 });
  await controlled(laptop);

  // A new link, with the old one still good: a device that opens the app
  // meanwhile gets in later though the old link has ended while it was closed.
  await owner.close();
  await bea.close();
  await laptop.close();
  await hidden.run({ door: SECOND, before: FIRST, private: true });
  bea = await beas.newPage();
  await bea.goto(hidden.origin);
  await expect.poll(() => ownDoor(bea), { timeout: 30_000 }).toBe(SECOND);
  await bea.close();
  await hidden.run({ door: SECOND, private: true });
  bea = await beas.newPage();
  await bea.goto(hidden.origin);
  await send(bea, "still here");
  await expect(log(bea).locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });
  await bea.reload();
  await expect(log(bea).getByText("still here")).toBeVisible({ timeout: 30_000 });

  // One that was closed the whole time keeps its app and what it had, is told
  // what to do, and goes on with the new link.
  laptop = await laptops.newPage();
  await laptop.goto(hidden.origin);
  await expect(laptop.getByText("hidden.localhost doesn't let this device in")).toBeVisible({ timeout: 60_000 });
  await expect(log(laptop).getByText("for the laptop")).toBeVisible();
  // Ada owns the community, so there may be nobody else to ask.
  const notice = laptop.locator(".link-state p");
  await expect(notice).toContainText("sudo moose private link");
  await expect(notice).toContainText("Open on another device");
  const [above, list] = await Promise.all([notice.boundingBox(), log(laptop).boundingBox()]);
  expect(above!.y + above!.height).toBeLessThanOrEqual(list!.y);
  await shots(laptop, "103-kept-out");
  await laptop.goto(`${hidden.origin}/${SECOND}/`);
  await expect(log(laptop).getByText("still here")).toBeVisible({ timeout: 60_000 });
  plain(laptop);
  await expect.poll(() => ownDoor(laptop), { timeout: 30_000 }).toBe(SECOND);

  // As the apps open a link: at the page's own address, without a new page.
  owner = await owners.newPage();
  await owner.goto(hidden.origin);
  await expect(owner.getByText("hidden.localhost doesn't let this device in")).toBeVisible({ timeout: 60_000 });
  await owner.evaluate((door) => (location.hash = `!${door}`), SECOND);
  await expect(log(owner).getByText("still here")).toBeVisible({ timeout: 60_000 });
  plain(owner);
  expect(told).toEqual([]);
});

const THIRD = "33333333333333333333333333333333";
const toHome = (page: Page) =>
  page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
const chats = (page: Page) => page.getByRole("navigation", { name: "Conversations" });
async function befriend(from: Page, to: Page, address: string, name: string) {
  await toHome(from);
  await from.getByLabel("Add a friend by their address").fill(address);
  await from.getByRole("button", { name: "Send request" }).click();
  await toHome(to);
  await chats(to).getByRole("button", { name: /^Friends/ }).click();
  const asks = to.getByRole("region", { name: "Friend requests" });
  await expect(asks).toContainText(name, { timeout: 30_000 });
  await asks.getByRole("button", { name: "Accept" }).click();
  const friends = from.getByRole("region", { name: "Your friends" });
  await chats(from).getByRole("button", { name: /^Friends/ }).click();
  await friends.getByRole("button", { name: "Message" }).last().click({ timeout: 60_000 });
}
/// Says `text` to `whom`, who reads it in the conversation with `from`.
async function direct([page, from]: [Page, string], [reader, whom]: [Page, string], text: string) {
  const field = page.getByRole("textbox", { name: `Message ${whom}` });
  await field.fill(text, { timeout: 60_000 });
  await field.press("Enter");
  const heads = chats(reader).getByRole("button", { name: new RegExp(`^${from}`) });
  await heads.first().click({ timeout: 60_000 });
  await expect(reader.getByRole("log", { name: `Messages in ${from}` }).getByText(text)).toBeVisible({ timeout: 60_000 });
}

test("a friend elsewhere answers someone on a private server, hears of its new link, and two private servers' people talk", async ({ browser }) => {
  test.skip(!CHROMIUM, ONE_ADDRESS);
  test.setTimeout(300_000);
  await Promise.all([hidden.stop(), open.stop()]);
  hidden = new Site("hidden.localhost", "127.0.0.1", PORT + 20);
  open = new Site("open.localhost", "127.0.0.2", PORT + 21);
  const [adas, eves, beas] = [await browserOf(browser), await browserOf(browser), await browserOf(browser)];
  const [ada, eve, bea] = [await adas.newPage(), await eves.newPage(), await beas.newPage()];
  const tried = new Set<string>();
  eves.on("request", (r) => r.url().startsWith("https://hidden.localhost/") && tried.add(r.url()));
  // What Eve's app has read of its inbox, it deletes there.
  let read = 0;
  eves.on("request", (r) => void (r.method() === "DELETE" && /\/v1\/inbox\/\d+$/.test(r.url()) && read++));
  // What goes through the other server names no door.
  adas.on("request", (r) => {
    if (r.url().startsWith("https://open.localhost/") && /1{32}|2{32}/.test(r.postData() ?? "")) told.push(`sent ${r.url()}`);
  });
  await found(ada, await hidden.run({ door: FIRST, private: true }), "Night owls", "Ada");
  await found(eve, await open.run({ door: THIRD, private: false }), "Day birds", "Eve");
  const invite = await inviteFrom(ada);

  // The one who accepts hosts the conversation: on Eve's server, so that
  // she has only Ada's word for the way to Ada's.
  await befriend(ada, eve, "eve@open.localhost", "Ada");
  await direct([ada, "Ada"], [eve, "Eve"], "from behind the wall");
  await direct([eve, "Eve"], [ada, "Ada"], "and back");
  expect(tried).toContain(`https://hidden.localhost/${FIRST}/enter`);

  const before = read;
  await hidden.run({ door: SECOND, before: FIRST, private: true });
  await expect.poll(() => read, { timeout: 90_000 }).toBeGreaterThan(before);
  // The door she has does until it ends; then she gets in by the new one.
  expect([...tried].filter((url) => url.includes(SECOND))).toEqual([]);
  await hidden.run({ door: SECOND, private: true });
  await eve.reload();
  // Her app asks Ada's server only once it needs it: here, for an address.
  await toHome(eve);
  await chats(eve).getByRole("button", { name: /^Friends/ }).click();
  await eve.getByLabel("Add a friend by their address").fill("ada@hidden.localhost");
  await eve.getByRole("button", { name: "Send request" }).click();
  await expect.poll(() => tried.has(`https://hidden.localhost/${SECOND}/enter`), { timeout: 30_000 }).toBe(true);
  await chats(eve).getByRole("button", { name: /^Ada/ }).first().click();

  // A new device of Eve's has it from her account.
  const another = await browserOf(browser);
  const asked = new Set<string>();
  another.on("request", (r) => asked.add(r.url()));
  const tablet = await another.newPage();
  await tablet.goto(`${open.origin}/`);
  await tablet.getByLabel("Your name here").fill("eve");
  await tablet.getByLabel("Password").fill("correct horse battery");
  await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
  await toHome(tablet);
  await chats(tablet).getByRole("button", { name: /^Ada/ }).first().click({ timeout: 60_000 });
  await direct([tablet, "Eve"], [ada, "Ada"], "from a new device");
  await expect.poll(() => asked.has(`https://hidden.localhost/${SECOND}/enter`), { timeout: 60_000 }).toBe(true);
  expect(asked).not.toContain(`https://hidden.localhost/${FIRST}/enter`);

  // Eve's server turns private too, and Ada hears its door from her.
  await open.run({ door: THIRD, private: true });
  await direct([eve, "Eve"], [ada, "Ada"], "now behind one as well");
  await direct([ada, "Ada"], [eve, "Eve"], "still here");

  // Someone else of Ada's server has the link of Eve's, and asks her.
  await bea.goto(invite.replace(FIRST, SECOND));
  await bea.getByLabel("What should people call you?").fill("Bea");
  await bea.getByLabel("Choose a password").fill("correct horse battery");
  await bea.getByRole("button", { name: /^Join/ }).last().click();
  await expect(box(bea)).toBeVisible({ timeout: 60_000 });
  await bea.getByRole("button", { name: "Add a server" }).click();
  const add = bea.getByRole("dialog", { name: "Add a server" });
  await add.getByLabel("Invite link").fill(`https://open.localhost/${THIRD}/`);
  await add.getByRole("button", { name: "Continue" }).click();
  await expect(add).toContainText("You can now add friends there by their address.", { timeout: 15_000 });
  await add.getByRole("button", { name: /Close|Cancel/ }).first().click();
  await befriend(bea, eve, "eve@open.localhost", "Bea");
  await direct([bea, "Bea"], [eve, "Eve"], "between two walls");
  await direct([eve, "Eve"], [bea, "Bea"], "heard");
  expect(told).toEqual([]);
});

/// Changes the keys of who is signed in on `page`, with the recovery key it still shows.
async function changeKeys(page: Page) {
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("dialog", { name: "Settings", exact: true }).getByRole("button", { name: "Privacy and security", exact: true }).click();
  await page.getByRole("button", { name: "Save recovery key…" }).click({ timeout: 30_000 });
  const shown = page.getByRole("dialog", { name: "Save your recovery key" });
  const recovery = (await shown.locator("code.recovery-key").textContent())!.trim();
  await shown.getByRole("button", { name: "Close" }).click();
  await page.getByRole("button", { name: "Change keys…" }).click();
  const dialog = page.getByRole("dialog", { name: "Change keys" });
  await dialog.getByLabel("Recovery key").fill(recovery);
  await dialog.getByLabel("New password").fill("staple horse battery");
  await dialog.getByRole("button", { name: "Change keys" }).click();
  await expect.poll(() => dialog.allInnerTexts(), { timeout: 60_000 }).toEqual([]);
  await closeSettings(page);
}

test("a friend whose checked keys changed hears the link again only once that is acknowledged, and a refusal after one's own change isn't the last word", async ({ browser }) => {
  test.skip(!CHROMIUM, ONE_ADDRESS);
  test.setTimeout(300_000);
  await Promise.all([hidden.stop(), open.stop()]);
  hidden = new Site("hidden.localhost", "127.0.0.1", PORT + 20);
  open = new Site("open.localhost", "127.0.0.2", PORT + 21);
  const [adas, eves] = [await browserOf(browser), await browserOf(browser)];
  // Keys are changed with a password alone, as where there are no passkeys.
  for (const each of [adas, eves]) await each.addInitScript(() => Reflect.deleteProperty(globalThis, "PublicKeyCredential"));
  const [ada, eve] = [await adas.newPage(), await eves.newPage()];
  // What Ada's app sent to Eve's inbox, and what came of it. She writes
  // nothing meanwhile, so it is the link alone.
  const sent: number[] = [];
  adas.on("response", (r) => void (r.request().method() === "POST" && new URL(r.url()).pathname === "/v1/inbox/eve" && sent.push(r.status())));
  await found(ada, await hidden.run({ door: FIRST, private: true }), "Night owls", "Ada");
  await found(eve, await open.run({ door: THIRD, private: false }), "Day birds", "Eve");
  await befriend(ada, eve, "eve@open.localhost", "Ada");
  await direct([ada, "Ada"], [eve, "Eve"], "before any change");
  await direct([eve, "Eve"], [ada, "Ada"], "and back");
  await chats(ada).getByRole("button", { name: /^Friends/ }).click();
  await ada.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Verify Eve" }).click();
  const check = ada.getByRole("dialog", { name: "Verify Eve" });
  await check.getByRole("button", { name: "Mark as verified" }).click();
  await check.getByRole("button", { name: "Done" }).click();

  await changeKeys(eve);
  await chats(ada).getByRole("button", { name: /^Eve/ }).first().click();
  const changed = ada.getByText("Eve's safety number changed.");
  await expect(changed).toBeVisible({ timeout: 90_000 });
  // Her app follows the new keys at once, and tells the link at each start.
  // The place is kept just after it shows: a reload sooner than anyone
  // could make it would find the one before.
  await ada.waitForTimeout(1_000);
  sent.length = 0;
  await ada.reload();
  await expect(changed).toBeVisible({ timeout: 60_000 });
  await ada.waitForTimeout(8_000);
  expect(sent).toEqual([]);
  // The link is the one Eve had; under her new keys she is told it anew.
  await ada.getByRole("button", { name: "Continue" }).click();
  await expect.poll(() => sent.filter((status) => status < 300).length, { timeout: 60_000 }).toBeGreaterThan(0);
  await direct([ada, "Ada"], [eve, "Eve"], "with the new keys");

  // With Eve away, her server knows Ada's new keys from nobody: it refuses.
  await eve.close();
  await changeKeys(ada);
  sent.length = 0;
  await hidden.run({ door: SECOND, before: FIRST, private: true });
  await ada.reload();
  await expect.poll(() => sent.filter((status) => status === 403).length, { timeout: 90_000 }).toBeGreaterThan(0);
  const back = await eves.newPage();
  await back.goto(`${open.origin}/`);
  await toHome(back);
  await chats(back).getByRole("button", { name: /^Ada/ }).first().click({ timeout: 60_000 });
  await expect(back.getByText("Ada's safety number changed.")).toBeVisible({ timeout: 90_000 });
  sent.length = 0;
  await ada.reload();
  await expect.poll(() => sent.filter((status) => status < 300).length, { timeout: 90_000 }).toBeGreaterThan(0);
  expect(told).toEqual([]);
});

/// The door the app keeps for its own server.
const ownDoor = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<string | null>((done) => {
        const opening = indexedDB.open("moose-door");
        opening.onsuccess = () => {
          const read = opening.result.transaction("ways").objectStore("ways").get(location.host);
          read.onsuccess = () => {
            opening.result.close();
            done(read.result?.door ?? null);
          };
        };
      }),
  );

test("a server that isn't private shows no door, and someone from another server still gets in once it is", async ({ browser }) => {
  test.skip(!CHROMIUM, ONE_ADDRESS);
  test.setTimeout(240_000);
  await Promise.all([hidden.stop(), open.stop()]);
  hidden = new Site("hidden.localhost", "127.0.0.1", PORT + 20);
  open = new Site("open.localhost", "127.0.0.2", PORT + 21);
  const setup = await hidden.run({ door: FIRST, private: false });
  const owner = await (await browserOf(browser)).newPage();
  await found(owner, setup, "Night owls", "Ada");
  const settings = await devices(owner);
  await expect(settings.getByRole("button", { name: "Link a device…" })).toBeVisible();
  await expect(settings.getByRole("button", { name: "Open on another device…" })).toHaveCount(0);
  await settings.getByRole("button", { name: /Close/ }).first().click();
  const invite = await inviteFrom(owner);
  expect(invite).toMatch(/^https:\/\/hidden\.localhost\/invite#/);

  const eves = await browserOf(browser);
  const eve = await eves.newPage();
  await found(eve, await open.run({ door: "33333333333333333333333333333333", private: false }), "Day birds", "Eve");
  await eve.getByRole("button", { name: "Add a server" }).click();
  await eve.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(invite);
  await eve.getByRole("dialog", { name: "Add a server" }).getByRole("button", { name: "Continue" }).click();
  await eve.getByRole("dialog", { name: "Join Night owls" }).getByRole("button", { name: "Join Night owls" }).click();
  await expect(eve.getByRole("heading", { name: "Night owls", exact: true })).toBeVisible({ timeout: 60_000 });
  await send(eve, "from elsewhere");
  await expect(log(owner).getByText("from elsewhere")).toBeVisible({ timeout: 30_000 });
  // As a member she is told the door, before it is needed.
  await expect.poll(() => heard.has(eves), { timeout: 30_000 }).toBe(true);
  await controlled(eve);

  // The window of a move opens at the click, however slow that server is to
  // answer: a browser blocks one that comes later.
  await eve.evaluate(() => {
    const post = Worker.prototype.postMessage;
    Worker.prototype.postMessage = function (this: Worker, ...sent: any[]) {
      const now = () => post.apply(this, sent as [any]);
      if (JSON.stringify(sent[0]).includes('"linkTo"')) setTimeout(now, 6_000);
      else now();
    };
    let clicked = 0;
    addEventListener("click", () => (clicked = performance.now()), true);
    window.open = () => {
      document.title = performance.now() - clicked < 1_000 ? "opened at the click" : "opened late";
      return null;
    };
  });
  await eve.getByRole("button", { name: "Settings", exact: true }).click();
  const moving = eve.getByRole("dialog", { name: "Settings", exact: true });
  await moving.getByRole("button", { name: "Account", exact: true }).click();
  await moving.getByRole("button", { name: "Move home…" }).click();
  await eve.getByRole("button", { name: "Make this my home" }).click();
  const agreeing = eve.getByRole("dialog", { name: /^Make .* your home\?$/ });
  await agreeing.getByLabel("Your password").fill("correct horse battery", { timeout: 15_000 });
  await agreeing.getByRole("button", { name: "Next" }).click();
  await agreeing.getByRole("button", { name: "Hand over my account" }).click({ timeout: 15_000 });
  await expect(eve).toHaveTitle(/^opened/, { timeout: 15_000 });
  expect(await eve.title()).toBe("opened at the click");

  await eve.close();
  await hidden.run({ door: FIRST, private: true });
  const again = await eves.newPage();
  await again.goto(open.origin);
  await again.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Night owls/ }).click({ timeout: 30_000 });
  await expect(again.getByRole("heading", { name: "Night owls", exact: true })).toBeVisible();
  await send(again, "through the door");
  await expect(log(owner).getByText("through the door")).toBeVisible({ timeout: 60_000 });
  // The invite she can make there now has it; one from before is of no use.
  expect(told).toEqual([]);

  // Someone else joins there from the address the apps make of an invite.
  const code = new URL(invite).hash.slice(1);
  const finns = await browserOf(browser);
  const finn = await finns.newPage();
  await again.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Day birds/ }).click();
  await finn.goto(await inviteFrom(again));
  await finn.getByLabel("What should people call you?").fill("Finn");
  await finn.getByLabel("Choose a password").fill("correct horse battery");
  await finn.getByRole("button", { name: /^Join/ }).last().click();
  // An invite's page has the community's name too; only the app has this.
  await expect(box(finn)).toBeVisible({ timeout: 60_000 });
  await finn.goto(`${open.origin}/join?server=hidden.localhost#${code}!${FIRST}`);
  await finn.getByRole("dialog", { name: "Join Night owls" }).getByRole("button", { name: "Join Night owls" }).click({ timeout: 30_000 });
  await expect(finn.getByRole("heading", { name: "Night owls", exact: true })).toBeVisible({ timeout: 60_000 });
  plain(finn);
  expect(told).toEqual([]);
});

const rail = (page: Page, name: RegExp) => page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name });
async function goesTo(page: Page, name: string) {
  await rail(page, new RegExp(`^${name}`)).click({ timeout: 60_000 });
  await expect(page.getByRole("heading", { name, exact: true })).toBeVisible({ timeout: 30_000 });
}
async function adds(page: Page, invite: string, name: string) {
  await page.getByRole("button", { name: "Add a server" }).click();
  await page.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(invite);
  await page.getByRole("dialog", { name: "Add a server" }).getByRole("button", { name: "Continue" }).click();
  await page.getByRole("dialog", { name: `Join ${name}` }).getByRole("button", { name: `Join ${name}` }).click();
  await expect(page.getByRole("heading", { name, exact: true })).toBeVisible({ timeout: 60_000 });
}
/// A new server in place of the one tests before this used.
async function anew(site: Site): Promise<Site> {
  await site.stop();
  return site === hidden ? new Site("hidden.localhost", "127.0.0.1", PORT + 20) : new Site("open.localhost", "127.0.0.2", PORT + 21);
}
test("an account moves its home from a private server to another one, signs in at the old one to have it back, and gets into both communities each time", async ({ browser }) => {
  test.skip(!CHROMIUM, ONE_ADDRESS);
  test.setTimeout(300_000);
  hidden = await anew(hidden);
  open = await anew(open);
  told.length = 0;
  const owners = await browserOf(browser);
  const ada = await owners.newPage();
  await found(ada, await hidden.run({ door: FIRST, private: true }), "Night owls", "Ada");
  const invite = await inviteFrom(ada);
  const eve = await (await browserOf(browser)).newPage();
  await found(eve, await open.run({ door: THIRD, private: false }), "Day birds", "Eve");
  await adds(ada, await inviteFrom(eve), "Day birds");
  await send(ada, "from the private server");
  await expect(log(eve).getByText("from the private server")).toBeVisible({ timeout: 60_000 });
  const bea = await (await browserOf(browser)).newPage();
  await bea.goto(invite);
  await bea.getByLabel("What should people call you?").fill("Bea");
  await bea.getByLabel("Choose a password").fill("correct horse battery");
  await bea.getByRole("button", { name: /^Join/ }).last().click();
  await expect(box(bea)).toBeVisible({ timeout: 60_000 });

  /// Moves the account of `page` to the only server offered.
  const moves = async (page: Page, to: Site) => {
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await page.getByRole("dialog", { name: "Settings", exact: true }).getByRole("button", { name: "Account", exact: true }).click();
    await page.getByRole("button", { name: "Move home…" }).click();
    const dialog = page.getByRole("dialog", { name: "Move home" });
    await dialog.getByRole("button", { name: "Make this my home" }).click();
    const agreeing = page.getByRole("dialog", { name: /^Make .* your home\?$/ });
    await agreeing.getByLabel("Your password").fill("correct horse battery");
    await agreeing.getByRole("button", { name: "Next" }).click();
    const [moving] = await Promise.all([
      page.context().waitForEvent("page"),
      agreeing.getByRole("button", { name: "Hand over my account" }).click(),
    ]);
    await moving.getByRole("button", { name: "Move it here" }).click({ timeout: 30_000 });
    await moving.getByLabel("Choose a password").fill("correct horse battery staple", { timeout: 30_000 });
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(rail(moving, /^Night owls/)).toBeVisible({ timeout: 60_000 });
    plain(moving);
    await expect(dialog.getByRole("status")).toContainText(`It's ada@${to.name} now.`, { timeout: 60_000 });
    await dialog.getByRole("button", { name: "Done" }).click();
    await closeSettings(page);
    return moving;
  };
  /// `page` writes in the communities, and somebody in each reads it.
  const writes = async (page: Page, text: string, places = ["Night owls", "Day birds"]) => {
    for (const name of places) {
      const reader = name === "Night owls" ? bea : eve;
      await goesTo(page, name);
      await send(page, `${text}, ${name}`);
      await expect(log(reader).getByText(`${text}, ${name}`)).toBeVisible({ timeout: 60_000 });
    }
  };
  const signsIn = async (link: string, password = "correct horse battery staple") => {
    const page = await (await browserOf(browser)).newPage();
    await page.goto(link);
    await page.getByLabel("Your name here").fill("ada");
    await page.getByLabel("Password").fill(password);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(rail(page, /^Day birds/)).toBeVisible({ timeout: 60_000 });
    return page;
  };

  const away = await moves(ada, open);
  await writes(away, "moved out");
  // The page left behind sends nothing to the home it had.
  await writes(ada, "on the page left behind", ["Day birds"]);
  // A device that was never at the private server.
  await writes(await signsIn(`${open.origin}/`), "from a new device");

  // Back at the server she left she has an account: signing in to it, with
  // the password it has, makes it her home again.
  const back = await signsIn(`${hidden.origin}/${FIRST}/`, "correct horse battery");
  await expect(back.locator(".me-open")).toContainText("ada@hidden.localhost", { timeout: 60_000 });
  await writes(back, "moved back");
  // The page at the home in between goes on in both.
  await writes(away, "from the home in between");
  expect(told).toEqual([]);
});

test("a webhook at a private server has the door in its address, and gets nowhere without it", async ({ browser }) => {
  test.setTimeout(180_000);
  hidden = await anew(hidden);
  const ada = await (await browserOf(browser)).newPage();
  await found(ada, await hidden.run({ door: FIRST, private: true }), "Night owls", "Ada");
  await ada.getByRole("button", { name: "Community settings" }).click();
  await ada.getByRole("button", { name: "Webhooks", exact: true }).click();
  await ada.getByRole("button", { name: "New webhook…" }).click();
  await ada.getByLabel("Webhook name").fill("Deploys");
  await ada.getByRole("button", { name: "Create webhook" }).click();
  const url = await ada.getByLabel("URL of Deploys").inputValue({ timeout: 30_000 });
  expect(url).toMatch(new RegExp(`^${hidden.origin}/${FIRST}/v1/hooks/`));
  await ada.getByRole("button", { name: "Close" }).click();
  const post = (to: string, content: string) =>
    execFileSync("curl", ["-sk", "-o", "/dev/null", "-w", "%{http_code}", "--resolve", "hidden.localhost:443:127.0.0.1", "-H", "content-type: application/json", "-d", JSON.stringify({ content }), to]).toString();
  expect(post(url.replace(`/${FIRST}`, ""), "no door")).toBe("404");
  expect(post(url, "Deploy finished")).toBe("204");
  await expect(log(ada).locator(".message", { hasText: "Deploy finished" })).toContainText("Deploys", { timeout: 60_000 });
  await expect(log(ada).getByText("no door")).toHaveCount(0);
});

test("a file chosen while the server is away waits in the message, and goes with it once the server is back", async ({ browser }) => {
  test.skip(!CHROMIUM, ONE_ADDRESS);
  test.setTimeout(180_000);
  open = await anew(open);
  const ada = await (await browserOf(browser)).newPage();
  await found(ada, await open.run({ door: FIRST, private: false }), "Night owls", "Ada");
  await send(ada, "all here");
  await expect(log(ada).locator(".message:not(.pending)", { hasText: "all here" })).toHaveCount(1, { timeout: 30_000 });

  // Long enough for the page to have tried again, and more than once.
  await open.stop();
  const chips = ada.getByRole("list", { name: "Files to send" });
  await ada.locator('form input[type="file"]').setInputFiles({ name: "minutes.txt", mimeType: "text/plain", buffer: Buffer.from("all agreed") });
  await expect(chips).toContainText("minutes.txt");
  await ada.waitForTimeout(12_000);
  await expect(chips).toContainText("minutes.txt");
  await expect(ada.getByText("Try again")).toHaveCount(0);

  await open.run({ door: FIRST, private: false });
  await expect(chips.getByRole("progressbar")).toHaveCount(0, { timeout: 60_000 });
  await expect(chips).toContainText("minutes.txt");
  await send(ada, "the minutes");
  const message = log(ada).locator(".message:not(.pending)", { hasText: "the minutes" });
  await expect(message).toContainText("minutes.txt", { timeout: 30_000 });
});

test("with the app closed, a push from a private server shows, and a click on it opens the place it names", async ({ browser }) => {
  test.skip(!CHROMIUM, "a push is handed over by Chromium's own tools");
  test.setTimeout(240_000);
  hidden = await anew(hidden);
  open = await anew(open);
  told.length = 0;
  const context = await browserOf(browser);
  await context.grantPermissions(["notifications"], { origin: hidden.origin });
  // No push service is reached from here, and a browser without a screen says
  // that notifications are blocked: both stood in for.
  await context.addInitScript(() => {
    Object.defineProperty(Notification, "permission", { get: () => "granted" });
    Notification.requestPermission = async () => "granted";
    if (typeof PushManager === "undefined") return;
    const b64 = (bytes: ArrayBuffer | Uint8Array<ArrayBuffer>) => btoa(String.fromCharCode(...new Uint8Array(bytes))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
    let made: unknown = null;
    PushManager.prototype.getSubscription = async () => made as PushSubscription | null;
    PushManager.prototype.subscribe = async (options) => {
      const pair = (await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, ["deriveBits"])) as CryptoKeyPair;
      const keys = { p256dh: b64(await crypto.subtle.exportKey("raw", pair.publicKey)), auth: b64(crypto.getRandomValues(new Uint8Array(16))) };
      const key = options!.applicationServerKey as Uint8Array<ArrayBuffer>;
      made = { endpoint: "https://push.example/for-ada", options: { applicationServerKey: key.slice().buffer }, toJSON: () => ({ keys }), unsubscribe: async () => true };
      return made as PushSubscription;
    };
  });
  const ada = await context.newPage();
  await found(ada, await hidden.run({ door: FIRST, private: true }), "Night owls", "Ada");
  await controlled(ada);
  const eve = await (await browserOf(browser)).newPage();
  await found(eve, await open.run({ door: THIRD, private: false }), "Day birds", "Eve");
  await adds(ada, await inviteFrom(eve), "Day birds");
  await ada.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = ada.getByRole("dialog", { name: "Settings", exact: true });
  await settings.getByRole("button", { name: "Notifications", exact: true }).click();
  await settings.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect(settings.getByText("They reach this device with", { exact: false })).toBeVisible({ timeout: 30_000 });
  await closeSettings(ada);
  await goesTo(ada, "Night owls");
  const named = (at = ada) =>
    at.evaluate(
      () =>
        new Promise<{ id: string; place: string; name?: string }[]>((done) => {
          const opening = indexedDB.open("moose-push");
          opening.onsuccess = () => {
            const read = opening.result.transaction("names").objectStore("names").getAll();
            read.onsuccess = () => {
              opening.result.close();
              done(read.result);
            };
          };
        }),
    );
  await expect.poll(async () => (await named()).map((n) => n.name), { timeout: 30_000 }).toContain("Day birds");
  const { id } = (await named()).find((n) => n.name === "Day birds")!;

  const blank = await context.newPage();
  await ada.close();
  // As a browser that forgot the server's cookie: the app has the door.
  await context.clearCookies();
  const worker = context.serviceWorkers().find((w) => w.url().startsWith(hidden.origin))!;
  await worker.evaluate(() => {
    const shown: unknown[] = [];
    const opened: string[] = [];
    Object.assign(globalThis, { shown, opened });
    const scope = globalThis as any;
    scope.registration.showNotification = async (title: string, how: object) => void shown.push({ title, ...how });
    scope.clients.openWindow = async (url: string) => void opened.push(url);
  });
  const cdp = await context.newCDPSession(blank);
  const registered = new Promise<string>((done) =>
    cdp.on("ServiceWorker.workerRegistrationUpdated", ({ registrations }) => {
      const ours = registrations.find((r) => r.scopeURL.startsWith(hidden.origin));
      if (ours) done(ours.registrationId);
    }),
  );
  await cdp.send("ServiceWorker.enable");
  const push = async () => cdp.send("ServiceWorker.deliverPushMessage", { origin: hidden.origin, registrationId: await registered, data: JSON.stringify({ t: id, k: "message" }) });
  const shown = () => worker.evaluate(() => (globalThis as any).shown as { title: string; body: string; silent: boolean }[]);
  const heard = ["New message", "In Day birds", false];
  await push();
  await expect.poll(async () => (await shown()).map((n) => [n.title, n.body, n.silent]), { timeout: 30_000 }).toEqual([heard]);
  // Its click, which only a person can make.
  await worker.evaluate(async () => {
    const scope = globalThis as any;
    const click = new Event("notificationclick");
    let done: unknown;
    Object.assign(click, { notification: { data: scope.shown[0].data, close() {} }, waitUntil: (p: unknown) => (done = p) });
    scope.dispatchEvent(click);
    await done;
  });
  const [address] = await worker.evaluate(() => (globalThis as any).opened as string[]);
  expect(address).not.toContain(FIRST);
  const page = await context.newPage();
  await page.goto(new URL(address, hidden.origin).href);
  await expect(page.getByRole("heading", { name: "Day birds", exact: true })).toBeVisible({ timeout: 60_000 });
  plain(page);
  await send(page, "opened by a push");
  await expect(log(eve).getByText("opened by a push")).toBeVisible({ timeout: 60_000 });
  await goesTo(page, "Night owls");
  await send(page, "and here too");
  await expect(log(page).locator(".message:not(.pending)", { hasText: "and here too" })).toBeVisible({ timeout: 60_000 });

  // At do not disturb the next one makes no sound, with the app closed again.
  await page.locator(".me-open").click();
  await page.getByRole("dialog", { name: "Your status" }).getByRole("radio", { name: /^Do not disturb/ }).check();
  await page.keyboard.press("Escape");
  await expect
    .poll(() => worker.evaluate(() => (globalThis as any).placeOf("quiet")), { timeout: 30_000 })
    .not.toBe(null);
  await page.close();
  await push();
  await expect.poll(async () => (await shown()).map((n) => [n.title, n.body, n.silent]), { timeout: 30_000 }).toEqual([heard, ["New message", "In Day birds", true]]);

  // Once left, the place isn't named for a push any more.
  const last = await context.newPage();
  await last.goto(hidden.origin);
  await goesTo(last, "Day birds");
  expect((await named(last)).map((n) => n.name)).toContain("Day birds");
  await last.getByRole("button", { name: "Community settings" }).click();
  await last.getByRole("button", { name: "Leave Day birds" }).click();
  await last.getByRole("alertdialog").locator(".actions > button").last().click();
  await expect.poll(async () => (await named(last)).map((n) => n.name), { timeout: 30_000 }).not.toContain("Day birds");
  expect((await named(last)).map((n) => n.name)).toContain("Night owls");
  expect(told).toEqual([]);
});

test("the Android app's own line brings its pushes at once through Caddy, also of a private server", async ({ browser }) => {
  test.setTimeout(180_000);
  hidden = await anew(hidden);
  const setup = await hidden.run({ door: FIRST, private: true });
  const context = await browserOf(browser);
  const phone = createECDH("prime256v1");
  const line = "ab".repeat(32);
  await context.addInitScript(
    (made) => {
      const bridge = {
        onmessage: null as ((event: { data: string }) => void) | null,
        postMessage(text: string) {
          const [id, call] = text.split(" ");
          const state = { allowed: "yes", by: "Moose", endpoint: made.endpoint, waits: false, own: true, others: false, awake: true };
          setTimeout(() => bridge.onmessage?.({ data: JSON.stringify({ id, ...(call === "register" ? { ...made, by: "Moose" } : state) }) }));
        },
      };
      Object.assign(globalThis, { moosePush: bridge });
    },
    { endpoint: `moose-line:${line}`, p256dh: phone.generateKeys().toString("base64url"), auth: "A".repeat(22) },
  );
  const page = await context.newPage();
  await found(page, setup, "Night owls", "Ada");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await settings.getByRole("button", { name: "Notifications", exact: true }).click();
  await settings.getByRole("checkbox", { name: /Show notifications/ }).check();
  await expect(settings.getByText("They reach this device with Moose closed too", { exact: false })).toBeVisible({ timeout: 15_000 });

  // As PushLine.java asks: with the door, and nothing packed.
  const ask = (door: string) => {
    const args = ["-skN", "-i", "--max-time", "60", "--resolve", "hidden.localhost:443:127.0.0.1", "-H", "Accept-Encoding: identity", "-H", `Authorization: Bearer ${line}`];
    const running = spawn("curl", [...args, ...(door ? ["-H", `Cookie: __Host-way=${door}`] : []), `${hidden.origin}/v1/push/listen?every=60`]);
    const got = { text: "", at: 0 };
    running.stdout.on("data", (part) => Object.assign(got, { text: got.text + part, at: Date.now() }));
    return { got, stop: () => running.kill() };
  };
  const stranger = ask("");
  await expect.poll(() => stranger.got.text).toContain(" 404");
  const listening = ask(FIRST);
  await expect.poll(() => listening.got.text).toContain("text/event-stream");
  expect(listening.got.text).not.toMatch(/content-encoding/i);

  // A new sign-in is said to every device at once.
  const other = await (await browserOf(browser)).newPage();
  await other.goto(`${hidden.origin}/${FIRST}/`);
  await other.getByLabel("Your name here").fill("ada");
  await other.getByLabel("Password").fill("correct horse battery");
  const from = Date.now();
  await other.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect.poll(() => listening.got.text, { timeout: 30_000 }).toMatch(/^id: \S+\ndata: \S+\n\n/m);
  expect(listening.got.at - from).toBeLessThan(15_000);
  listening.stop();
});

test("a friend whose app is 0.15.2 and someone on a private server write each other", async ({ browser }) => {
  test.skip(!CHROMIUM, ONE_ADDRESS);
  test.skip(!process.env.E2E_OLD_APP, "needs the web app of 0.15.2");
  test.setTimeout(240_000);
  hidden = await anew(hidden);
  open = await anew(open);
  told.length = 0;
  const olds = await browser.newContext({ serviceWorkers: "block", ignoreHTTPSErrors: true });
  const types: Record<string, string> = { html: "text/html", js: "text/javascript", css: "text/css", wasm: "application/wasm", svg: "image/svg+xml" };
  await olds.route(
    (url) => url.origin === open.origin && !/^\/(v1|healthz|\.well-known|livekit)/.test(url.pathname),
    (route) => {
      const asked = new URL(route.request().url()).pathname;
      const file = /\.\w+$/.test(asked) ? asked : "/index.html";
      return route.fulfill({ body: readFileSync(`${process.env.E2E_OLD_APP}${file}`), contentType: types[file.split(".").at(-1)!] ?? "application/octet-stream" });
    },
  );
  const [ada, eve] = [await (await browserOf(browser)).newPage(), await olds.newPage()];
  await found(eve, await open.run({ door: THIRD, private: false }), "Day birds", "Eve");
  // Friends from before the server was private.
  await found(ada, await hidden.run({ door: FIRST, private: false }), "Night owls", "Ada");
  await befriend(ada, eve, "eve@open.localhost", "Ada");
  await direct([ada, "Ada"], [eve, "Eve"], "before the wall");
  await direct([eve, "Eve"], [ada, "Ada"], "and back");
  await hidden.run({ door: FIRST, private: true });
  await direct([ada, "Ada"], [eve, "Eve"], "from behind it");
  await direct([eve, "Eve"], [ada, "Ada"], "still heard");
  await ada.reload();
  await eve.reload();
  await toHome(eve);
  await chats(eve).getByRole("button", { name: /^Ada/ }).first().click({ timeout: 60_000 });
  await direct([eve, "Eve"], [ada, "Ada"], "after both began anew");
  expect(told).toEqual([]);
});

test("a call goes through the web's port where a network lets out nothing else", async () => {
  test.skip(!CHROMIUM, "a network without UDP is played by Chromium's switches");
  test.setTimeout(120_000);
  const server = spawn("sh", ["scripts/e2e-livekit.sh"], { env: { ...process.env, E2E_LIVEKIT_PORT: String(SHARED.calls), E2E_PORT: String(PORT + 22) }, stdio: "ignore" });
  const shared = new Site("shared.localhost", "127.0.0.3", PORT + 22, SHARED);
  const browser = await chromium.launch({
    args: [
      "--use-fake-ui-for-media-stream",
      "--use-fake-device-for-media-stream",
      "--ignore-certificate-errors",
      `--host-resolver-rules=MAP shared.localhost 127.0.0.3:${SHARED.port}`,
      "--disable-features=LocalNetworkAccessChecks",
      // No UDP.
      "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
      "--webrtc-ip-handling-policy=disable_non_proxied_udp",
    ],
  });
  try {
    const setup = await shared.run({ door: FIRST, private: false });
    const context = await browser.newContext({ ignoreHTTPSErrors: true });
    // Nor the call server's own TCP port: what it says of that leads nowhere.
    await context.addInitScript((shut) => {
      const peers: RTCPeerConnection[] = ((globalThis as { __peers?: RTCPeerConnection[] }).__peers = []);
      const nowhere = (text: string) => text.replaceAll(` ${shut} typ host tcptype`, " 9 typ host tcptype");
      const connection = RTCPeerConnection.prototype;
      const describe = connection.setRemoteDescription as (d: RTCSessionDescriptionInit) => Promise<void>;
      const add = connection.addIceCandidate as (c: RTCIceCandidateInit) => Promise<void>;
      connection.setRemoteDescription = function (this: RTCPeerConnection, d: RTCSessionDescriptionInit) {
        if (!peers.includes(this)) peers.push(this);
        return describe.call(this, { type: d.type, sdp: nowhere(d.sdp ?? "") });
      } as typeof connection.setRemoteDescription;
      connection.addIceCandidate = function (this: RTCPeerConnection, c: RTCIceCandidateInit) {
        const { candidate, sdpMid, sdpMLineIndex, usernameFragment } = c;
        return add.call(this, { candidate: nowhere(candidate ?? ""), sdpMid, sdpMLineIndex, usernameFragment });
      } as typeof connection.addIceCandidate;
    }, SHARED.calls + 1);
    const page = await context.newPage();
    await found(page, setup, "Night owls", "Ada");
    await page.getByRole("button", { name: "Join General" }).click();
    await expect(page.getByRole("region", { name: "Call" })).toContainText("Connected", { timeout: 40_000 });
    const ways = () =>
      page.evaluate(async () => {
        const out = new Set<string>();
        for (const peer of (globalThis as unknown as { __peers: RTCPeerConnection[] }).__peers) {
          const stats = await peer.getStats();
          for (const s of stats.values()) {
            if (s.type !== "candidate-pair" || !s.nominated || s.bytesSent < 20_000) continue;
            const to = stats.get(s.remoteCandidateId);
            out.add(`${to.protocol} ${to.port}`);
          }
        }
        return [...out];
      });
    await expect.poll(ways, { timeout: 20_000 }).toEqual([`tcp ${SHARED.port}`]);
  } finally {
    await browser.close();
    // Asked nicely, it goes on for a while, in the way of the next run's.
    server.kill("SIGKILL");
    await shared.stop();
  }
});
