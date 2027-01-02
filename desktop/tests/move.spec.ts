// Moving a device's data under the system's key store, in the real app with a
// real keyring: on a disk that has room for it, on one that hasn't, and on one
// that fills up meanwhile; and for how many starts afterwards the old key's
// bytes stay in the app's files.
//
// Not part of the usual run, as it needs a small disk of its own, mounted and
// writable, and takes minutes:
//
//   MOOSE_SMALL_DISK=/mnt/small npx playwright test move.spec.ts
//
// About 1 GB suits it, and five times MOOSE_HISTORY_MB where that is more.
// Everything on that disk is deleted. With several, "/mnt/a:/mnt/b", as many
// tests run at once, each on a disk and a server of its own.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statfsSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, test, type ElectronApplication, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";
import { has, keyring, launch } from "./keyring";

const DISK = (process.env.MOOSE_SMALL_DISK ?? "").split(":")[Number(process.env.TEST_PARALLEL_INDEX ?? 0)] ?? "";
/// Another for each worker, also for one that takes the place of one that ended:
/// its server and what is ready below are made anew.
const WORKER = Number(process.env.TEST_WORKER_INDEX ?? 0);
const OWN_PORT = PORT + 10 + WORKER;
const ORIGIN = `http://localhost:${OWN_PORT}`;
const DB = `${process.env.E2E_DB ?? "moose_desktop"}_move${WORKER}`;
const MB = 1024 * 1024;
/// How many starts are watched for the old key's bytes.
const STARTS = Number(process.env.MOOSE_STARTS ?? 10);
/// How many times a disk fills up in ordinary use.
const ROUNDS = Number(process.env.MOOSE_ROUNDS ?? 5);
/// The storage key the device has before the move: known, to be looked for, and
/// without a pattern, as compression would break one up.
const OLD = createHash("sha256").update("the old key of this test").digest();

test.skip(!DISK || !has("gnome-keyring-daemon") || !has("dbus-daemon"), "needs a small disk (MOOSE_SMALL_DISK), gnome-keyring and dbus-daemon");
test.describe.configure({ mode: "parallel", timeout: 1_200_000 });

let login: Awaited<ReturnType<typeof keyring>>;
let server: ChildProcess;
/// A device signed in, its history long, moved nowhere yet: kept off the disk.
const READY = `${tmpdir()}/moose-ready-${process.pid}`;
/// The same once it was moved, from the first test that needs it.
const READY_MOVED = `${READY}-moved`;
/// How far into the move the tests stop it, and the message that is moved then.
const PARTS = [0.05, 0.3, 0.4, 0.8];
let places: { k: (string | number)[]; iv: number[] }[] = [];
/// How many messages it has.
let ALL = 0;
/// How much history that is.
const HISTORY = Number(process.env.MOOSE_HISTORY_MB ?? 120) * MB;

function free(): number {
  const { bavail, bsize } = statfsSync(DISK);
  return bavail * bsize;
}
const sizeOf = (home: string) => files(home).reduce((sum, file) => sum + statSync(file).size, 0);

function files(home: string): string[] {
  return readdirSync(home, { recursive: true, withFileTypes: true }).filter((f) => f.isFile()).map((f) => path.join(f.parentPath, f.name));
}

/// The files under `home` that hold the old key's bytes.
function holding(home: string): string[] {
  return files(home)
    .filter((file) => existsSync(file) && readFileSync(file).includes(OLD))
    .map((file) => path.basename(file));
}

/// Leaves `bytes` free on the disk.
function leave(bytes: number) {
  rmSync(`${DISK}/filler`, { force: true });
  execFileSync("fallocate", ["-l", String(Math.floor(free() - bytes)), `${DISK}/filler`]);
  console.log(`  ${(free() / MB).toFixed()} MB left free`);
}

/// Leaves nothing free on the disk, as another program would.
function fill() {
  try {
    execFileSync("sh", ["-c", `cat /dev/zero >> ${DISK}/filler`], { stdio: "ignore" });
  } catch {
    // It ends where the disk is full.
  }
}

const empty = () => rmSync(`${DISK}/filler`, { force: true });

/// Looks at the disk all the time: `least` is the least that was free. Runs
/// `then` each time.
function watch(then = () => {}) {
  const seen = { least: free(), stop: () => clearInterval(timer) };
  const timer = setInterval(() => {
    seen.least = Math.min(seen.least, free());
    then();
  }, 20);
  return seen;
}

/// What the person has before them.
async function sees(page: Page, what: string) {
  const said = await page.locator("[role=alert], [role=status], .notice, h1").allInnerTexts();
  const text = await page.locator("body").innerText();
  console.log(`  ${what}: ${JSON.stringify(said)}, ${JSON.stringify(text.replace(/\s+/g, " ").slice(0, 200))}`);
}

/// A page of the server's own origin that isn't the app: it reaches the same
/// data, and nothing runs there but what a test does.
async function bare(app: ElectronApplication, page: Page) {
  await app.evaluate(({ BrowserWindow }, url) => BrowserWindow.getAllWindows()[0].loadURL(url), `${ORIGIN}/healthz`);
  await page.waitForURL(`${ORIGIN}/healthz`);
}

/// How the device is kept, by its lock record.
function lockOf(page: Page): Promise<{ ways: string[]; moving: boolean; trial: boolean; key: boolean }> {
  return page.evaluate(async () => {
    const db = await new Promise<IDBDatabase>((done, failed) => {
      const opening = indexedDB.open("moose");
      opening.onsuccess = () => done(opening.result);
      opening.onerror = () => failed(opening.error);
    });
    const read = <T,>(run: (s: IDBObjectStore) => IDBRequest) =>
      new Promise<T>((done, failed) => {
        const asked = run(db.transaction("kv").objectStore("kv"));
        asked.onsuccess = () => done(asked.result as T);
        asked.onerror = () => failed(asked.error);
      });
    type Lock = { ways: { kind: string }[]; rekeying?: unknown; renewing?: unknown };
    const lock = await read<Lock | undefined>((s) => s.get("lock"));
    const keys = await read<string[]>((s) => s.getAllKeys());
    db.close();
    return { ways: lock?.ways.map((w) => w.kind).sort() ?? [], moving: !!(lock?.rekeying || lock?.renewing), trial: keys.includes("lock-try"), key: keys.includes("key") };
  });
}

const shown = async (page: Page) => {
  await opened(page);
  await expect(page.getByRole("log", { name: "Messages in general" }).getByText("the club starts here")).toBeVisible({ timeout: 60_000 });
};
/// The same after a test that sent more than the log shows at once, which the
/// server gives this device too: the first message is far up then.
const opened = async (page: Page) => {
  await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 60_000 });
  await expect(page.getByRole("textbox", { name: "Message #general" })).toHaveText("a draft that isn't sent");
};
async function send(page: Page, text: string) {
  const box = page.getByRole("textbox", { name: "Message #general" });
  await box.fill(text);
  await box.press("Enter");
}
const MOVED = { ways: ["account", "system"], moving: false, trial: false, key: false };

/// How many messages are kept, and how many of them the old key opens.
async function kept(app: ElectronApplication, page: Page): Promise<{ messages: number; old: number }> {
  await bare(app, page);
  return page.evaluate(async (bytes) => {
    const answer = <T,>(asked: IDBRequest) => new Promise<T>((done, failed) => ((asked.onsuccess = () => done(asked.result as T)), (asked.onerror = () => failed(asked.error))));
    const key = await crypto.subtle.importKey("raw", new Uint8Array(bytes), "AES-GCM", false, ["decrypt"]);
    const db = await answer<IDBDatabase>(indexedDB.open("moose-history"));
    type Row = { k: IDBValidKey; iv: Uint8Array<ArrayBuffer>; data: ArrayBuffer };
    let [messages, old] = [0, 0];
    for (let after: IDBKeyRange | null = null; ; ) {
      const rows: Row[] = await answer<Row[]>(db.transaction("messages").objectStore("messages").getAll(after, 500));
      if (rows.length === 0) break;
      messages += rows.length;
      const opens = rows.map((row) => crypto.subtle.decrypt({ name: "AES-GCM", iv: row.iv, additionalData: new TextEncoder().encode(JSON.stringify(row.k)) }, key, row.data).then(() => 1, () => 0));
      old += (await Promise.all(opens)).reduce<number>((sum, one) => sum + one, 0);
      after = IDBKeyRange.lowerBound(rows.at(-1)!.k, true);
    }
    db.close();
    return { messages, old };
  }, [...OLD]);
}

/// The messages that are moved after each of `PARTS`, as they are before it.
const placesOf = (page: Page) =>
  page.evaluate(async (parts) => {
    const answer = <T,>(asked: IDBRequest) => new Promise<T>((done, failed) => ((asked.onsuccess = () => done(asked.result as T)), (asked.onerror = () => failed(asked.error))));
    const db = await answer<IDBDatabase>(indexedDB.open("moose-history"));
    // The app goes through them in this order.
    const keys = await answer<IDBValidKey[]>(db.transaction("messages").objectStore("messages").getAllKeys());
    const found: { k: (string | number)[]; iv: number[] }[] = [];
    for (const part of parts) {
      const row = await answer<{ k: (string | number)[]; iv: Uint8Array }>(db.transaction("messages").objectStore("messages").get(keys[Math.floor(keys.length * part)]));
      found.push({ k: row.k, iv: [...row.iv] });
    }
    db.close();
    return found;
  }, PARTS);

/// Resolves once the move has come so far, by the messages themselves: what it
/// takes of the disk meanwhile says little, as the databases give much of it
/// back while they are written.
async function comesTo(page: Page, part: number) {
  const before = free();
  await page.evaluate(async ({ k, iv }) => {
    const answer = <T,>(asked: IDBRequest) => new Promise<T>((done, failed) => ((asked.onsuccess = () => done(asked.result as T)), (asked.onerror = () => failed(asked.error))));
    const db = await answer<IDBDatabase>(indexedDB.open("moose-history"));
    for (const end = Date.now() + 300_000; ; ) {
      const row = await answer<{ iv: Uint8Array }>(db.transaction("messages").objectStore("messages").get(k));
      if (row.iv.some((byte, n) => byte !== iv[n])) break;
      if (Date.now() > end) throw new Error("the move doesn't come so far");
      await new Promise((done) => setTimeout(done, 20));
    }
    db.close();
  }, places[PARTS.indexOf(part)]);
  console.log(`  ${part * 100}% into the move: ${((before - free()) / MB).toFixed()} MB less free than as the page answered`);
}

test.beforeAll(async () => {
  test.setTimeout(600_000);
  server = spawn("sh", ["../web/scripts/e2e-server.sh"], { env: { ...process.env, E2E_PORT: String(OWN_PORT), E2E_DB: DB }, stdio: ["ignore", "ignore", "inherit"] });
  await expect.poll(() => fetch(`${ORIGIN}/healthz`).then((is) => is.ok, () => false), { timeout: 60_000 }).toBe(true);
  mkdirSync(`${READY}-keys`, { recursive: true });
  login = await keyring(`${READY}-keys`);
  mkdirSync(READY);
  let { app, page } = await launch(READY, login.env);
  await bare(app, page);
  await page.evaluate(async (bytes) => {
    const key = await crypto.subtle.importKey("raw", new Uint8Array(bytes), "AES-GCM", false, ["encrypt", "decrypt"]);
    await new Promise<void>((done, failed) => {
      const opening = indexedDB.open("moose", 1);
      opening.onupgradeneeded = () => opening.result.createObjectStore("kv").put(key, "key");
      opening.onsuccess = () => (opening.result.close(), done());
      opening.onerror = () => failed(opening.error);
    });
  }, [...OLD]);
  const out = execFileSync("../target/debug/moosed", ["claim-link"], {
    env: { ...process.env, MOOSE_DATABASE_URL: `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${DB}`, MOOSE_DOMAIN: "localhost" },
  }).toString();
  const link = `${ORIGIN}/claim#${out.match(/claim#(\S+)/)![1]}`;
  await app.close();
  ({ app, page } = await launch(READY, login.env));
  await page.getByLabel("Server address or link").fill(link);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByLabel("Community name").fill("Book club");
  await page.getByLabel("What should people call you?").fill("Ada");
  await page.getByLabel("Choose a sign-in name").fill("ada");
  await page.getByLabel("Choose a password").fill("correct horse battery");
  await page.getByRole("button", { name: "Create community" }).click();
  await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 60_000 });
  const box = page.getByRole("textbox", { name: "Message #general" });
  await box.fill("the club starts here");
  await box.press("Enter");
  await expect(page.locator(".message:not(.pending)", { hasText: "the club starts here" })).toBeVisible({ timeout: 60_000 });
  await page.getByRole("region", { name: "Recovery key", exact: true }).getByRole("button", { name: "Show key" }).click();
  const key = (await page.locator("code.recovery-key").textContent())!;
  await page.getByRole("button", { name: "I've saved it" }).click();
  await page.getByLabel("Last group of your key").fill(key.split("-").at(-1)!);
  await page.getByRole("button", { name: "Done" }).click();
  const store = await page.evaluate(() => (globalThis as unknown as { mooseDesktop: { keyStore(): Promise<{ kind: string }> } }).mooseDesktop.keyStore());
  expect(store.kind).toBe("keyring");
  await page.getByRole("button", { name: "Invite people" }).click();
  const invite = await page.getByLabel("Community invite link").inputValue();
  await page.getByRole("button", { name: "Close" }).click();
  mkdirSync(`${READY}-erin`, { recursive: true });
  const erin = await launch(`${READY}-erin`);
  await erin.page.getByLabel("Server address or link").fill(invite);
  await erin.page.getByRole("button", { name: "Continue" }).click();
  await erin.page.getByLabel("What should people call you?").fill("Erin");
  await erin.page.getByLabel("Choose a sign-in name").fill("erin");
  await erin.page.getByLabel("Choose a password").fill("battery staple horse");
  await erin.page.getByRole("button", { name: "Join Book club" }).click();
  await send(erin.page, "Erin is here");
  await expect(page.getByRole("log", { name: "Messages in general" }).getByText("Erin is here")).toBeVisible({ timeout: 60_000 });
  await erin.app.close();
  await expect.poll(async () => (await lockOf(page)).trial, { timeout: 60_000 }).toBe(true);
  await box.fill("a draft that isn't sent");
  await page.waitForTimeout(3_000);

  // More of what the app itself kept, sealed as it does.
  await bare(app, page);
  await page.evaluate(async (bytes) => {
    const open = (name: string) =>
      new Promise<IDBDatabase>((done, failed) => {
        const opening = indexedDB.open(name);
        opening.onsuccess = () => done(opening.result);
        opening.onerror = () => failed(opening.error);
      });
    const answer = <T,>(asked: IDBRequest) => new Promise<T>((done, failed) => ((asked.onsuccess = () => done(asked.result as T)), (asked.onerror = () => failed(asked.error))));
    const [store, history] = [await open("moose"), await open("moose-history")];
    const key = await answer<CryptoKey>(store.transaction("kv").objectStore("kv").get("key"));
    type Row = { k: [string, string, number, number]; t: number; n: number; iv: Uint8Array<ArrayBuffer>; data: ArrayBuffer };
    const rows = await answer<Row[]>(history.transaction("messages").objectStore("messages").getAll());
    const bound = (k: unknown) => new TextEncoder().encode(JSON.stringify(k));
    let model: { row: Row; message: Record<string, unknown> } | null = null;
    for (const row of rows) {
      const plain = await crypto.subtle.decrypt({ name: "AES-GCM", iv: row.iv, additionalData: bound(row.k) }, key, row.data);
      const message = JSON.parse(new TextDecoder().decode(plain));
      if (JSON.stringify(message).includes("the club starts here")) model = { row, message };
    }
    const { row, message } = model!;
    // Older than all that is there, and as long as a long message.
    const text = JSON.stringify(message).replace("the club starts here", "a long message ".repeat(550));
    let all = 0;
    for (let n = 1; all < bytes; ) {
      const batch: Row[] = [];
      for (let i = 0; i < 500; i++, n++) {
        const k: Row["k"] = [row.k[0], row.k[1], row.k[2], -n];
        const iv = crypto.getRandomValues(new Uint8Array(12));
        const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv, additionalData: bound(k) }, key, new TextEncoder().encode(JSON.stringify({ ...JSON.parse(text), id: -n })));
        batch.push({ ...row, k, t: row.t - n * 1000, n: data.byteLength, iv, data });
        all += data.byteLength;
      }
      const tx = history.transaction(["messages", "meta"], "readwrite");
      for (const each of batch) tx.objectStore("messages").put(each);
      const before = await answer<number>(tx.objectStore("meta").get("bytes"));
      tx.objectStore("meta").put((before ?? 0) + batch.reduce((sum, r) => sum + r.n, 0), "bytes");
      await new Promise((done, failed) => ((tx.oncomplete = done), (tx.onabort = () => failed(tx.error))));
    }
    store.close();
    history.close();
  }, HISTORY);
  await app.close();
  ({ app, page } = await launch(READY));
  ALL = (await kept(app, page)).messages;
  places = await placesOf(page);
  await app.close();
  console.log(`  ${ALL} messages in a profile of ${(sizeOf(READY) / MB).toFixed()} MB; the old key is in ${holding(READY)}`);
  expect(holding(READY)).not.toEqual([]);
});

test.afterAll(() => {
  login?.stop();
  server?.kill();
  for (const each of [READY, READY_MOVED, `${READY}-erin`, `${READY}-keys`]) rmSync(each, { recursive: true, force: true });
});

/// That profile on the small disk, with nothing else there.
function onDisk(from = READY): string {
  for (const name of readdirSync(DISK)) if (name !== "lost+found") rmSync(path.join(DISK, name), { recursive: true });
  const home = path.join(DISK, "home");
  cpSync(from, home, { recursive: true });
  return home;
}

/// What the app wants free before it moves this profile, as web/ has it.
const wanted = (home: string) => sizeOf(path.join(home, "Moose/IndexedDB")) * 1.25 + 200_000_000;

/// The app moved all, and the person has all they had.
async function complete(app: ElectronApplication, page: Page, asLeft = true) {
  if (asLeft) await shown(page);
  await expect.poll(() => lockOf(page), { timeout: 600_000 }).toEqual(MOVED);
  const has = await kept(app, page);
  expect(has.old).toBe(0);
  // And those that the tests before this one sent.
  expect(has.messages).toBeGreaterThanOrEqual(ALL);
}

/// A device that was moved with room enough, on the small disk.
async function movedOnDisk(): Promise<string> {
  if (existsSync(READY_MOVED)) return onDisk(READY_MOVED);
  const home = onDisk();
  const { app, page } = await launch(home, login.env);
  await opened(page);
  await complete(app, page, false);
  await app.close();
  cpSync(home, READY_MOVED, { recursive: true });
  return home;
}

test("with room enough a device is moved, and opens", async () => {
  const home = onDisk();
  leave(wanted(home) + 20 * MB);
  const [size, asked, disk] = [sizeOf(path.join(home, "Moose/IndexedDB")), wanted(home), watch()];
  const before = free();
  let { app, page } = await launch(home, login.env);
  await complete(app, page);
  await app.close();
  disk.stop();
  const took = before - disk.least;
  console.log(`  databases of ${(size / MB).toFixed()} MB: at most ${(took / MB).toFixed()} MB more, ${(took / size).toFixed(2)} times; asked for ${(asked / MB).toFixed()} MB`);
  console.log(`  profile ${(sizeOf(home) / MB).toFixed()} MB after it`);
  ({ app, page } = await launch(home, login.env));
  await shown(page);
  await app.close();
});

test("without the room nothing changes, and the settings name what is missing", async () => {
  const home = onDisk();
  leave(HISTORY / 2);
  for (let start = 1; start <= 2; start++) {
    const { app, page } = await launch(home, login.env);
    await shown(page);
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Settings", exact: true });
    await settings.getByRole("button", { name: "Privacy and security", exact: true }).click();
    const said = settings.getByText(/^Free up about [\d.]+ GB on this device to use/);
    const since = Date.now();
    await expect(said).toBeVisible({ timeout: 60_000 });
    console.log(`  told after ${Date.now() - since} ms`);
    console.log(`  ${await said.innerText()}`);
    await page.waitForTimeout(15_000);
    expect(await lockOf(page)).toEqual({ ways: [], moving: false, trial: true, key: true });
    expect((await kept(app, page)).old).toBe(ALL);
    await app.close();
  }
  empty();
  const { app, page } = await launch(home, login.env);
  await complete(app, page);
  await app.close();
});

const FULL = /^This device is full\. .*nothing is sent or received\./;
const row = (page: Page, text: string) => page.getByRole("log", { name: "Messages in general" }).locator(".message", { hasText: new RegExp(`${text}(?!\\d)`) });

/// Pictures of the page as it stands, light and dark, where they are asked for.
async function picture(page: Page, name: string) {
  const folder = process.env.MOOSE_SHOTS;
  if (!folder) return;
  for (const [scheme, end] of [["light", ""], ["dark", "-dark"]] as const) {
    await page.emulateMedia({ colorScheme: scheme });
    await page.waitForTimeout(500);
    await page.screenshot({ path: `${folder}/${name}${end}.png` });
  }
  await page.emulateMedia({ colorScheme: null });
}

/// The other person has `text` once, also a while later.
async function once(erin: Page, text: string) {
  await expect(row(erin, text)).toHaveCount(1, { timeout: 60_000 });
  await erin.waitForTimeout(5_000);
  await expect(row(erin, text)).toHaveCount(1);
}

for (const [part, press] of [[0.05, "later"], [0.4, "as space is freed"], [0.8, "after a quit"]] as const) {
  test(`a disk that fills up ${part * 100}% into the move costs nothing; sent again ${press}`, async () => {
    let mine = "";
    const hers = `to a full disk at ${part * 100}`;
    const home = onDisk();
    leave(wanted(home) + 100 * MB);
    const erin = await launch(`${READY}-erin`);
    let { app, page } = await launch(home, login.env);
    await comesTo(page, part);
    // Not once it is full: then the page may not open them a second time.
    expect((await lockOf(page)).moving).toBe(true);
    // And what the app frees from then on.
    const disk = watch(fill);
    fill();
    await page.waitForTimeout(15_000);
    // A small one may still fit in what the databases have already.
    for (let n = 1; n <= 10 && (n === 1 || !(await page.getByText(FULL).first().isVisible())); n++) {
      mine = `from a full disk at ${part * 100}, ${n}`;
      await send(page, mine);
      await page.waitForTimeout(4_000);
    }
    await expect(row(page, mine)).toContainText("Not sent");
    await expect(row(page, mine).getByRole("button", { name: "Try again" })).toBeVisible();
    await expect(page.getByText(FULL).first()).toBeVisible();
    for (let n = 1; n <= 3; n++) await send(erin.page, `${hers}, ${n}`);
    await page.waitForTimeout(12_000);
    await expect(page.getByText("You're offline.", { exact: false })).toHaveCount(0);
    await sees(page, "as the disk fills up");
    if (part === 0.4) await picture(page, "89-app-disk-full");
    await expect(row(erin.page, mine)).toHaveCount(0);

    disk.stop();
    empty();
    const freed = Date.now();
    if (press === "as space is freed") await row(page, mine).getByRole("button", { name: "Try again" }).click();
    await expect(page.getByText(FULL)).toHaveCount(0, { timeout: 60_000 });
    await expect(row(page, `${hers}, 3`)).toBeVisible({ timeout: 60_000 });
    console.log(`  connected again ${((Date.now() - freed) / 1000).toFixed()} s after there was room`);
    if (press === "after a quit") {
      await app.close();
      ({ app, page } = await launch(home, login.env));
    }
    if (press !== "as space is freed") await expect(row(page, mine)).toContainText("Not sent", { timeout: 60_000 });
    const again = row(page, mine).getByRole("button", { name: "Try again" });
    // Pressed as it was still full, it may say so again.
    await page.waitForTimeout(3_000);
    if (await again.isVisible()) await again.click();
    await expect(page.locator(".message:not(.pending):not(.failed)", { hasText: mine })).toBeVisible({ timeout: 60_000 });
    await once(erin.page, mine);
    await app.close();

    ({ app, page } = await launch(home, login.env));
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 60_000 });
    for (const text of [mine, `${hers}, 1`, `${hers}, 2`, `${hers}, 3`]) await expect(row(page, text)).toHaveCount(1, { timeout: 60_000 });
    await expect.poll(() => lockOf(page), { timeout: 600_000 }).toEqual(MOVED);
    const has = await kept(app, page);
    expect(has.old).toBe(0);
    expect(has.messages).toBeGreaterThanOrEqual(ALL + 4);
    await app.close();
    await erin.app.close();
  });
}

test("a move cut short opens without the room it needs, and ends once there is room", async () => {
  const home = onDisk();
  leave(wanted(home) + 20 * MB);
  const erin = await launch(`${READY}-erin`);
  let { app, page } = await launch(home, login.env);
  await comesTo(page, 0.3);
  app.process().kill("SIGKILL");
  await app.close().catch(() => {});
  await new Promise((done) => setTimeout(done, 3_000));
  leave(80 * MB);
  const texts: string[] = [];
  for (let start = 1; start <= 3; start++) {
    ({ app, page } = await launch(home, login.env));
    if (start === 1) await shown(page);
    for (const text of texts) await expect(row(page, text)).toHaveCount(1, { timeout: 60_000 });
    texts.push(`half moved, mine ${start}`, `half moved, hers ${start}`);
    await send(page, texts.at(-2)!);
    await send(erin.page, texts.at(-1)!);
    await expect(row(page, texts.at(-1)!)).toBeVisible({ timeout: 60_000 });
    await once(erin.page, texts.at(-2)!);
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Settings", exact: true });
    await settings.getByRole("button", { name: "Privacy and security", exact: true }).click();
    const said = settings.getByText("Part of what's stored here still opens from a copy of the app's files.", { exact: false });
    await expect(said).toBeVisible({ timeout: 30_000 });
    console.log(`  ${await said.innerText()}`);
    if (start === 1) await picture(page, "90-app-move-unfinished");
    const { ways, moving } = await lockOf(page);
    expect({ ways, moving }).toEqual({ ways: ["account", "system"], moving: true });
    if (start < 3) console.log(`  start ${start}: ${JSON.stringify(await kept(app, page))}`);
    await app.close();
  }
  empty();
  ({ app, page } = await launch(home, login.env));
  for (const text of texts) await expect(row(page, text)).toHaveCount(1, { timeout: 60_000 });
  await complete(app, page, false);
  await app.close();
  await erin.app.close();
});

test("a full disk before a start costs a moved device nothing", async () => {
  const home = await movedOnDisk();
  let app: ElectronApplication, page: Page;
  for (const room of [0, 20, 30, 60]) {
    if (room > 0) leave(room * MB);
    else fill();
    ({ app, page } = await launch(home, login.env));
    // With any room at all it opens and shows what is here, though it stores
    // nothing below 50 MB.
    if (room > 0) await shown(page);
    if (room > 0 && room < 50) await expect(page.getByText(FULL).first()).toBeVisible({ timeout: 30_000 });
    await page.waitForTimeout(15_000);
    await sees(page, `with ${room} MB free`);
    if (room === 60) await expect(page.getByText(FULL)).toHaveCount(0);
    if (room === 30) {
      empty();
      await expect(page.getByText(FULL)).toHaveCount(0, { timeout: 10_000 });
    }
    await app.close();
  }
  empty();
  ({ app, page } = await launch(home, login.env));
  await complete(app, page);
  await app.close();
});

/// Which of `texts` the log doesn't show, looked for from its end up.
async function missingOf(page: Page, texts: string[]): Promise<string[]> {
  const log = page.getByRole("log", { name: "Messages in general" });
  const missing = new Set(texts);
  // What the server still holds may take a moment.
  for (let look = 0; look < 3 && missing.size > 0; look++) {
    await page.waitForTimeout(4_000);
    await log.evaluate((el) => (el.scrollTop = el.scrollHeight));
    for (let step = 0; step < 60 && missing.size > 0; step++) {
      await page.waitForTimeout(150);
      const text = await log.innerText();
      for (const each of missing) if (new RegExp(`${each}(?!\\d)`).test(text)) missing.delete(each);
      for (const each of texts) if (text.split(new RegExp(`${each}(?!\\d)`)).length > 2) throw new Error(`${each} is there twice`);
      await log.evaluate((el) => (el.scrollTop -= el.clientHeight / 2));
    }
  }
  return [...missing];
}

for (let round = 0; round <= ROUNDS; round++) {
  // Each time with a little more left, so that another write is the first to
  // fail; the first time the disk stays as it is, and all must be found.
  const fills = round > 0;
  test(`a disk that fills up in ordinary use loses no message: ${fills ? `${round * 3} MB before` : "with room all along"}`, async () => {
    const home = await movedOnDisk();
    let { app, page } = await launch(home, login.env);
    await opened(page);
    const erin = await launch(`${READY}-erin`);
    await expect(erin.page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 60_000 });
    if (fills) leave(round * 3 * MB);
    const sent: string[] = [];
    const say = async (who: Page, text: string) => (sent.push(text), send(who, text));
    for (let n = 1; n <= 30; n++) {
      await say(erin.page, `r${round} from Erin ${n}`);
      if (fills && n === 8) fill();
      if (n % 10 === 0) await say(page, `r${round} from Ada ${n}`);
    }
    await expect(erin.page.locator(".message.pending")).toHaveCount(0, { timeout: 60_000 });
    if (fills) {
      await page.waitForTimeout(12_000);
      fill();
      await sees(page, "the disk full");
      await page.waitForTimeout(3_000);
      empty();
      await page.waitForTimeout(20_000);
      await sees(page, "with room again");
    }
    // What the app said it didn't send, the person sends again.
    const again = page.getByRole("log", { name: "Messages in general" }).getByRole("button", { name: "Try again" });
    const notSent = await again.count();
    for (let left = notSent; left > 0; left--) {
      await again.first().click();
      await expect(again).toHaveCount(left - 1, { timeout: 60_000 });
    }
    await page.waitForTimeout(3_000);
    await app.close();
    ({ app, page } = await launch(home, login.env));
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 60_000 });
    const lost = await missingOf(page, sent);
    const lostThere = await missingOf(erin.page, sent);
    console.log(`  round ${round}: ${sent.length} sent, ${notSent} of them only again; missing after the next start: ${JSON.stringify(lost)}, at the other person: ${JSON.stringify(lostThere)}`);
    await erin.app.close();
    await app.close();
    expect([...lost, ...lostThere]).toEqual([]);
  });
}

test("the old key's bytes in a moved device's files", async () => {
  test.skip(STARTS === 0, "MOOSE_STARTS is 0");
  const home = await movedOnDisk();
  let app: ElectronApplication, page: Page;
  const found = [holding(home)];
  for (let start = 1; start <= STARTS && found.at(-1)!.length > 0; start++) {
    ({ app, page } = await launch(home, login.env));
    await opened(page);
    await app.close();
    found.push(holding(home));
  }
  console.log(`  after the move and after each start: ${JSON.stringify(found)}`);
});
