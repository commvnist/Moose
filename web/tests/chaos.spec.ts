// People whose tabs close, reload and lose the network, and whose server
// dies, while they write: once all is well again everybody shows every
// message once, in one order. What happens is drawn by a seed, so a failure
// can be had again. For longer: MOOSE_CHAOS_SEEDS=10..40 MOOSE_CHAOS_STEPS=80.
// A failure names its story's mark: with MOOSE_CHAOS_MARK set to it, a repeat
// runs only if the seed still tells the same.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, rmSync } from "node:fs";
import { createServer, connect, type AddressInfo, type Server as Listener, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";
import { watchConsole } from "./console";
import { FIREFOX } from "./engine";
import { signInName } from "./people";

watchConsole();

const PASSWORD = "purple kettle runs north";
const DB = `${process.env.E2E_DB ?? "moose_e2e"}_chaos`;
const DATABASES = process.env.MOOSE_TEST_DATABASE_URL!;
/// Where the server listens, and where people reach it: through a line that
/// can be cut and slowed, as setOffline leaves open connections alone.
const BEHIND = PORT + 370;
const AT = PORT + 371;
const ORIGIN = `http://localhost:${AT}`;
const MEDIA = `${tmpdir()}/moose_e2e_media_${DB}`;

const pause = (ms: number) => new Promise((done) => setTimeout(done, ms));

/// A number below `n`, the same ones for the same seed (mulberry32).
function dice(seed: number) {
  let at = seed * 7919;
  return (n: number) => {
    at = (at + 0x6d2b79f5) | 0;
    let t = Math.imul(at ^ (at >>> 15), 1 | at);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) % n;
  };
}

/// What a step does, and how often of a hundred.
const ACTS = [
  ["write", 55],
  ["reload", 10],
  ["close", 7],
  ["open", 7],
  ["network", 6],
  ["drop", 6],
  ["slow", 4],
  ["cut", 3],
  ["server", 2],
] as const;

/// A step: who does it in which of their tabs, one more number for what it
/// needs one for, and how long until the next (ms). All is drawn before
/// anything happens, so a seed tells the same story however it goes.
interface Step {
  act: (typeof ACTS)[number][0];
  person: number;
  tab: number;
  how: number;
  wait: number;
}

function draw(seed: number, steps: number): Step[] {
  const roll = dice(seed);
  return Array.from({ length: steps }, () => {
    const [person, tab, how] = [roll(2), roll(2), roll(6)];
    let at = roll(100);
    const act = ACTS.find(([, often]) => (at -= often) < 0)![0];
    return { act, person, tab, how, wait: [0, 30, 200, 900][roll(4)] };
  });
}

/// Tells one story from another: a seed means another one once the acts or
/// the drawing change (FNV-1a).
function markOf(story: Step[]) {
  let hash = 0x811c9dc5;
  for (const char of JSON.stringify(story)) hash = Math.imul(hash ^ char.charCodeAt(0), 0x01000193);
  return (hash >>> 0).toString(16).padStart(8, "0");
}

/// The line between everybody and the server.
class Line {
  private readonly open = new Set<Socket>();
  private readonly listener: Listener;
  isCut = false;
  /// How long each piece takes (ms).
  delay = 0;

  constructor() {
    this.listener = createServer((near) => {
      if (this.isCut) return void near.destroy();
      const far = connect(BEHIND, "127.0.0.1");
      for (const [from, to] of [
        [near, far],
        [far, near],
      ]) {
        this.open.add(from);
        let last = 0;
        from.on("data", (piece) => {
          // In order, though the line gets faster meanwhile.
          last = Math.max(last, Date.now() + this.delay);
          setTimeout(() => to.writable && to.write(piece), Math.max(0, last - Date.now()));
        });
        from.on("close", () => {
          this.open.delete(from);
          setTimeout(() => to.destroy(), Math.max(0, last - Date.now()));
        });
        from.on("error", () => {});
      }
    });
  }

  async listen() {
    await new Promise<void>((done) => this.listener.listen(AT, "localhost", done));
    expect((this.listener.address() as AddressInfo).port).toBe(AT);
  }

  drop() {
    for (const socket of this.open) socket.destroy();
  }

  close() {
    this.drop();
    this.listener.close();
  }
}

class Moose {
  private process: ChildProcess | undefined;

  readonly env: NodeJS.ProcessEnv = {
    ...process.env,
    MOOSE_DATABASE_URL: `${DATABASES.replace(/\/[^/]*$/, "")}/${DB}`,
    MOOSE_DOMAIN: "localhost",
    MOOSE_LISTEN: `127.0.0.1:${BEHIND}`,
    MOOSE_WEB_ORIGIN: ORIGIN,
    MOOSE_WEB_DIR: "dist",
    MOOSE_MEDIA_DIR: MEDIA,
  };

  async start() {
    this.process = spawn("../target/debug/moosed", ["serve"], { env: this.env, stdio: "ignore" });
    const up = () => fetch(`http://127.0.0.1:${BEHIND}/healthz`).then((r) => r.ok, () => false);
    await expect.poll(up, { timeout: 30_000, intervals: [25, 50, 100] }).toBe(true);
  }

  async stop(signal: NodeJS.Signals) {
    if (this.process?.exitCode !== null || this.process.signalCode) return;
    const gone = new Promise((done) => this.process!.once("exit", done));
    this.process.kill(signal);
    await gone;
  }
}

const box = (page: Page) => page.getByRole("textbox", { name: "Message #general", exact: true });
const log = (page: Page) => page.getByRole("log", { name: "Messages in general" });
/// The numbers of the messages `page` shows as sent, in its order.
const shows = (page: Page) =>
  log(page)
    .locator("[data-message]")
    .evaluateAll((rows) => rows.flatMap((row) => /\bnote (\d+)\b/.exec((row as HTMLElement).innerText)?.[1] ?? []).map(Number));

/// Someone with a browser and up to two tabs in it.
interface Person {
  name: string;
  context: BrowserContext;
  tabs: Page[];
}

async function opens(person: Person) {
  const tab = await person.context.newPage();
  person.tabs.push(tab);
  // Without a network and a service worker there is no page to open.
  await tab.goto(ORIGIN, { timeout: 30_000 }).catch(() => {});
}

/// Whether `tab` shows the app, ready to write in.
const isReady = (tab: Page) => box(tab).isVisible().catch(() => false);

async function lives(browser: Browser, seed: number, steps: number) {
  const story = draw(seed, steps);
  const mark = markOf(story);
  const asked = process.env.MOOSE_CHAOS_MARK;
  expect(mark, `seed ${seed} tells another story by now: repeat it at the commit it failed on`).toBe(asked ?? mark);
  const told: string[] = [];
  const tell = (what: string) => told.push(`${((Date.now() - began) / 1000).toFixed(1)} ${what}`);
  const began = Date.now();
  const line = new Line();
  const server = new Moose();
  rmSync(MEDIA, { recursive: true, force: true });
  mkdirSync(MEDIA, { recursive: true });
  execFileSync("psql", ["-q", DATABASES, "-c", `DROP DATABASE IF EXISTS ${DB} WITH (FORCE)`, "-c", `CREATE DATABASE ${DB}`]);
  const people: Person[] = [];
  const wellAgain = async () => {
    line.isCut = false;
    line.delay = 0;
    for (const person of people) await person.context.setOffline(false);
  };
  try {
    await server.start();
    await line.listen();
    const comes = async (name: string, at: string, button: string) => {
      const context = await browser.newContext({ viewport: { width: 1100, height: 4000 } });
      const person: Person = { name, context, tabs: [await context.newPage()] };
      people.push(person);
      const [page] = person.tabs;
      await page.goto(at);
      if (name === "Ada") await page.getByLabel("Community name").fill("Book club");
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByLabel("Choose a sign-in name").fill(signInName(name));
      await page.getByLabel("Choose a password").fill(PASSWORD);
      await page.getByRole("button", { name: button }).click();
      await expect(box(page)).toBeVisible({ timeout: 60_000 });
      return page;
    };
    const claim = execFileSync("../target/debug/moosed", ["claim-link"], { env: server.env }).toString();
    const ada = await comes("Ada", `${ORIGIN}/claim#${/claim#(\S+)/.exec(claim)![1]}`, "Create community");
    await ada.getByRole("button", { name: "Invite people" }).click();
    const invite = await ada.getByLabel("Community invite link").inputValue();
    await ada.getByRole("dialog").getByRole("button", { name: "Close" }).click();
    await comes("Ben", invite, "Join Book club");

    const accepted: number[] = [];
    let next = 1;
    for (const { act, how, wait, ...by } of story) {
      const person = people[by.person];
      const at = by.tab % person.tabs.length;
      const tab = person.tabs[at];
      const who = `${person.name}'s tab ${at + 1}`;
      if (act === "write") {
        if (!(await isReady(tab))) continue;
        const note = next++;
        try {
          if (FIREFOX) await box(tab).click({ timeout: 2_000 });
          await box(tab).fill(`note ${note} here`, { timeout: 2_000 });
          await box(tab).press("Enter", { timeout: 2_000 });
          await expect(log(tab).locator(".message", { hasText: `note ${note} here` }).first()).toBeVisible({ timeout: 5_000 });
        } catch {
          // The page went elsewhere meanwhile: nothing was promised.
          tell(`${who} can't write note ${note}`);
          continue;
        }
        tell(`${who} writes note ${note}`);
        accepted.push(note);
        // Shown before it is stored.
        if (how % 2) await pause(300);
      } else if (act === "reload") {
        tell(`${who} is reloaded`);
        await pause(300);
        await tab.reload({ timeout: 30_000 }).catch(() => {});
      } else if (act === "close") {
        tell(`${who} is closed`);
        await pause(300);
        await tab.close();
        person.tabs.splice(at, 1);
        if (person.tabs.length === 0) await opens(person);
      } else if (act === "open") {
        if (person.tabs.length === 1) {
          tell(`${person.name} opens a second tab`);
          await opens(person);
        }
      } else if (act === "network") {
        const off = how % 2 === 0;
        tell(`${person.name} is ${off ? "offline" : "online"}`);
        await person.context.setOffline(off);
      } else if (act === "drop") {
        tell("every connection is dropped");
        line.drop();
      } else if (act === "slow") {
        line.delay = [0, 60, 400][how % 3];
        tell(`each piece takes ${line.delay} ms`);
      } else if (act === "cut") {
        line.isCut = !line.isCut;
        tell(line.isCut ? "nobody reaches the server" : "everybody reaches the server");
        if (line.isCut) line.drop();
      } else {
        const hard = how % 2 === 0;
        tell(`the server is ${hard ? "killed" : "stopped"} and started`);
        await server.stop(hard ? "SIGKILL" : "SIGTERM");
        await server.start();
      }
      await pause(wait);
    }

    tell("all is well again");
    await wellAgain();
    // A tab that was loaded without a network shows no app to come back.
    for (const tab of people.flatMap((p) => p.tabs)) {
      const at = await tab.evaluate(() => location.origin).catch(() => "");
      if (at !== ORIGIN) await tab.goto(ORIGIN, { timeout: 30_000 });
    }
    const tabs = people.flatMap((p) => p.tabs.map((tab, i) => ({ tab, name: `${p.name}'s tab ${i + 1}` })));
    await expect(async () => {
      // What couldn't be sent is there to send again, in any of the tabs.
      for (const { tab } of tabs) {
        const again = log(tab).locator(".message", { hasText: "Not sent" }).getByRole("button", { name: "Try again" });
        for (let i = 0; i < 20 && (await again.count()) > 0; i++) await again.first().click({ timeout: 1_000 }).catch(() => {});
      }
      for (const { tab, name } of tabs) {
        await expect(log(tab).locator(".message.pending"), `${name}: on their way`).toHaveCount(0, { timeout: 1_000 });
        const seen = await shows(tab);
        expect([...seen].sort((a, b) => a - b), `${name}: every note, once`).toEqual(accepted);
        expect(seen, `${name}: in the order of all`).toEqual(await shows(tabs[0].tab));
      }
    }).toPass({ timeout: 90_000, intervals: [500] });
    tell("and everybody shows it all");
  } catch (e) {
    throw new Error(`MOOSE_CHAOS_SEEDS=${seed}..${seed + 1} MOOSE_CHAOS_STEPS=${steps} MOOSE_CHAOS_MARK=${mark}\n${told.join("\n")}\n${e instanceof Error ? e.message : e}`, { cause: e });
  } finally {
    await Promise.all(people.map((p) => p.context.close().catch(() => {})));
    line.close();
    await server.stop("SIGKILL");
    execFileSync("psql", ["-q", DATABASES, "-c", `DROP DATABASE IF EXISTS ${DB} WITH (FORCE)`]);
    rmSync(MEDIA, { recursive: true, force: true });
  }
}

const [from, to] = (process.env.MOOSE_CHAOS_SEEDS ?? "1..2").split("..").map(Number);
const STEPS = Number(process.env.MOOSE_CHAOS_STEPS ?? 12);
for (let seed = from; seed < to; seed++) {
  test(`tabs that come and go lose no message and show none twice (seed ${seed})`, async ({ browser }) => {
    test.setTimeout(180_000 + STEPS * 4_000);
    await lives(browser, seed, STEPS);
  });
}
