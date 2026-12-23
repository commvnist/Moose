// Private mode in the web app, through the Caddy and the Caddyfile that a
// server runs (deploy/): whoever has the link gets in and stays in, and the
// link's secret goes nowhere others read.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";
import { watchConsole } from "./console";

watchConsole();

const FIRST = "11111111111111111111111111111111";
const SECOND = "22222222222222222222222222222222";
/// The call server of these two alone: another server there would take out
/// people it doesn't know.
const CALLS_PORT = PORT + 40;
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
  ) {
    this.origin = `https://${name}`;
    const db = this.db;
    execFileSync("psql", [process.env.MOOSE_TEST_DATABASE_URL!, "-qc", `DROP DATABASE IF EXISTS ${db} WITH (FORCE)`, "-c", `CREATE DATABASE ${db}`]);
    const file = readFileSync("../deploy/Caddyfile", "utf8")
      .replace(/^\{\n/m, "{\n\tadmin off\n\tauto_https disable_redirects\n\tskip_install_trust\n")
      .replace(/dynamic a moosed 8080 \{[^}]*\}/, `to 127.0.0.1:${port}`)
      .replace("livekit:7880", `127.0.0.1:${CALLS_PORT}`)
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
    mkdirSync(media, { recursive: true });
    return {
      ...process.env,
      MOOSE_DATABASE_URL: `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${this.db}`,
      ...{ MOOSE_DOMAIN: this.name, MOOSE_LISTEN: `127.0.0.1:${this.port}`, MOOSE_WEB_ORIGIN: this.origin, MOOSE_WEB_DIR: "dist", MOOSE_MEDIA_DIR: media },
      ...{ MOOSE_LIVEKIT_URL: `wss://${this.name}/livekit`, MOOSE_LIVEKIT_API_URL: `http://127.0.0.1:${CALLS_PORT}` },
      ...{ MOOSE_LIVEKIT_API_KEY: "moose", MOOSE_LIVEKIT_API_SECRET: "e2e-livekit-secret-of-at-least-32-characters" },
      ...{ MOOSE_DOOR: settings.door, MOOSE_DOOR_BEFORE: settings.before ?? settings.door, MOOSE_PRIVATE: String(settings.private) },
      // Through each other's Caddy, whose certificates only a test takes.
      MOOSE_PEER_ORIGINS: `hidden.localhost=http://127.0.0.1:${PORT + 30},open.localhost=http://127.0.0.1:${PORT + 31}`,
      ...{ MOOSE_TLS: "internal", XDG_DATA_HOME: work, XDG_CONFIG_HOME: work },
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
    const up = () =>
      execFileSync("curl", ["-sk", "-o", "/dev/null", "-w", "%{http_code}", "--resolve", `${this.name}:443:${this.ip}`, `${this.origin}/${settings.door}/healthz`]).toString();
    await expect.poll(() => { try { return up(); } catch { return "none"; } }, { timeout: 30_000 }).toBe("200");
    if (this.started) return "";
    this.started = true;
    return execFileSync("../target/debug/moosed", ["claim-link"], { env }).toString().match(/https:\S+claim#\S+/)![0];
  }
  async stop() {
    await Promise.all(this.running.map((p) => new Promise<void>((done) => { p.once("exit", () => done()); p.kill(); })));
    this.running = [];
  }
}

test.use({
  launchOptions: {
    args: [
      "--use-fake-ui-for-media-stream",
      "--use-fake-device-for-media-stream",
      "--ignore-certificate-errors",
      "--host-resolver-rules=MAP hidden.localhost 127.0.0.1, MAP open.localhost 127.0.0.2",
      "--disable-features=LocalNetworkAccessChecks",
    ],
  },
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
  await dialog.getByRole("button", { name: "Devices", exact: true }).click();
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
  test.setTimeout(300_000);
  const setup = await hidden.run({ door: FIRST, private: true });
  expect(setup).toContain(`${hidden.origin}/${FIRST}/claim#`);

  const stranger = await (await browserOf(browser)).newPage();
  await stranger.goto(hidden.origin);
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
  await expect.poll(() => tried.has(`https://hidden.localhost/${SECOND}/enter`), { timeout: 90_000 }).toBe(true);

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
  await eve.getByRole("alertdialog").getByRole("button", { name: "Hand over my account" }).click({ timeout: 15_000 });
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
