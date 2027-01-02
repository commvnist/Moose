// What a full disk leaves of the page's databases, in the real app: without
// mend.js Chromium deletes them all as it opens them.

import { appendFileSync, chmodSync, cpSync, existsSync, readdirSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { PORT } from "../playwright.config";
import { checksum, mendDatabases } from "../src/mend.js";
import { accountCode, launch, temp } from "./keyring";

const ORIGIN = `http://localhost:${PORT}`;
const BLOCK = 32_768;
const NAME = `http_localhost_${PORT}.indexeddb.leveldb`;

/// Opens a page of the server that has no app on it, and answers for its database.
async function on<T>(page: Page, act: () => Promise<T>): Promise<T> {
  await page.evaluate((url) => void (location.href = url), `${ORIGIN}/healthz`).catch(() => {});
  await page.waitForURL(`${ORIGIN}/**`);
  return page.evaluate(act);
}

async function enter(page: Page) {
  if (!page.url().startsWith("moose-app:")) return;
  await page.getByLabel("Server address or link").fill(`${ORIGIN}/invite#nothing`);
  await page.getByRole("button", { name: "Continue" }).click();
  await page.waitForURL(`${ORIGIN}/**`);
}

const write = () =>
  new Promise<number>((done, failed) => {
    const asked = indexedDB.open("kept", 1);
    asked.onupgradeneeded = () => asked.result.createObjectStore("s");
    asked.onerror = () => failed(asked.error);
    asked.onsuccess = async () => {
      for (let i = 0; i < 40; i++)
        await new Promise((next) => {
          const t = asked.result.transaction("s", "readwrite", { durability: "strict" });
          t.objectStore("s").put(crypto.getRandomValues(new Uint8Array(9_000)), i);
          t.oncomplete = next;
        });
      asked.result.close();
      done(40);
    };
  });

const read = () =>
  new Promise<number>((done, failed) => {
    const asked = indexedDB.open("kept", 1);
    // Made anew: there is nothing left.
    asked.onupgradeneeded = () => asked.result.createObjectStore("s");
    asked.onerror = () => failed(asked.error);
    asked.onsuccess = () => {
      const all = asked.result.transaction("s").objectStore("s").count();
      all.onsuccess = () => done(all.result);
    };
  });

/// A write as LevelDB lays it in one part, numbered `number`, of `size` bytes.
/// One of 12 changes nothing, and so harms nothing.
function writeOf(number: bigint, size: number) {
  const bytes = Buffer.alloc(7 + size, 7);
  bytes.writeUInt16LE(size, 4);
  bytes[6] = 1;
  bytes.writeBigUInt64LE(number, 7);
  bytes.writeUInt32LE(size > 12 ? 1 : 0, 15);
  if (size > 12) bytes[19] = 1;
  bytes.writeUInt32LE(checksum(bytes.subarray(6)), 0);
  return bytes;
}

/// The end of the newest log in `folder` as a write that found no room leaves
/// it, with one more behind it: such a log has Chromium delete all of them.
function breakLog(folder: string) {
  const log = readdirSync(folder).filter((name) => /^\d+\.log$/.test(name)).sort().at(-1)!;
  const file = path.join(folder, log);
  const bytes = readFileSync(file);
  let next = 0n;
  for (let at = 0; at + 7 <= bytes.length; ) {
    if (BLOCK - (at % BLOCK) < 7) at += BLOCK - (at % BLOCK);
    if (bytes[at + 6] <= 2) next = bytes.readBigUInt64LE(at + 7) + BigInt(bytes.readUInt32LE(at + 15));
    at += 7 + bytes.readUInt16LE(at + 4);
  }
  const room = BLOCK - (bytes.length % BLOCK) - 7;
  expect(room).toBeGreaterThan(200);
  appendFileSync(file, Buffer.concat([writeOf(next, Math.min(room, 1_000)).subarray(0, 100), writeOf(next + 1n, 12)]));
  return file;
}

/// Has the copy in `copy` be of `days` ago, and all that is in it. `isRead`: the
/// account was read then, and all of these days were counted.
function age(copy: string, days: number, isRead = false) {
  const at = Date.now() - days * 86_400_000;
  for (const each of readdirSync(copy, { recursive: true, withFileTypes: true })) if (each.isFile()) utimesSync(path.join(each.parentPath, each.name), at / 1_000, at / 1_000);
  if (isRead) writeFileSync(path.join(copy, "since"), JSON.stringify({ here: { at: Date.now(), ms: days * 86_400_000 } }));
}

test("what a full disk left of the databases is mended before they are opened, and nothing in them is gone", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  const home = temp("mend");
  let { app, page } = await launch(home);
  await enter(page);
  expect(await on(page, write)).toBe(40);
  const profile = await app.evaluate(({ app }) => app.getPath("userData"));
  await app.close();
  const folder = path.join(profile, "IndexedDB", NAME);
  const file = breakLog(folder);
  const broken = readFileSync(file);
  // A new version tried out keeps its own, which nobody mends.
  const tried = path.join(profile, "updates", "try-x", "IndexedDB", NAME);
  cpSync(folder, tried, { recursive: true });

  ({ app, page } = await launch(home));
  await enter(page);
  expect(await on(page, read)).toBe(40);
  // Looked at once the next start, which is where all goes, has shown it here.
  const copy = path.join(profile, "Mended", NAME, NAME, path.basename(file));
  const copied = existsSync(copy) && readFileSync(copy).equals(broken);
  const left = readFileSync(path.join(tried, path.basename(file))).equals(broken);
  await app.close();

  // It holds, and a second start has nothing to do.
  ({ app, page } = await launch(home));
  await enter(page);
  expect(await on(page, read)).toBe(40);
  expect([copied, left]).toEqual([true, true]);
  // The page says once the account opened: the copy goes 30 days after that.
  const said = await page.evaluate(() => (globalThis as unknown as { mooseDesktop: { mend(when: string): Promise<unknown> } }).mooseDesktop.mend("over"));
  expect(said).toEqual({ mended: 0 });
  expect(JSON.parse(readFileSync(path.join(profile, "Mended", NAME, "since"), "utf8"))).toMatchObject({ here: { ms: 0 } });
  // Whole, and after a full disk: kept as well, and told of as before.
  const mend = (when: string) => page.evaluate((when) => (globalThis as unknown as { mooseDesktop: { mend(when: string): Promise<unknown> } }).mooseDesktop.mend(when), when);
  await app.close();
  age(path.join(profile, "Mended", NAME), 31, true);
  ({ app, page } = await launch(home));
  await enter(page);
  expect(existsSync(path.join(profile, "Mended"))).toBe(false);
  // Behind the damage was one whole write, which held nothing: until it is read, it is said that something may be missing.
  const kept = await mend("keep");
  expect(kept).toEqual({ mended: 0, whole: true, healthy: true, back: expect.any(Number), kept: path.join(profile, "Mended"), made: expect.any(Number) });
  const { back } = kept as { back: number };
  // Another loss than the one that was read of is still to be said.
  expect(await mend(`told ${back - 1}`)).toEqual({ mended: 0 });
  // Chromium may be in the middle of a write just then.
  await expect.poll(() => mend("again"), { timeout: 30_000 }).toMatchObject({ back });
  expect(await mend(`told ${back}`)).toEqual({ mended: 0 });
  await expect.poll(() => mend("again"), { timeout: 30_000 }).toEqual({ mended: 0, whole: true });
  const whole = path.join(profile, "Mended", NAME, "whole");
  expect(existsSync(whole)).toBe(true);
  expect(await on(page, read)).toBe(40);
  expect(await mend("over")).toEqual({ mended: 0 });
  expect(existsSync(whole)).toBe(true);
  await app.close();
  ({ app, page } = await launch(home));
  await enter(page);
  expect(await on(page, read)).toBe(40);
  // Asked while they are open, it touches nothing.
  const before = readdirSync(folder).sort();
  expect(await page.evaluate(() => (globalThis as unknown as { mooseDesktop: { mend(when: string): Promise<unknown> } }).mooseDesktop.mend("again"))).toEqual({ mended: 0, whole: true });
  expect(readdirSync(folder).sort()).toEqual(before);
  await app.close();
});

test("what can't be mended is kept whole before Chromium deletes it, and the first page says where", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  const home = temp("mend-not");
  let { app, page } = await launch(home);
  await enter(page);
  expect(await on(page, write)).toBe(40);
  await page.evaluate(() => localStorage.setItem("moose.hadAccount", "1"));
  const profile = await app.evaluate(({ app }) => app.getPath("userData"));
  await app.close();
  const folder = path.join(profile, "IndexedDB", NAME);
  const log = readdirSync(folder).filter((name) => /^\d+\.log$/.test(name)).sort().at(-1)!;
  const bytes = readFileSync(path.join(folder, log));
  // From its start on: there is nothing before the damage to go back to.
  bytes.fill(0xa7, 0, 5_000);
  writeFileSync(path.join(folder, log), bytes);

  ({ app, page } = await launch(home));
  await enter(page);
  await expect(page.getByRole("heading", { name: "What Moose stored on this device was damaged" })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText("somebody with the skill may. It is deleted once an account has been open here for 30 days", { exact: false })).toBeVisible();
  await expect(page.getByText(`in the copy Moose kept in ${path.join(profile, "Mended")}.`, { exact: false })).toBeVisible();
  expect(readFileSync(path.join(profile, "Mended", NAME, NAME, log)).equals(bytes)).toBe(true);
  // The copy goes only once the person said so twice.
  await page.getByRole("button", { name: "Delete that copy" }).click();
  await page.getByRole("button", { name: "Keep it" }).click();
  expect(existsSync(path.join(profile, "Mended", NAME, "whole"))).toBe(true);
  await page.getByRole("button", { name: "Delete that copy" }).click();
  await page.getByRole("button", { name: "Delete the copy" }).click();
  await expect(page.getByText("The copy of it is deleted.", { exact: false })).toBeVisible();
  expect(existsSync(path.join(profile, "Mended"))).toBe(false);
  await page.getByRole("button", { name: "Go on without that account" }).click();
  await expect(page.getByRole("heading", { name: "What Moose stored on this device was damaged" })).toHaveCount(0);
  await app.close();
});

test("what something else holds is opened as it is only at the person's word, with a copy kept first", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  const home = temp("mend-held");
  let { app, page } = await launch(home);
  await enter(page);
  expect(await on(page, write)).toBe(40);
  const profile = await app.evaluate(({ app }) => app.getPath("userData"));
  await app.close();
  const folder = path.join(profile, "IndexedDB", NAME);
  const broken = readFileSync(breakLog(folder));
  // Whoever has it open holds the lock as LevelDB does.
  const holder = spawn("python3", ["-c", `import fcntl,time\nf=open(${JSON.stringify(path.join(folder, "LOCK"))},"r+")\nfcntl.lockf(f,fcntl.LOCK_EX)\nprint("held",flush=True)\ntime.sleep(300)`]);
  await new Promise((held) => holder.stdout.once("data", held));
  try {
    ({ app, page } = await launch(home));
    await enter(page);
    const as = page.getByRole("button", { name: "Open it as it is" });
    await expect(as).toBeVisible({ timeout: 60_000 });
    await expect(page.getByRole("heading", { name: "What Moose stored here is still in use" })).toBeVisible();
    await expect(page.getByText("What is stored here may then be deleted", { exact: false })).toBeVisible();
    expect(readdirSync(folder).some((name) => /^\d+\.log$/.test(name) && readFileSync(path.join(folder, name)).equals(broken))).toBe(true);
    await as.click();
    const copy = path.join(profile, "Mended", NAME, NAME);
    await expect.poll(() => existsSync(copy) && readdirSync(copy).some((name) => name.endsWith(".log") && readFileSync(path.join(copy, name)).equals(broken)), { timeout: 60_000 }).toBe(true);
    await expect(as).toHaveCount(0, { timeout: 60_000 });
    await app.close();
  } finally {
    holder.kill();
  }
});

/// A server of its own, as nobody has set it up yet.
const OWN = PORT + 2;
const OWN_ORIGIN = `http://localhost:${OWN}`;
const OWN_NAME = `http_localhost_${OWN}.indexeddb.leveldb`;
const OWN_DB = `${process.env.E2E_DB ?? "moose_desktop"}_mend`;

async function ownServer() {
  const server = spawn("sh", ["../web/scripts/e2e-server.sh"], { env: { ...process.env, E2E_PORT: String(OWN), E2E_DB: OWN_DB }, stdio: "ignore" });
  await expect.poll(() => fetch(`${OWN_ORIGIN}/healthz`).then((r) => r.ok, () => false), { timeout: 60_000 }).toBe(true);
  return server;
}

const box = (page: Page) => page.getByRole("textbox", { name: "Message #general" });
const says = (page: Page, text: string) => page.locator(".message:not(.pending)", { hasText: text });
async function send(page: Page, text: string, to: Page) {
  await box(page).fill(text);
  await box(page).press("Enter");
  for (const each of [page, to]) await expect(says(each, text)).toHaveCount(1, { timeout: 60_000 });
}

/// Two people of a new community, the first with the newest log of what her app stores.
async function two(name: string) {
  const homes = [temp(`${name}-ada`), temp(`${name}-bea`)];
  const ada = await launch(homes[0]);
  const said = execFileSync("../target/debug/moosed", ["claim-link"], {
    env: { ...process.env, MOOSE_DATABASE_URL: `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${OWN_DB}`, MOOSE_DOMAIN: "localhost" },
  }).toString();
  await ada.page.getByLabel("Server address or link").fill(`${OWN_ORIGIN}/claim#${said.match(/claim#(\S+)/)![1]}`);
  await ada.page.getByRole("button", { name: "Continue" }).click();
  await ada.page.getByLabel("Community name").fill("Book club");
  await ada.page.getByLabel("What should people call you?").fill("Ada");
  await ada.page.getByLabel("Choose a password").fill("correct horse battery");
  await ada.page.getByRole("button", { name: "Create community" }).click();
  await expect(ada.page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 60_000 });
  await ada.page.getByRole("button", { name: "Invite people" }).click();
  const invite = await ada.page.getByLabel("Community invite link").inputValue();
  await ada.page.getByRole("button", { name: "Close" }).click();
  const code = await accountCode(ada.page);
  const bea = await launch(homes[1]);
  await bea.page.getByLabel("Server address or link").fill(invite);
  await bea.page.getByRole("button", { name: "Continue" }).click();
  await bea.page.getByLabel("What should people call you?").fill("Bea");
  await bea.page.getByLabel("Choose a password").fill("battery staple horse");
  await bea.page.getByRole("button", { name: "Join Book club" }).click();
  await expect(box(bea.page)).toBeVisible({ timeout: 60_000 });
  await send(ada.page, "the first", bea.page);
  await send(bea.page, "the second", ada.page);
  await send(ada.page, "the third", bea.page);
  // Stored by then.
  await ada.page.waitForTimeout(3_000);
  const profile = await ada.app.evaluate(({ app }) => app.getPath("userData"));
  const folder = path.join(profile, "IndexedDB", OWN_NAME);
  const log = path.join(folder, readdirSync(folder).filter((name) => /^\d+\.log$/.test(name)).sort().at(-1)!);
  return { code, ada, bea, home: homes[0], profile, log, upTo: readFileSync(log).length };
}

/// Garbage in `log`, `at` bytes from its start or, below 0, from its end.
function hit(log: string, at: number, size: number) {
  const bytes = readFileSync(log);
  const from = at < 0 ? bytes.length + at : at;
  expect(bytes.length).toBeGreaterThan(from + size);
  bytes.fill(0xa7, from, from + size);
  writeFileSync(log, bytes);
  return bytes;
}

test("an account whose stored log was damaged behind its last save goes on from before that, in step with everybody", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  test.setTimeout(400_000);
  const server = await ownServer();
  try {
    const { ada, bea, home, profile, log } = await two("mend-back");
    await send(ada.page, "the fourth", bea.page);
    await send(bea.page, "the fifth", ada.page);
    await send(bea.page, "the sixth", ada.page);
    await ada.page.waitForTimeout(3_000);
    await ada.app.close();
    const damaged = hit(log, -60, 30);
    const mark = path.join(profile, "Mended", OWN_NAME, "whole");

    let { app, page } = await launch(home);
    const start = async () => {
      ({ app, page } = await launch(home));
    };
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 60_000 });
    for (const text of ["the first", "the second", "the third", "the fifth", "the sixth"]) await expect(says(page, text)).toHaveCount(1, { timeout: 60_000 });
    const notice = page.getByText("so it went back to how it was before that", { exact: false });
    await expect(notice).toBeVisible();
    await expect(notice).toContainText(path.join(profile, "Mended"));
    expect(readFileSync(path.join(path.dirname(mark), OWN_NAME, path.basename(log))).equals(damaged)).toBe(true);
    console.log(`  what she wrote behind the damage: ${await says(page, "the fourth").count()} shown`);
    await send(page, "the seventh", bea.page);
    await send(bea.page, "the eighth", page);
    for (const each of [page, bea.page])
      for (const text of ["the first", "the second", "the third", "the fifth", "the sixth", "the seventh", "the eighth"]) await expect(says(each, text)).toHaveCount(1);
    expect(await says(page, "the fourth").count()).toBeLessThan(2);

    // Said until it is read; the copy stays all the same.
    await page.waitForTimeout(2_000);
    await app.close();
    await start();
    const again = page.getByText("so it went back to how it was before that", { exact: false });
    await expect(again).toBeVisible({ timeout: 60_000 });
    await page.getByRole("button", { name: "OK", exact: true }).click();
    await expect(again).toHaveCount(0);
    await page.waitForTimeout(1_000);
    await app.close();
    expect(existsSync(mark)).toBe(true);
    age(path.dirname(mark), 31, true);
    await start();
    await expect(says(page, "the eighth")).toHaveCount(1, { timeout: 60_000 });
    await expect(page.getByText("so it went back to how it was before that", { exact: false })).toHaveCount(0);
    expect(existsSync(path.join(profile, "Mended"))).toBe(false);
    await app.close();
    await bea.app.close();
  } finally {
    server.kill();
  }
});

test("where the account itself went with the damage the first page says so, and it is signed in to again while the copy stays", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  test.setTimeout(400_000);
  const server = await ownServer();
  try {
    const { code, ada, bea, home, profile, log } = await two("mend-old");
    await ada.page.evaluate(() => Reflect.deleteProperty(globalThis, "PublicKeyCredential"));
    await ada.app.close();
    // Only behind the damage is there an account.
    const damaged = hit(log, 3_000, 200);
    const copy = path.join(profile, "Mended", OWN_NAME);
    // Mended by a start at login, say, and the computer was off for a year since.
    await mendDatabases(profile, { say: () => {}, opened: async () => false });
    age(copy, 365);
    const { app, page } = await launch(home);
    await expect(page.getByRole("heading", { name: "What Moose stored on this device was damaged" })).toBeVisible({ timeout: 90_000 });
    await page.getByLabel("Your name here").fill("ada");
    await page.getByLabel("Password", { exact: true }).fill("correct horse battery");
    await page.getByLabel("Account code", { exact: true }).fill(code);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 90_000 });
    await send(page, "here again", bea.page);
    await send(bea.page, "welcome back", page);
    await app.close();
    expect(readFileSync(path.join(copy, OWN_NAME, path.basename(log))).equals(damaged)).toBe(true);
    await bea.app.close();
  } finally {
    server.kill();
  }
});

test("a locked device that went back to before a damage says so, and what opened it before does", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  test.setTimeout(300_000);
  const server = await ownServer();
  try {
    const { ada, bea, home, log } = await two("mend-lock");
    await ada.page.getByRole("button", { name: "Settings", exact: true }).click();
    const settings = ada.page.getByRole("dialog", { name: "Settings", exact: true });
    await settings.getByRole("button", { name: "Privacy and security", exact: true }).click();
    await settings.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await settings.getByLabel("PIN or password").fill("482913");
    await settings.getByLabel("Again", { exact: true }).fill("482913");
    await settings.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(settings.getByLabel("Again", { exact: true })).toHaveCount(0, { timeout: 60_000 });
    await ada.page.keyboard.press("Escape");
    await send(bea.page, "after the lock", ada.page);
    await ada.page.waitForTimeout(3_000);
    await ada.app.close();
    // The lock may have begun a log of its own.
    const folder = path.dirname(log);
    hit(path.join(folder, readdirSync(folder).filter((name) => /^\d+\.log$/.test(name)).sort().at(-1)!), -60, 30);
    const { app, page } = await launch(home);
    const says = page.getByText("If you changed how this device unlocks shortly before", { exact: false });
    await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 60_000 });
    await expect(says).toBeVisible();
    await page.getByLabel("Your PIN").fill("482913");
    await page.getByRole("button", { name: "Unlock", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 60_000 });
    await expect(page.getByText("so it went back to how it was before that", { exact: false })).toBeVisible();
    await send(page, "open again", bea.page);
    await app.close();
    await bea.app.close();
  } finally {
    server.kill();
  }
});

/// How many records of an account are stored on the page's server.
const accounts = () =>
  new Promise<number>((done, failed) => {
    const asked = indexedDB.open("moose");
    asked.onerror = () => failed(asked.error);
    asked.onsuccess = () => {
      const db = asked.result;
      if (!db.objectStoreNames.contains("kv")) return db.close(), done(0);
      const all = db.transaction("kv").objectStore("kv").count(IDBKeyRange.bound("account", "account@\uffff"));
      all.onsuccess = () => (db.close(), done(all.result));
    };
  });

test("an account signed out while neither it nor the copy could be deleted goes at the next start, with the copy, and doesn't open", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  test.setTimeout(400_000);
  const server = await ownServer();
  try {
    const { ada, bea, home, profile, log } = await two("mend-left");
    await ada.app.close();
    const damaged = hit(log, -60, 30);
    const copy = path.join(profile, "Mended", OWN_NAME);
    const files = path.join(copy, OWN_NAME);
    let { app, page } = await launch(home);
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 60_000 });
    expect(readFileSync(path.join(files, path.basename(log))).equals(damaged)).toBe(true);
    await page.waitForTimeout(3_000);

    chmodSync(files, 0o500);
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Settings", exact: true });
    await settings.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: "Account", exact: true }).click();
    await settings.getByRole("button", { name: "Sign out of this device…" }).click();
    // As a disk that takes nothing answers.
    const [worker] = page.workers();
    await worker.evaluate(() => {
      const fails = () => {
        throw new DOMException("Internal error.", "UnknownError");
      };
      IDBObjectStore.prototype.delete = fails;
      IDBFactory.prototype.deleteDatabase = fails;
    });
    // The page starts anew once it cleared its own: the app ends before that.
    await page.evaluate(() => {
      IDBFactory.prototype.deleteDatabase = () => ({}) as IDBOpenDBRequest;
    });
    await page.getByRole("dialog", { name: "Sign out of this device?" }).getByRole("button", { name: /^Sign out/ }).click();
    await expect.poll(() => page.evaluate(() => caches.has("leaving")), { timeout: 60_000 }).toBe(true);
    await expect.poll(() => existsSync(`${copy}.gone`), { timeout: 60_000 }).toBe(true);
    expect(await page.evaluate(accounts)).toBe(1);
    const ended = new Promise((done) => app.process().once("exit", done));
    app.process().kill("SIGKILL");
    await ended;
    expect(readFileSync(path.join(files, path.basename(log))).equals(damaged)).toBe(true);

    chmodSync(files, 0o700);
    ({ app, page } = await launch(home));
    await expect(page.getByLabel("Your name here")).toBeVisible({ timeout: 90_000 });
    await expect(page.getByRole("heading", { name: "Book club" })).toHaveCount(0);
    expect(existsSync(path.join(profile, "Mended"))).toBe(false);
    await expect.poll(() => page.evaluate(() => caches.has("leaving")), { timeout: 60_000 }).toBe(false);
    expect(await page.evaluate(accounts)).toBe(0);
    await app.close();
    await bea.app.close();
  } finally {
    server.kill();
  }
});

/// Has what is left of an account that can't be read deleted.
async function signInAgain(page: Page) {
  await page.getByRole("button", { name: "Sign in again instead…" }).click();
  await page.getByRole("button", { name: "Delete it and sign in again" }).click();
}
/// The files that large values are in, the account's among them.
function valueFiles(profile: string) {
  const files = path.join(profile, "IndexedDB", OWN_NAME.replace(/\.leveldb$/, ".blob"));
  const all = readdirSync(files, { recursive: true, withFileTypes: true }).filter((each) => each.isFile());
  expect(all.length).toBeGreaterThan(0);
  return all.map((each) => path.join(each.parentPath, each.name));
}
const rmFiles = (profile: string) => valueFiles(profile).forEach((file) => rmSync(file));
const zeroFiles = (profile: string) => valueFiles(profile).forEach((file) => writeFileSync(file, Buffer.alloc(readFileSync(file).length)));
const UNREAD = "Your account can't be opened on this device";

test("where the account from before a damage can't be read any more the first page says so, and it is signed in to again with nothing of it written over", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  test.setTimeout(400_000);
  const server = await ownServer();
  try {
    const { code, ada, bea, home, profile, log, upTo } = await two("mend-keys");
    const { page } = ada;
    await page.evaluate(() => Reflect.deleteProperty(globalThis, "PublicKeyCredential"));
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    const settings = page.getByRole("dialog", { name: "Settings", exact: true });
    await settings.getByRole("button", { name: "Privacy and security", exact: true }).click();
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
    await page.waitForTimeout(5_000);
    // New keys, and a new code with the password.
    const changed = await accountCode(ada.page);
    await ada.app.close();
    const damaged = hit(log, upTo + 50, 3_000);

    const vault = () =>
      execFileSync("psql", ["-At", `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${OWN_DB}`, "-c", "SELECT string_agg(encode(piece, 'hex'), ',' ORDER BY piece) FROM vault_pieces"]).toString();
    const copy = path.join(profile, "Mended", OWN_NAME, OWN_NAME, path.basename(log));
    // The file of the account from before the damage went once a newer one was
    // stored, or goes here.
    rmFiles(profile);
    const before = vault();
    expect(before.length).toBeGreaterThan(100);
    const next = await launch(home);
    await expect(next.page.getByRole("heading", { name: UNREAD })).toBeVisible({ timeout: 90_000 });
    await expect(next.page.getByText("What was stored here was damaged, and what is left is from before.", { exact: false })).toContainText(path.join(profile, "Mended"));
    expect(vault()).toBe(before);
    expect(readFileSync(copy).equals(damaged)).toBe(true);
    // The same at the next start, for who doesn't sign in at once.
    await next.app.close();
    let again = await launch(home);
    await expect(again.page.getByRole("heading", { name: UNREAD })).toBeVisible({ timeout: 90_000 });
    await signInAgain(again.page);
    await expect(again.page.getByRole("heading", { name: "What Moose stored on this device was damaged" })).toBeVisible({ timeout: 60_000 });
    await expect(again.page.getByText("somebody with the skill may", { exact: false })).toBeVisible();
    await again.app.close();
    again = await launch(home);
    await expect(again.page.getByRole("heading", { name: "What Moose stored on this device was damaged" })).toBeVisible({ timeout: 90_000 });
    await again.page.getByLabel("Your name here").fill("ada");
    await again.page.getByLabel("Password", { exact: true }).fill("staple horse battery");
    await again.page.getByLabel("Account code", { exact: true }).fill(changed);
    await again.page.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(again.page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 90_000 });
    await send(again.page, "back with the new keys", bea.page);
    await send(bea.page, "and heard", again.page);
    await expect(again.page.getByText("so it went back to how it was", { exact: false })).toHaveCount(0);
    expect(existsSync(copy)).toBe(true);
    await again.app.close();
    await bea.app.close();
  } finally {
    server.kill();
  }
});

test("an account whose file something deleted isn't shut out: the first page says so, deletes nothing by itself, and it is signed in to again", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  test.setTimeout(400_000);
  const server = await ownServer();
  try {
    const { code, ada, bea, home, profile, log } = await two("mend-file");
    await ada.page.evaluate(() => Reflect.deleteProperty(globalThis, "PublicKeyCredential"));
    await ada.app.close();
    // Overwritten with nothing, which Chromium reads as null, or gone.
    zeroFiles(profile);
    const zeros = await launch(home);
    await expect(zeros.page.getByRole("heading", { name: UNREAD })).toBeVisible({ timeout: 90_000 });
    await expect(zeros.page.getByText("is missing or damaged on this device", { exact: false })).toBeVisible();
    await zeros.app.close();
    rmFiles(profile);
    const { app, page } = await launch(home);
    await expect(page.getByRole("heading", { name: UNREAD })).toBeVisible({ timeout: 90_000 });
    await expect(page.getByText("is missing or damaged on this device", { exact: false })).toBeVisible();
    await page.getByRole("button", { name: "Try again" }).click();
    await expect(page.getByRole("alert")).toHaveText("It still can't be read.", { timeout: 60_000 });
    expect(existsSync(log) || existsSync(path.dirname(log))).toBe(true);
    await signInAgain(page);
    await expect(page.getByRole("heading", { name: "What Moose stored on this device is deleted" })).toBeVisible({ timeout: 60_000 });
    await page.getByLabel("Your name here").fill("ada");
    await page.getByLabel("Password", { exact: true }).fill("correct horse battery");
    await page.getByLabel("Account code", { exact: true }).fill(code);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 90_000 });
    await send(page, "here again", bea.page);
    await send(bea.page, "welcome back", page);
    await app.close();
    await bea.app.close();
  } finally {
    server.kill();
  }
});

test("an account that was signed out stays so whenever the app is ended, also where what was stored goes back to before that", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  test.setTimeout(400_000);
  const server = await ownServer();
  try {
    const { code, ada, bea, home, profile } = await two("mend-out");
    const [folder, before] = [path.join(profile, "IndexedDB"), path.join(profile, "before")];
    let { app, page } = ada;
    for (const after of [0, 1_000, 6_000]) {
      await page.evaluate(() => Reflect.deleteProperty(globalThis, "PublicKeyCredential"));
      await app.close();
      cpSync(folder, before, { recursive: true });
      ({ app, page } = await launch(home));
      await expect(box(page)).toBeVisible({ timeout: 60_000 });
      await page.getByRole("button", { name: "Settings", exact: true }).click();
      await page.getByRole("dialog", { name: "Settings", exact: true }).getByRole("button", { name: "Account", exact: true }).click();
      await page.getByRole("button", { name: "Sign out of this device…" }).click();
      await page.getByRole("dialog", { name: "Sign out of this device?" }).getByRole("button", { name: /^Sign out/ }).click();
      // A computer that is busy may not have come to the press before that.
      await expect.poll(() => existsSync(path.join(profile, "Mending", OWN_NAME)), { timeout: 30_000, intervals: [20] }).toBe(true);
      await page.waitForTimeout(after);
      const ended = new Promise((done) => app.process().once("exit", done));
      app.process().kill("SIGKILL");
      await ended;
      expect(JSON.parse(readFileSync(path.join(profile, "Mending", OWN_NAME), "utf8"))).toEqual({ out: expect.stringMatching(/^[\w-]{22}$/) });
      rmSync(folder, { recursive: true });
      cpSync(before, folder, { recursive: true });
      rmSync(before, { recursive: true });
      ({ app, page } = await launch(home));
      await expect(page.getByRole("heading", { name: "Already have an account here?" }), `${after} ms`).toBeVisible({ timeout: 60_000 });
      await expect(box(page)).toHaveCount(0);
      await page.getByLabel("Your name here").fill("ada");
      await page.getByLabel("Password", { exact: true }).fill("correct horse battery");
      await page.getByLabel("Account code", { exact: true }).fill(code);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 90_000 });
      // Somebody is in again: the next start opens it.
      expect(existsSync(path.join(profile, "Mending", OWN_NAME))).toBe(false);
      await page.waitForTimeout(3_000);
    }
    await app.close();
    await bea.app.close();
  } finally {
    server.kill();
  }
});

test("a text that arrived just as the app was ended hard is there once on both sides after the next start", async () => {
  test.skip(process.platform !== "linux", "the paths are Linux's");
  test.setTimeout(400_000);
  const server = await ownServer();
  try {
    const { ada, bea, home } = await two("mend-ended");
    let { app, page } = ada;
    const texts: string[] = [];
    for (let round = 1; round <= 6; round++) {
      const text = `ended hard, round ${round}`;
      texts.push(text);
      await box(page).fill(text);
      await box(page).press("Enter");
      await expect(says(bea.page, text)).toHaveCount(1, { timeout: 60_000 });
      // It arrived; that is stored here a moment later.
      const gone = new Promise((done) => app.process().once("exit", done));
      app.process().kill("SIGKILL");
      await gone;
      ({ app, page } = await launch(home));
      for (const each of [page, bea.page]) for (const text of texts) await expect(says(each, text)).toHaveCount(1, { timeout: 60_000 });
      await expect(page.locator(".message.pending")).toHaveCount(0, { timeout: 60_000 });
    }
    await send(bea.page, "after all of it", page);
    for (const each of [page, bea.page]) for (const text of texts) await expect(says(each, text)).toHaveCount(1);
    await app.close();
    await bea.app.close();
  } finally {
    server.kill();
  }
});

/// Stores six large values from the number `from` on, each a file of its own.
async function large(page: Page, from: number, size: number) {
  await enter(page);
  await page.evaluate((url) => void (location.href = url), `${ORIGIN}/healthz`).catch(() => {});
  await page.waitForURL(`${ORIGIN}/**`);
  await page.evaluate(
    ([from, size]) =>
      new Promise<void>((done, failed) => {
        const asked = indexedDB.open("kept", 1);
        asked.onupgradeneeded = () => asked.result.createObjectStore("s");
        asked.onerror = () => failed(asked.error);
        asked.onsuccess = async () => {
          for (let i = from; i < from + 6; i++)
            await new Promise<void>((next) => {
              const t = asked.result.transaction("s", "readwrite", { durability: "strict" });
              t.objectStore("s").put(Array.from({ length: 5 }, () => crypto.getRandomValues(new Uint8Array(size))), i);
              t.oncomplete = () => next();
            });
          asked.result.close();
          done();
        };
      }),
    [from, size],
  );
}

/// The files in `folder` and below it, each with what it is made of.
const digests = (folder: string) =>
  Object.fromEntries(
    readdirSync(folder, { recursive: true, withFileTypes: true })
      .filter((each) => each.isFile())
      .map(({ parentPath, name }) => path.join(parentPath, name))
      .map((file) => [path.relative(folder, file), createHash("sha256").update(readFileSync(file)).digest("hex")]),
  );

for (const [what, goesBack] of [["the log", "log"], ["the list of tables too", "list"], ["everything", "all"]] as const)
  test(`the copy stays as it was, whatever is stored once ${what} went back`, async () => {
    test.skip(process.platform !== "linux", "the paths are Linux's");
    const home = temp("mend-shared");
    let { app, page } = await launch(home);
    await large(page, 0, 60_000);
    const profile = await app.evaluate(({ app }) => app.getPath("userData"));
    await app.close();
    ({ app, page } = await launch(home));
    await large(page, 6, 60_001);
    await app.close();
    const folder = path.join(profile, "IndexedDB", NAME);
    // By the database's number: the page may have made one of its own first.
    const files = folder.replace(/leveldb$/, "blob");
    const blobs = readdirSync(files).map((name) => path.join(files, name, "00")).find((at) => existsSync(at) && readdirSync(at).length === 12)!;
    const log = readdirSync(folder).filter((name) => /^\d+\.log$/.test(name)).sort().at(-1)!;
    // All of the second six goes, and with it the number of the next.
    hit(path.join(folder, log), 200, 60);
    const list = path.join(folder, readdirSync(folder).find((name) => name.startsWith("MANIFEST"))!);
    if (goesBack === "list") {
      appendFileSync(list, Buffer.alloc(20));
      // Tables that the longer list had named.
      for (let n = parseInt(log) + 1; n < parseInt(log) + 12; n++) writeFileSync(path.join(folder, `${String(n).padStart(6, "0")}.ldb`), Buffer.alloc(5_000, n));
    }
    if (goesBack === "all") hit(list, 10, 8);
    expect((await mendDatabases(profile, { say: () => {}, opened: async () => false })).get(NAME)).toEqual({ mended: { log: 1, list: 2, all: 0 }[goesBack], whole: goesBack !== "all" });
    const copy = path.join(profile, "Mended", NAME);
    const before = digests(copy);
    expect(Object.keys(before).filter((name) => name.includes(".blob"))).toHaveLength(12);
    // The first of the next six gets the number of one that went, unless that is there.
    if (goesBack === "log") rmSync(path.join(blobs, "a"));

    ({ app, page } = await launch(home));
    await large(page, 12, 60_002);
    await app.close();
    // The page may add what Chromium said of it.
    expect(digests(copy)).toMatchObject(before);
    // It was the number of one that went, and what was still there kept its own.
    const sizeOf = (name: string) => statSync(path.join(blobs, name)).size;
    if (goesBack === "log") expect([sizeOf("a") > sizeOf("b"), sizeOf("9")]).toEqual([true, sizeOf("b")]);
  });
