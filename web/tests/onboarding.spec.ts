// One self-hosted community, from the setup link to people chatting,
// driven through the app as people use it. Passkeys come from a virtual
// authenticator.

import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { closeSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, readSync, readdirSync, renameSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { createHash, createHmac, createPrivateKey, createPublicKey, sign } from "node:crypto";
import { tmpdir } from "node:os";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import AxeBuilder from "@axe-core/playwright";
import { test, expect, type Browser, type BrowserContext, type ConsoleMessage, type Locator, type Page, type Route } from "@playwright/test";
import { Encryption_Type, SignalRequest, SignalResponse, type ParticipantInfo } from "@livekit/protocol";
import { DOMAIN_B, LIVEKIT_PORT, PEERS, PORT, PORT_B, originsOf } from "../playwright.config";
import { P } from "../src/shared/permissions";
import { watchConsole } from "./console";
import { CALLS, CHROMIUM, deleteStorage, FIREFOX, MOBILE, passkeys, SAFARI, sendOn, WEBKIT } from "./engine";
import { inDesktopApp } from "./desktopApp";
import { accountCode, closeSettings, dialogGone, settingsOf, signInCode } from "./settings";
import { noisy } from "./pictureFiles";

watchConsole();

const ORIGIN = `http://localhost:${PORT}`;
const ORIGIN_B = `http://${DOMAIN_B}:${PORT_B}`;
const DB = process.env.E2E_DB ?? "moose_e2e";

/// Has `page` reload again where the app is just going back in the history, as
/// a dialog closes (src/ui/back.ts): that calls a reload off, and nothing ever
/// loads.
function reloadsAgain(page: Page) {
  const reload = page.reload.bind(page);
  page.reload = (options) =>
    reload({ timeout: 20_000, ...options }).catch((error: Error) => {
      if (options?.timeout !== undefined || error.name !== "TimeoutError") throw error;
      console.log("the reload was called off; reloading again");
      return reload();
    });
}

/// A browser profile with a platform passkey authenticator, with or
/// without the PRF extension.
async function person(browser: Browser, prf = true, phone = false): Promise<{ context: BrowserContext; page: Page }> {
  const context = await browser.newContext(phone ? { viewport: { width: 1280, height: 720 }, isMobile: MOBILE, hasTouch: true } : {});
  const page = await context.newPage();
  reloadsAgain(page);
  await passkeys(page, prf);
  return { context, page };
}

/// Presses the button that goes ahead, in the question the page asks.
async function agree(page: Page) {
  await page.getByRole("alertdialog").locator(".actions > button").last().click();
}

/// Chooses the one server offered in the dialog "Move home", shows a way into
/// the account and agrees to it there and on the page it opens, and answers
/// that page.
async function moveHome(dialog: Locator, password = "correct horse battery"): Promise<Page> {
  const page = dialog.page();
  await dialog.getByRole("button", { name: "Make this my home" }).click();
  const agreeing = page.getByRole("dialog", { name: /^Make .* your home\?$/ });
  const next = agreeing.getByRole("button", { name: "Next" });
  const last = agreeing.getByRole("button", { name: "Hand over my account" });
  await expect(next.or(last)).toBeVisible();
  // Where the home ended this device's sign-in, it isn't asked.
  if (await next.isVisible()) {
    const typed = agreeing.getByLabel("Your password");
    if (await typed.isVisible()) await typed.fill(password);
    await next.click();
  }
  const [moving] = await Promise.all([
    page.context().waitForEvent("page"),
    last.click({ timeout: 30_000 }),
  ]);
  await expect(moving.getByText(new URL(page.url()).origin)).toBeVisible({ timeout: 30_000 });
  await moving.getByRole("button", { name: "Move it here" }).click();
  return moving;
}

/// The account's devices in its settings `section` "Devices", without the
/// sign-ins listed after them.
function devicesIn(section: Locator): Locator {
  return section.getByRole("list", { name: "Your devices" }).getByRole("listitem");
}

/// Agrees to take off a device that was on the account before this one, and
/// not to erase it.
async function signOutEarlier(page: Page) {
  await page.getByRole("dialog", { name: /^Remove .* from your account\?$/ }).getByRole("button", { name: "Yes, remove it" }).click();
  await page.getByRole("dialog", { name: /^Remove .* from your account\?$/ }).getByRole("button", { name: "Remove", exact: true }).click();
}

/// Agrees to take off one added later, which the person still has.
async function removeLater(page: Page) {
  await page.getByRole("dialog", { name: /^Remove .* from your account\?$/ }).getByRole("button", { name: "Yes, remove it" }).click();
}

/// Deletes `row`, the person's own message on `page`, for everyone.
async function takeBack(page: Page, row: Locator) {
  await row.hover();
  await row.getByRole("button", { name: "Delete message" }).click();
  await page.getByRole("button", { name: "Delete for everyone" }).click();
  await agree(page);
}

function databaseUrl(db: string): string {
  return `${process.env.MOOSE_TEST_DATABASE_URL!.replace(/\/[^/]*$/, "")}/${db}`;
}

/// The setup link of the server at `origin`, named `domain`, on `db`, by that
/// server's own `program`: a newer one would update its database.
function setupLink(db = DB, domain = "localhost", origin = ORIGIN, program = "../target/debug/moosed"): string {
  const out = execFileSync(program, ["claim-link"], {
    env: {
      ...process.env,
      MOOSE_DATABASE_URL: databaseUrl(db),
      MOOSE_DOMAIN: domain,
    },
  }).toString();
  const token = out.match(/claim#(\S+)/)?.[1];
  if (!token) throw new Error(`no setup link in: ${out}`);
  return `${origin}/claim#${token}`;
}

function sql(statement: string): string {
  return execFileSync("psql", [databaseUrl(DB), "-tAc", statement]).toString();
}

/// Uses up this machine's sign-in allowance on the server at `port`, as a
/// flood of bare sign-in requests would.
async function exhaustSignIns(port: number) {
  const url = `ws://127.0.0.1:${port}/v1/gateway`;
  // Until the server refuses one for its rate (close code 1013), in
  // batches: a network may have only 16 sockets signing in at once, and
  // its allowance is sized for every device behind one address.
  for (let batch = 0; batch < 200; batch++) {
    const closes = await Promise.all(
      Array.from(
        { length: 8 },
        () =>
          new Promise<number>((done) => {
            const ws = new WebSocket(url);
            ws.binaryType = "arraybuffer";
            // ClientFrame { request_id: 1, auth: {} }
            ws.onopen = () => ws.send(new Uint8Array([0x08, 0x01, 0x52, 0x00]));
            ws.onmessage = () => ws.close();
            ws.onclose = (event) => done(event.code);
            ws.onerror = () => done(0);
          }),
      ),
    );
    if (closes.includes(1013)) return;
  }
  throw new Error("the server never refused a sign-in for its rate");
}

/// Whether the server at `port` refused a bare sign-in for its rate (close
/// code 1013), rather than taking one from this machine's allowance.
function signInRefused(port: number): Promise<boolean> {
  return new Promise((done) => {
    const ws = new WebSocket(`ws://127.0.0.1:${port}/v1/gateway`);
    ws.binaryType = "arraybuffer";
    // ClientFrame { request_id: 1, auth: {} }
    ws.onopen = () => ws.send(new Uint8Array([0x08, 0x01, 0x52, 0x00]));
    ws.onclose = (event) => done(event.code === 1013);
    setTimeout(() => ws.close(), 5_000);
  });
}

/// Sign-ins the engine worker of `cuttable` holds, by page.
const holds = new Map<Page | BrowserContext, string>();
type Holding = { __gateway: { hold: string | null; held: unknown[]; pass(): void } };

/// Runs `during` while the server at `port` refuses `page`'s sign-ins for
/// their rate. The page's engine worker (`cuttable`) holds each of them
/// until a sign-in of the test's own has just taken the last of this
/// machine's allowance, which grows back by one in half a second: the
/// page's comes with none left, however slowly anything runs.
async function whileSignInsAreRefused(page: Page, port: number, during: () => Promise<void>) {
  const hold = `:${port}/`;
  holds.set(page, hold);
  const engine = () => page.workers().find((w) => ENGINE_WORKER.test(w.url()));
  // A worker served before `cuttable` has no gateway to hold; `during`
  // then reloads the page into one that reads the hold as it starts.
  await engine()?.evaluate((h) => {
    const gateway = (globalThis as Partial<Holding>).__gateway;
    if (gateway) gateway.hold = h;
  }, hold);
  let over = false;
  const passing = (async () => {
    while (!over) {
      const worker = engine();
      const held = await worker?.evaluate(() => (globalThis as unknown as Holding).__gateway.held.length).catch(() => 0);
      if (!worker || !held) {
        await new Promise((wait) => setTimeout(wait, 50));
        continue;
      }
      await exhaustSignIns(port);
      while (await signInRefused(port));
      await worker.evaluate(() => (globalThis as unknown as Holding).__gateway.pass()).catch(() => {});
    }
  })();
  try {
    await during();
  } finally {
    over = true;
    await passing;
    holds.delete(page);
    await engine()
      ?.evaluate(() => {
        const gateway = (globalThis as unknown as Holding).__gateway;
        gateway.hold = null;
        gateway.pass();
      })
      .catch(() => {});
  }
}

/// The version of an account's sealed server list on the first server:
/// the server sees only that it changed.
function serverListVersion(name: string): number {
  return Number(sql(`SELECT version FROM vault_items WHERE name = '${name}' AND item = 'servers'`).trim());
}

function box(page: Page) {
  return page.getByRole("textbox", { name: "Message #general" });
}

async function send(page: Page, text: string) {
  // Playwright's Firefox fills nothing in a window that never had the focus.
  if (FIREFOX) await box(page).click();
  await box(page).fill(text);
  await box(page).press("Enter");
}

/// Saves the recovery key on `page`, from its settings where it isn't shown
/// yet, and gives it.
async function savesKey(page: Page): Promise<string> {
  const shown = page.getByRole("dialog", { name: "Save your recovery key" });
  const opened = !(await shown.isVisible());
  if (opened) await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Save recovery key…" }).click({ timeout: 30_000 });
  const key = (await shown.locator("code.recovery-key").textContent({ timeout: 30_000 }))!;
  await shown.getByRole("button", { name: "I've saved it" }).click();
  await shown.getByLabel("Last group of your key").fill(key.split("-").at(-1)!);
  await shown.getByRole("button", { name: "Done" }).click();
  await expect(shown).toHaveCount(0, { timeout: 30_000 });
  if (opened) await closeSettings(page);
  return key;
}

/// Shows the recovery key kept on `page` from its settings, and gives it.
async function readsKey(page: Page): Promise<string> {
  await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Save recovery key…" }).click({ timeout: 30_000 });
  const shown = page.getByRole("dialog", { name: "Save your recovery key" });
  const key = (await shown.locator("code.recovery-key").textContent({ timeout: 30_000 }))!.trim();
  await shown.getByRole("button", { name: "Later" }).click();
  await closeSettings(page);
  return key;
}

/// What the app says by itself about a recovery key.
const keyNotice = (page: Page) => page.getByRole("region", { name: "Recovery key", exact: true });

/// Checks one of the app's screens against WCAG 2.2 A and AA with axe,
/// and saves a screenshot of it when E2E_SHOTS names a folder. A failed
/// check is soft, so the test goes on to the screens after it and each
/// one's failures are reported.
async function screen(page: Page, name: string) {
  const dir = process.env.E2E_SHOTS;
  // Checked in the light theme and the dark one: each has its own colours.
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme });
    // A fade still running (a message's time appearing on focus, or a
    // colour changing with the theme) is checked as it ends, not part way.
    // One that loops (a ring) never ends.
    // Two frames first, so a change of theme has started its transitions.
    await page.evaluate(async () => {
      for (let i = 0; i < 2; i++) await new Promise((done) => requestAnimationFrame(done));
      await Promise.all(
        document
          .getAnimations()
          .filter((a) => a.effect?.getComputedTiming().endTime !== Infinity)
          .map((a) => a.finished.catch(() => undefined)),
      );
    });
    if (dir) await page.screenshot({ path: `${dir}/${name}${colorScheme === "dark" ? "-dark" : ""}.png` });
    const { violations } = await new AxeBuilder({ page })
      .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
      .analyze();
    // The rule for it speaks only of a list that happens to scroll now.
    const shut = await page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>("[role=log]")]
        .filter((log) => log.checkVisibility() && ![log, ...log.querySelectorAll<HTMLElement>("*")].some((e) => e.tabIndex >= 0 && e.checkVisibility()))
        .map((log) => log.ariaLabel),
    );
    expect.soft(shut, `lists in ${name} the keyboard can't reach`).toEqual([]);
    const found = violations.map((v) => `${v.id}: ${v.help} at ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
    expect.soft(found, `accessibility of ${name} (${colorScheme})`).toEqual([]);
  }
  await page.emulateMedia({ colorScheme: null });
}

/// The `screen` check at two phones' widths, and that everything in `part`
/// of the page fits them: nothing sticks out of the screen, and no button
/// cuts its words.
async function phones(page: Page, part: Locator, name: string) {
  // Playwright's Firefox gives a tab behind another no new size.
  if (FIREFOX) await page.bringToFront();
  for (const [width, height] of [
    [360, 740],
    [412, 915],
  ]) {
    await page.setViewportSize({ width, height });
    await expect(part).toBeVisible();
    const wide = await part.evaluate((root) =>
      [root, ...root.querySelectorAll("*")]
        // Firefox still tells the old place of what a closed <details> hides.
        .filter((e) => {
          const box = e.getBoundingClientRect();
          return e.checkVisibility() && (box.left < -0.5 || box.right > innerWidth + 0.5 || (e.matches("button") && e.scrollWidth > e.clientWidth));
        })
        .map((e) => `${e.tagName} ${e.textContent?.slice(0, 60)}`),
    );
    expect.soft(wide, `${name} at ${width}`).toEqual([]);
    await screen(page, `${name}-${width}`);
  }
  await page.setViewportSize({ width: 1280, height: 720 });
  // Drawn at that size: the browser can drop a reload asked for before.
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
}

/// Keeps a message with `text` on `page`'s device as an app that knows
/// nothing of search would: in the newest kept message's channel, before
/// every message kept there (so no change to the index's chunks reaches
/// it), sealed the same way, with the bytes kept counted, and the index
/// untouched.
function keepBehindIndex(page: Page, text: string): Promise<void> {
  return page.evaluate(
    async (text) => {
      const key = await new Promise<CryptoKey>((resolve, reject) => {
        const opening = indexedDB.open("moose");
        opening.onerror = () => reject(opening.error);
        opening.onsuccess = () => {
          const request = opening.result.transaction("kv").objectStore("kv").get("key");
          request.onsuccess = () => resolve(request.result as CryptoKey);
          request.onerror = () => reject(request.error);
        };
      });
      const db = await new Promise<IDBDatabase>((resolve, reject) => {
        const opening = indexedDB.open("moose-history");
        opening.onsuccess = () => resolve(opening.result);
        opening.onerror = () => reject(opening.error);
      });
      const done = <T,>(r: IDBRequest<T>) =>
        new Promise<T>((resolve, reject) => {
          r.onsuccess = () => resolve(r.result);
          r.onerror = () => reject(r.error);
        });
      type Row = { k: [string, string, number, number]; t: number; iv: Uint8Array; data: ArrayBuffer; n: number };
      const rows = await done(db.transaction("messages").objectStore("messages").getAll() as IDBRequest<Row[]>);
      const newest = rows.reduce((a, b) => (b.t > a.t ? b : a));
      const plain = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: newest.iv as BufferSource, additionalData: new TextEncoder().encode(JSON.stringify(newest.k)) },
        key,
        newest.data,
      );
      const message = { ...JSON.parse(new TextDecoder().decode(plain)), text, attachments: [] };
      message.id = Math.min(...rows.filter((r) => r.k[2] === newest.k[2]).map((r) => r.k[3])) - 1;
      const k: Row["k"] = [newest.k[0], newest.k[1], newest.k[2], message.id];
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const data = await crypto.subtle.encrypt(
        { name: "AES-GCM", iv, additionalData: new TextEncoder().encode(JSON.stringify(k)) },
        key,
        new TextEncoder().encode(JSON.stringify(message)),
      );
      const tx = db.transaction(["messages", "meta"], "readwrite");
      const n = data.byteLength + 64;
      tx.objectStore("messages").put({ k, t: message.serverTime, iv, data, n });
      const bytes = (await done(tx.objectStore("meta").get("bytes") as IDBRequest<number>)) ?? 0;
      tx.objectStore("meta").put(bytes + n, "bytes");
      await new Promise((resolve, reject) => {
        tx.oncomplete = resolve;
        tx.onerror = () => reject(tx.error);
      });
      db.close();
    },
    text,
  );
}

/// Every word the search index `page`'s device keeps holds, opened with
/// the device's own key.
function indexedWords(page: Page): Promise<string[]> {
  return page.evaluate(async () => {
    function all<T>(name: string, store: string): Promise<T[]> {
      return new Promise((resolve, reject) => {
        const opening = indexedDB.open(name);
        opening.onerror = () => reject(opening.error);
        opening.onsuccess = () => {
          const request = opening.result.transaction(store).objectStore(store).getAll();
          request.onsuccess = () => {
            opening.result.close();
            resolve(request.result as T[]);
          };
          request.onerror = () => reject(request.error);
        };
      });
    }
    const key = await new Promise<CryptoKey>((resolve, reject) => {
        const opening = indexedDB.open("moose");
        opening.onerror = () => reject(opening.error);
        opening.onsuccess = () => {
          const request = opening.result.transaction("kv").objectStore("kv").get("key");
          request.onsuccess = () => resolve(request.result as CryptoKey);
          request.onerror = () => reject(request.error);
        };
      });
    const chunks = await all<{ k: unknown[]; iv: Uint8Array; data: ArrayBuffer }>("moose-search", "chunks");
    const found: string[] = [];
    for (const c of chunks) {
      const plain = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: c.iv as BufferSource, additionalData: new TextEncoder().encode(JSON.stringify(["search", ...c.k])) },
        key,
        c.data,
      );
      found.push(...(JSON.parse(new TextDecoder().decode(plain)) as { words: string[] }).words);
    }
    return found;
  });
}

function log(page: Page) {
  return page.getByRole("log", { name: "Messages in general" });
}
/// Sees that `text`, said long ago, is in `log(page)`, which draws only what is
/// near the screen: how much was said since doesn't matter.
async function saidBefore(page: Page, text: string) {
  await expect(async () => {
    await log(page).evaluate((el) => (el.scrollTop = 0));
    await expect(log(page).getByText(text)).toBeVisible({ timeout: 1_000 });
  }).toPass({ timeout: 30_000 });
}

/// Does `what` to a message: its buttons are there while it is pointed at.
async function act(message: Locator, what: string) {
  await message.hover();
  await message.getByRole("button", { name: what, exact: true }).click();
}

/// Keeps the page's peer connections, so a test can read what its
/// browser decodes.
async function keepPeers(page: Page) {
  await page.addInitScript(() => {
    const kept: RTCPeerConnection[] = [];
    (globalThis as { __peers?: RTCPeerConnection[] }).__peers = kept;
    const Original = RTCPeerConnection;
    globalThis.RTCPeerConnection = class extends Original {
      constructor(config?: RTCConfiguration) {
        super(config);
        kept.push(this);
      }
    };
  });
}

/// Keeps every 16-byte key the page hands WebCrypto to derive from: the
/// call's frame keys, which the app gives LiveKit's key provider.
async function keepFrameKeys(page: Page) {
  await page.addInitScript(() => {
    const kept: string[] = [];
    (globalThis as { __frameKeys?: string[] }).__frameKeys = kept;
    const importKey = crypto.subtle.importKey.bind(crypto.subtle);
    crypto.subtle.importKey = ((format: string, data: BufferSource, ...rest: unknown[]) => {
      const bytes = ArrayBuffer.isView(data)
        ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength)
        : data instanceof ArrayBuffer
          ? new Uint8Array(data)
          : null;
      if (format === "raw" && bytes?.byteLength === 16) kept.push([...bytes].map((b) => b.toString(16).padStart(2, "0")).join(""));
      return (importKey as (...args: unknown[]) => Promise<CryptoKey>)(format, data, ...rest);
    }) as typeof crypto.subtle.importKey;
  });
}

/// Which of `needles` the memory of the LiveKit at `port` holds, read from
/// /proc (the tests run as the user that started it). It lets others go on
/// between its pieces: a page's signalling passes through this process, and a
/// call whose signalling is silent for 15 s drops.
async function inLiveKitMemory(port: number, needles: Buffer[]): Promise<boolean[]> {
  const pid = readdirSync("/proc").find((entry) => {
    if (!/^\d+$/.test(entry)) return false;
    try {
      const argv = readFileSync(`/proc/${entry}/cmdline`, "utf8").split("\0");
      const config = argv[argv.indexOf("--config") + 1];
      return (
        argv[0] === process.env.MOOSE_TEST_LIVEKIT &&
        argv.includes("--config") &&
        readFileSync(config, "utf8").startsWith(`port: ${port}\n`)
      );
    } catch {
      return false;
    }
  });
  if (!pid) throw new Error("The test LiveKit server isn't running.");
  const found = needles.map(() => false);
  const memory = openSync(`/proc/${pid}/mem`, "r");
  const chunk = Buffer.alloc(16 << 20);
  const overlap = Math.max(...needles.map((n) => n.length)) - 1;
  try {
    for (const line of readFileSync(`/proc/${pid}/maps`, "utf8").trim().split("\n")) {
      const [range, perms, , , , name] = line.split(/\s+/);
      if (!perms.startsWith("r") || name === "[vvar]" || name === "[vsyscall]") continue;
      const [start, end] = range.split("-").map((x) => BigInt(`0x${x}`));
      for (let at = start; at < end; at += BigInt(chunk.length - overlap)) {
        const length = Number(end - at < BigInt(chunk.length) ? end - at : BigInt(chunk.length));
        let read = 0;
        try {
          read = readSync(memory, chunk, 0, length, at);
        } catch {
          break;
        }
        const view = chunk.subarray(0, read);
        needles.forEach((needle, i) => {
          if (!found[i] && view.includes(needle)) found[i] = true;
        });
        await new Promise((done) => setImmediate(done));
        if (read < length) break;
      }
    }
  } finally {
    closeSync(memory);
  }
  return found;
}

/// The share of the call audio the page's browser received over `ms`
/// that it couldn't decode and had to fill in (0 when every frame
/// decrypted, near 1 when none did). Counted before playback, so it
/// doesn't depend on whether the app plays the audio.
async function undecoded(page: Page, ms = 3_000): Promise<number> {
  const read = () =>
    page.evaluate(async () => {
      let received = 0;
      let concealed = 0;
      for (const peer of (globalThis as { __peers?: RTCPeerConnection[] }).__peers ?? []) {
        if (peer.connectionState === "closed") continue;
        (await peer.getStats()).forEach(
          (entry: { type: string; kind?: string; totalSamplesReceived?: number; concealedSamples?: number }) => {
            if (entry.type !== "inbound-rtp" || entry.kind !== "audio") return;
            received += entry.totalSamplesReceived ?? 0;
            concealed += entry.concealedSamples ?? 0;
          },
        );
      }
      return { received, concealed };
    });
  const before = await read();
  await page.waitForTimeout(ms);
  const after = await read();
  const received = after.received - before.received;
  if (received <= 0) throw new Error("No call audio arrived to measure.");
  return (after.concealed - before.concealed) / received;
}

/// Prepended to the app's engine worker: while `__gateway.cut` is set,
/// nothing passes either way on the connection to the server, as if the
/// server never told this device anything. `release()` closes it, so the
/// app reconnects and catches up. While `__gateway.offline` is set, new
/// connections to servers never open, as if they were out of reach; while
/// `__gateway.mute` is set, the server is heard but nothing sent reaches it,
/// and while `__gateway.deaf` is, what is sent does and no answer comes.
/// What comes does so `__gateway.lag` milliseconds later.
/// Connections whose address holds one of the strings in `self.__away`,
/// set before it runs, never open. The worker's clock runs
/// `__gateway.skew` milliseconds off. While `__gateway.hold` is set, the
/// first frame of each connection whose address holds it, its sign-in,
/// waits in `held` for `pass()`; it starts as `self.__hold`.
const GATEWAY_CUT = `(() => {
  const Original = WebSocket;
  const sockets = new Set();
  const begun = new WeakSet();
  const now = Date.now.bind(Date);
  Date.now = () => now() + self.__gateway.skew;
  self.__gateway = {
    skew: 0,
    cut: false,
    offline: false,
    mute: false,
    deaf: false,
    lag: 0,
    /// Connections opened since mark() whose sends mute dropped.
    dropped: new Set(),
    old: new Set(),
    hold: self.__hold,
    held: [],
    pass() {
      const held = this.held;
      this.held = [];
      for (const [socket, data] of held) if (socket.readyState === 1) Original.prototype.send.call(socket, data);
    },
    mark() {
      this.old = new Set(sockets);
      this.dropped.clear();
    },
    release() {
      this.cut = false;
      for (const socket of sockets) socket.close();
    },
  };
  self.WebSocket = class extends Original {
    constructor(url, protocols) {
      const gateway = String(url).endsWith("/v1/gateway");
      const away = (self.__away || []).some((a) => String(url).includes(a));
      super(gateway && (self.__gateway.offline || away) ? "ws://127.0.0.1:65535/v1/gateway" : url, protocols);
      if (!gateway) return;
      sockets.add(this);
      this.addEventListener("close", () => sockets.delete(this));
      this.addEventListener("message", (event) => {
        const { cut, deaf, lag } = self.__gateway;
        if (cut || deaf || (lag && !event.late)) event.stopImmediatePropagation();
        if (!lag || event.late || cut || deaf) return;
        setTimeout(() => this.dispatchEvent(Object.assign(new MessageEvent("message", { data: event.data }), { late: true })), lag);
      });
    }
    send(data) {
      if (sockets.has(this) && !begun.has(this)) {
        begun.add(this);
        const hold = self.__gateway.hold;
        if (hold && this.url.includes(hold)) return void self.__gateway.held.push([this, data]);
      }
      if (sockets.has(this) && self.__gateway.mute && !self.__gateway.old.has(this)) self.__gateway.dropped.add(this);
      if (sockets.has(this) && (self.__gateway.cut || self.__gateway.mute)) return;
      super.send(data);
    }
  };
  // A sealed message goes by a request of its own.
  const fetch = self.fetch.bind(self);
  self.fetch = (input, init) => {
    const { cut, mute } = self.__gateway;
    const sealed = String(input.url ?? input).endsWith("/v1/sealed");
    return sealed && (cut || mute) ? Promise.reject(new TypeError("Failed to fetch")) : fetch(input, init);
  };
})();
`;
const ENGINE_WORKER = /\/assets\/worker-[\w-]+\.js$/;

/// A new browser at Bea's home (the second server, or the one at `home` beside
/// the first at `other`), at its password sign-in with her name filled in. `prepare` runs before the page loads.
async function browserOfBea(browser: Browser, prepare?: (page: Page) => Promise<void>, home = ORIGIN_B, other = ORIGIN) {
  const context = await browser.newContext();
  await context.route(
    (url) => url.host === "localhost",
    (route) => route.continue({ url: route.request().url().replace("http://localhost/", `${other}/`) }),
  );
  const page = await context.newPage();
  await prepare?.(page);
  await page.goto(home);
  await expect(page.getByRole("heading", { name: "Already have an account here?" })).toBeVisible();
  await page.getByLabel("Your name here").fill("bea");
  return { context, page };
}

// What such a stand-in answers isn't to be kept: WebKit would run it again
// once the route is gone.

/// Serves `page` the app's engine worker with GATEWAY_CUT before it, and
/// `away` as the servers it never reaches.
async function cuttable(page: Page | BrowserContext, away: string[] = []) {
  await page.route(ENGINE_WORKER, async (route) => {
    // The test's own lookups don't resolve the second server's name.
    const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
    const headers = { ...response.headers() };
    delete headers["content-encoding"];
    delete headers["content-length"];
    headers["cache-control"] = "no-store";
    await route.fulfill({
      status: response.status(),
      headers,
      body: `self.__away = ${JSON.stringify(away)}; self.__hold = ${JSON.stringify(holds.get(page) ?? null)};` + GATEWAY_CUT + (await response.text()),
    });
  });
}

/// The page's engine worker, which `cuttable` gave GATEWAY_CUT.
function gatewayOf(page: Page) {
  const worker = page.workers().find((w) => ENGINE_WORKER.test(w.url()));
  if (!worker) throw new Error("The page's engine worker isn't running.");
  return worker;
}

/// What the page's browser keeps for the app: only the key that would
/// seal an account, once it keeps none, and marks that say nothing.
function kept(page: Page) {
  return page.evaluate(
    () =>
      new Promise<string[]>((done, fail) => {
        const request = indexedDB.open("moose");
        request.onerror = () => fail(request.error);
        request.onsuccess = () => {
          const db = request.result;
          const names = db.objectStoreNames;
          if (names.length === 0) return done([]);
          const keys = db.transaction(names[0]).objectStore(names[0]).getAllKeys();
          keys.onsuccess = () => done((keys.result as IDBValidKey[]).map(String));
          keys.onerror = () => fail(keys.error);
        };
      }),
  );
}
/// How it names the devices that signed out there.
const marks = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<string[]>((done, fail) => {
        const request = indexedDB.open("moose");
        request.onerror = () => fail(request.error);
        request.onsuccess = () => {
          const value = request.result.transaction("kv").objectStore("kv").get("signedOut");
          value.onsuccess = () => (request.result.close(), done(value.result));
          value.onerror = () => fail(value.error);
        };
      }),
  );

/// The size of the sealed record of what was written in the page's browser
/// and not sent, 0 for none: it grows as a message is added.
function writtenBytes(page: Page) {
  return page.evaluate(
    () =>
      new Promise<number>((done, fail) => {
        const request = indexedDB.open("moose");
        request.onerror = () => fail(request.error);
        request.onsuccess = () => {
          const db = request.result;
          const record = db.transaction("kv").objectStore("kv").get("drafts");
          record.onsuccess = () => {
            db.close();
            done((record.result as { data: ArrayBuffer } | undefined)?.data.byteLength ?? 0);
          };
          record.onerror = () => fail(record.error);
        };
      }),
  );
}

/// Keeps anything from being written to `store` of the page's database
/// `name` until `letGo`, or until the page ends.
function holdShut(page: Page, name: string, store: string) {
  return page.evaluate(
    ([name, store]) =>
      new Promise<void>((held, fail) => {
        const request = indexedDB.open(name);
        request.onerror = () => fail(request.error);
        request.onsuccess = () => {
          const db = request.result;
          const records = db.transaction(store, "readwrite").objectStore(store);
          let shut = true;
          Object.assign(globalThis, { __letGo: () => (shut = false) });
          const hold = () => {
            held();
            if (shut) records.count().onsuccess = hold;
            else db.close();
          };
          records.count().onsuccess = hold;
        };
      }),
    [name, store],
  );
}

const letGo = (page: Page) => page.evaluate(() => void (globalThis as unknown as { __letGo: () => void }).__letGo());

/// How many messages the page's browser keeps (sealed) for `where`: a
/// community's host, or a conversation's key; for every place without it.
function keptMessages(page: Page, where?: string) {
  return page.evaluate(
    (where) =>
      new Promise<number>((done, fail) => {
        const request = indexedDB.open("moose-history");
        // Not there: nothing is kept, and none is made by looking.
        request.onupgradeneeded = () => request.transaction!.abort();
        request.onerror = () => (request.error?.name === "AbortError" ? done(0) : fail(request.error));
        request.onsuccess = () => {
          const db = request.result;
          const keys = db.transaction("messages").objectStore("messages").getAllKeys();
          keys.onsuccess = () => {
            db.close();
            done((keys.result as [string][]).filter((k) => where === undefined || k[0] === where).length);
          };
          keys.onerror = () => fail(keys.error);
        };
      }),
    where,
  );
}

/// Drops and creates the database `db`, for a server a test starts.
function freshDatabase(db: string) {
  execFileSync("psql", [
    process.env.MOOSE_TEST_DATABASE_URL!,
    "-qc",
    `DROP DATABASE IF EXISTS ${db} WITH (FORCE)`,
    "-c",
    `CREATE DATABASE ${db}`,
  ]);
}

/// A folder for the files of the server on `db`, kept across its restarts.
function mediaDir(db: string): string {
  const dir = `${tmpdir()}/moose_e2e_media_${db}`;
  mkdirSync(dir, { recursive: true });
  return dir;
}

/// Starts a server a test starts and stops itself, at `domain`, listening
/// on `port`, once it answers; `env` adds to or overrides its settings, and
/// `program` is another version of it.
async function startServer(db: string, domain: string, port: number, env: Record<string, string> = {}, program = "../target/debug/moosed"): Promise<ChildProcess> {
  const out = env.MOOSE_TEST_OUTPUT ? openSync(env.MOOSE_TEST_OUTPUT, "a") : "ignore";
  const server = spawn(program, ["serve"], {
    env: {
      ...process.env,
      MOOSE_DATABASE_URL: databaseUrl(db),
      MOOSE_DOMAIN: domain,
      MOOSE_LISTEN: `127.0.0.1:${port}`,
      MOOSE_WEB_ORIGIN: `http://${domain}:${port}`,
      MOOSE_WEB_DIR: "dist",
      MOOSE_MEDIA_DIR: mediaDir(db),
      MOOSE_PEER_ORIGINS: PEERS,
      ...env,
    },
    stdio: ["ignore", out, out],
  });
  await expect
    .poll(() => fetch(`http://127.0.0.1:${port}/healthz`).then((r) => r.ok, () => false), { timeout: 30_000, intervals: [25, 50, 100] })
    .toBe(true);
  return server;
}

function stop(server: ChildProcess, signal: NodeJS.Signals = "SIGTERM") {
  return new Promise<void>((done) => {
    if (server.exitCode !== null) return done();
    server.once("exit", () => done());
    server.kill(signal);
  });
}

/// Serves the app's own files to the page while its server is stopped, as
/// the service worker does, which these tests run without.
function serveAppAlone(page: Page, origin: string) {
  return page.context().route(
    (url) => url.origin === origin,
    (route) => {
      const { pathname } = new URL(route.request().url());
      const file = `dist${pathname === "/" ? "/index.html" : pathname}`;
      return existsSync(file) ? route.fulfill({ path: file }) : route.abort("connectionrefused");
    },
  );
}

/// The document a server at `origin` serves for `name`, as base64, or the
/// status it answered.
function servedDocument(origin: string, name: string) {
  return fetch(`${origin}/.well-known/moose/id/${name}`).then(async (r) =>
    r.ok ? Buffer.from(await r.arrayBuffer()).toString("base64") : `${r.status}`,
  );
}

/// Makes the call service whose stand-in is at `port` hostile: it says it took
/// people out of calls but leaves them in (scripts/e2e-livekit-api.mjs).
async function hostileCalls(port: number, on: boolean) {
  const reply = await fetch(`http://127.0.0.1:${port}/hostile`, { method: "POST", body: on ? "on" : "off" });
  expect(await reply.text()).toBe(on ? "on" : "off");
}

/// Takes `page` into `community` as `name`, by its setup link or an invite,
/// with a passkey, or with `password` where one is given.
async function enters(page: Page, link: string, community: string, name: string, password?: string) {
  await page.goto(link);
  const founds = link.includes("/claim#");
  if (founds) await page.getByLabel("Community name").fill(community);
  await page.getByLabel("What should people call you?").fill(name);
  if (password) await page.getByLabel("Choose a password").fill(password);
  else await page.getByRole("button", { name: "Use a passkey instead" }).click();
  await page.getByRole("button", { name: founds ? "Create community" : `Join ${community}` }).click();
  await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
}

/// A server of a test's own, `port` ports after the first and named as that
/// one is, so what is said of "localhost" is said of it. It and `others` reach
/// each other by `peers`.
async function namesake(port: number, name: string, others: { domain: string; port: number }[] = [], env: Record<string, string> = {}) {
  const at = PORT + port;
  const origin = `http://localhost:${at}`;
  const db = `${DB}_${name}`;
  const peers = { MOOSE_PEER_ORIGINS: originsOf([{ domain: "localhost", port: at }, ...others]) };
  freshDatabase(db);
  const server = await startServer(db, "localhost", at, { ...peers, ...env });
  return { port: at, origin, db, peers, server };
}

/// Such a server with Ada's Book club, and the invite to it.
async function bookClub(browser: Browser, port: number, name: string, others: { domain: string; port: number }[] = []) {
  const club = await namesake(port, name, others);
  const { context, page: ada } = await person(browser);
  const end = async () => {
    await context.close();
    await stop(club.server);
  };
  try {
    await enters(ada, setupLink(club.db, "localhost", club.origin), "Book club", "Ada");
    const invite = await inviteFrom(ada);
    await send(ada, "the club starts here");
    await expect(log(ada).locator(".message:not(.pending)", { hasText: "the club starts here" })).toBeVisible({ timeout: 30_000 });
    return { ...club, invite, end };
  } catch (error) {
    await end();
    throw error;
  }
}

/// The settings of a server whose calls run on the LiveKit at `port`, with its
/// room service at `api`.
const callsOn = (port: number, api = port) => ({
  MOOSE_LIVEKIT_URL: `ws://127.0.0.1:${port}`,
  MOOSE_LIVEKIT_API_URL: `http://127.0.0.1:${api}`,
  MOOSE_LIVEKIT_API_KEY: "moose",
  MOOSE_LIVEKIT_API_SECRET: "e2e-livekit-secret-of-at-least-32-characters",
});

test.describe.serial("a community from its setup link", () => {
  let owner: Page;
  let ownerRecovery: string;
  let erin: Page;
  let sam: Page;
  let bea: Page;
  let invite: string;
  let goInvite: string;

  test("the setup link founds the community with one passkey prompt", async ({ browser }) => {
    owner = (await person(browser)).page;
    // While __signalBlocked is set the call server's signalling is shut, as
    // when its service is down. While __mediaBlocked is set the browser never
    // learns the call server's media addresses, as when a firewall drops TCP
    // 7881 and UDP 7882 but lets the signalling through on 443.
    let signalBlocked = false;
    await owner.routeWebSocket(/\/rtc/, (page) => {
      if (signalBlocked) return page.close();
      const server = page.connectToServer();
      page.onMessage((message) => server.send(message));
      server.onMessage((message) => page.send(message));
    });
    await owner.addInitScript(() => {
      const state = globalThis as { __mediaBlocked?: boolean };
      const strip = (sdp: string) =>
        sdp
          .split("\r\n")
          .filter((line) => !line.startsWith("a=candidate"))
          .join("\r\n");
      const Original = RTCPeerConnection;
      globalThis.RTCPeerConnection = class extends Original {
        override addIceCandidate(candidate?: RTCIceCandidateInit | null) {
          return state.__mediaBlocked ? Promise.resolve() : super.addIceCandidate(candidate ?? undefined);
        }
        override setRemoteDescription(description: RTCSessionDescriptionInit) {
          if (state.__mediaBlocked && description.sdp) description = { type: description.type, sdp: strip(description.sdp) };
          return super.setRemoteDescription(description);
        }
      };
    });
    const mediaBlocked = (on: boolean) =>
      owner.evaluate((on) => ((globalThis as { __mediaBlocked?: boolean }).__mediaBlocked = on), on);
    await owner.goto(setupLink());
    await owner.getByLabel("Community name").fill("Book club");
    await owner.getByLabel("What should people call you?").fill("Ada");
    await screen(owner, "1-setup");
    await owner.getByRole("button", { name: "Use a passkey instead" }).click();
    await owner.getByRole("button", { name: "Create community" }).click();

    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(owner.getByRole("button", { name: "general", exact: true })).toBeVisible();
    // The setup token is gone from the address bar.
    expect(new URL(owner.url()).hash).toBe("");
    expect(new URL(owner.url()).pathname).toBe("/");
    // Nothing asks for the recovery key before the first message.
    await expect(owner.getByText("Save your recovery key")).toHaveCount(0);

    // "Later" puts what is left to do off for a week, across visits.
    const setup = owner.getByRole("region", { name: "Finish setting up" });
    // WebKit isn't asked to keep what is stored: it says what it deletes.
    const steps = WEBKIT ? 2 : 3;
    await expect(setup).toContainText(`1 of ${steps}`);
    await setup.getByRole("button", { name: "Later" }).click();
    await expect(setup).toHaveCount(0);
    await owner.reload();
    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(setup).toHaveCount(0);
    await owner.evaluate(() => {
      const kept = JSON.parse(localStorage.getItem("moose.setup")!);
      localStorage.setItem("moose.setup", JSON.stringify({ ...kept, until: Date.now() - 1 }));
    });
    await owner.reload();
    await expect(setup).toContainText(`1 of ${steps}`, { timeout: 30_000 });
    ownerRecovery = await savesKey(owner);

    const check = owner.getByRole("dialog", { name: "Test a call" });
    if (WEBKIT) {
      // No call goes through here.
      await setup.getByRole("button", { name: "Test a call" }).click();
      await check.getByRole("button", { name: "Test a call" }).click();
      await check.getByRole("button", { name: "Skip", exact: true }).click({ timeout: 60_000 });
    } else {
      // The owner checks that calls reach the server, with no microphone.
      // Closing it part way tests nothing and leaves no call behind.
      await mediaBlocked(true);
      await setup.getByRole("button", { name: "Test a call" }).click();
      await check.getByRole("button", { name: "Test a call" }).click();
      await check.getByRole("button", { name: "Close" }).click();
      await expect(owner.getByRole("button", { name: "Leave call" })).toHaveCount(0);
      await setup.getByRole("button", { name: "Test a call" }).click();
      await expect(check.getByRole("alert")).toHaveCount(0);
      // The call server is down: the owner is told it doesn't answer.
      signalBlocked = true;
      await check.getByRole("button", { name: "Test a call" }).click();
      await expect(check.getByRole("alert")).toContainText("The call server doesn't answer", { timeout: 30_000 });
      signalBlocked = false;
      // Its media ports are blocked: the owner is told which to open.
      await check.getByRole("button", { name: "Try again" }).click();
      await expect(check.getByRole("alert")).toContainText("Allow TCP port 7881 and UDP port 7882", { timeout: 30_000 });
      await mediaBlocked(false);
      await check.getByRole("button", { name: "Try again" }).click();
      await expect(check.getByRole("status")).toHaveText("Calls work on this server.", { timeout: 30_000 });
      await expect(owner.getByRole("button", { name: "Leave call" })).toHaveCount(0);
      await check.getByRole("button", { name: "Done" }).click();
    }
    // This browser didn't agree to keep what is stored.
    if (!WEBKIT) {
      await expect(setup).toContainText("2 of 3");
      await setup.getByRole("button", { name: "Hide" }).click();
    }
    // What is left until someone joins.
    await expect(setup).toContainText("Nobody else is here yet");
    await dialogGone(owner);
    await owner.reload();
    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(setup.getByRole("button")).toHaveText(["Later", "Invite…"]);

    await owner.getByRole("button", { name: "Invite people" }).click();
    invite = await owner.getByLabel("Community invite link").inputValue();
    await screen(owner, "1a-invite");
    // A browser that doesn't allow copying: the button doesn't say it
    // copied, and the link is there to copy by hand.
    await owner.evaluate(() => {
      navigator.clipboard.writeText = () => Promise.reject(new DOMException("Write permission denied.", "NotAllowedError"));
    });
    const inviting = owner.getByRole("dialog");
    await inviting.getByRole("button", { name: "Copy", exact: true }).first().click();
    await expect(inviting.getByRole("alert")).toHaveText("The browser didn't allow copying. Select the link above and copy it.");
    await expect(inviting.getByRole("button", { name: "Copied" })).toHaveCount(0);
    // The link names the community's root, so no server can pass off
    // another community as this one.
    expect(invite).toMatch(new RegExp(`^${ORIGIN}/invite#[\\w-]+\\.[\\w-]{43}\\.[\\w-]{43}$`));
    await owner.getByRole("button", { name: "Close" }).click();
    await expect(log(owner).getByText("Say hello!")).toBeVisible({ timeout: 30_000 });
    await send(owner, "the club starts here");
    await expect(log(owner).getByText("the club starts here")).toBeVisible();
  });

  test("a new person goes from the invite link to chatting with one decision", async ({ browser }) => {
    erin = (await person(browser)).page;
    // Her engine worker can be cut off from the server (GATEWAY_CUT).
    await cuttable(erin);
    const started = Date.now();
    await erin.goto(invite);
    await expect(erin.getByRole("heading", { name: "Book club" })).toBeVisible();
    await expect(erin.getByText("1 member", { exact: true })).toBeVisible();
    await erin.getByLabel("What should people call you?").fill("Erin");
    await screen(erin, "2-invite");
    await erin.getByRole("button", { name: "Use a passkey instead" }).click();
    await erin.getByRole("button", { name: "Join Book club" }).click();

    // What was said before she joined reaches her too.
    await expect(log(erin).getByText("the club starts here")).toBeVisible({ timeout: 30_000 });
    // Only the person who set the server up is offered the test call.
    await expect(erin.getByText("Check that people can call each other here.")).toHaveCount(0);
    await send(erin, "hello from Erin");
    await expect(log(erin).getByText("hello from Erin")).toBeVisible({ timeout: 60_000 });
    await expect(erin.locator(".message.pending")).toHaveCount(0);
    // The onboarding target: invite link to first message in 60 s.
    expect(Date.now() - started).toBeLessThan(60_000);

    await expect(log(owner).getByText("hello from Erin")).toBeVisible({ timeout: 30_000 });
    await expect(log(owner).getByText("Erin", { exact: true })).toBeVisible();
    await send(owner, "welcome, Erin");
    await expect(log(erin).getByText("welcome, Erin")).toBeVisible({ timeout: 30_000 });
    await screen(erin, "3-chat");

    const members = erin.getByRole("complementary", { name: "Members" });
    await expect(members.getByText("Ada")).toBeVisible();
    await expect(members.getByText("Erin")).toBeVisible();

    // On a phone the channel list and the chat take turns at the screen.
    const channels = erin.getByRole("navigation", { name: "Channels" });
    await erin.setViewportSize({ width: 360, height: 740 });
    await expect(channels).toBeHidden();
    await expect(box(erin)).toBeInViewport();
    await erin.getByRole("button", { name: "Channels" }).click();
    await expect(log(erin)).toBeHidden();
    await channels.getByRole("button", { name: "general", exact: true }).click();
    await expect(channels).toBeHidden();
    await expect(log(erin).getByText("welcome, Erin")).toBeInViewport();
    // The header's buttons fit beside the channel's name.
    await expect(erin.getByRole("button", { name: "Search messages" })).toBeInViewport({ ratio: 1 });
    await expect(erin.getByRole("button", { name: "Members", exact: true })).toBeInViewport({ ratio: 1 });
    // Home too: its list, then Friends, each as wide as the screen.
    const rail = erin.getByRole("navigation", { name: "Servers" });
    const conversations = erin.getByRole("navigation", { name: "Conversations" });
    const width = async (l: ReturnType<Page["locator"]>) => (await l.boundingBox())?.width ?? 0;
    await rail.getByRole("button", { name: "Home" }).click();
    expect(await width(conversations)).toBeGreaterThan(300);
    await conversations.getByRole("button", { name: "Friends" }).click();
    await expect(conversations).toBeHidden();
    expect(await width(erin.getByRole("main"))).toBeGreaterThan(300);
    await erin.getByRole("button", { name: "Conversations" }).click();
    await expect(conversations).toBeVisible();
    await rail.getByRole("button", { name: /^Book club/ }).click();
    // A large phone on its side, wider than 900px: the member list opens as a dialog.
    await erin.setViewportSize({ width: 932, height: 430 });
    const memberDialog = erin.getByRole("dialog", { name: "Members" });
    const membersButton = erin.getByRole("button", { name: "Members", exact: true });
    await expect(membersButton).toBeVisible();
    await membersButton.click();
    await expect(memberDialog.getByText("Ada")).toBeVisible();
    await erin.keyboard.press("Escape");
    await expect(memberDialog).toBeHidden();
    await erin.setViewportSize({ width: 1280, height: 720 });
    await expect(channels).toBeVisible();

    // Sounds are this device's own setting, kept across the reload below.
    const settings = erin.getByRole("dialog", { name: "Settings" });
    const effects = settings.getByRole("checkbox", { name: /Sound effects/ });
    await settingsOf(erin, "Notifications");
    await expect(effects).toBeChecked();
    await screen(erin, "3c-settings");
    await effects.uncheck();
    await settings.getByRole("button", { name: "Close" }).click();
    await dialogGone(erin);

    // After a reload the device picks up where it was: same identity,
    // history from the server, and it can still send.
    await erin.reload();
    await expect(log(erin).getByText("welcome, Erin")).toBeVisible({ timeout: 30_000 });
    await expect(log(erin).getByText("hello from Erin")).toBeVisible();
    await send(erin, "back after a reload");
    await expect(log(owner).getByText("back after a reload")).toBeVisible({ timeout: 30_000 });
    await expect(erin.getByRole("heading", { name: "Book club" })).toBeVisible();
    await settingsOf(erin, "Notifications");
    await expect(effects).not.toBeChecked();
    await settings.getByRole("button", { name: "Close" }).click();
  });

  test("a member sends an image and a file, and another sees the image and saves the file byte for byte", async () => {
    // A 2x2 PNG, and a file of several sealed chunks whose last is short.
    const png = Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4zwAE/xkgFAAb8gP91pbyKwAAAABJRU5ErkJggg==",
      "base64",
    );
    const notes = Buffer.alloc(200_000);
    for (let i = 0; i < notes.length; i++) notes[i] = (i * 31 + (i >> 8)) & 0xff;

    // The image is dropped on the message box and sent without text; it waits
    // among the messages while its upload is held back.
    let release = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    await owner.context().route("**/v1/media/**", async (route) => {
      if (route.request().method() === "PUT") await held;
      await route.continue();
    });
    const drop = await owner.evaluateHandle((bytes) => {
      const data = new DataTransfer();
      data.items.add(new File([new Uint8Array(bytes)], "cover.png", { type: "image/png" }));
      return data;
    }, [...png]);
    await owner.getByRole("textbox", { name: "Message #general" }).dispatchEvent("drop", { dataTransfer: drop });
    const chips = owner.getByRole("list", { name: "Files to send" });
    // By what it is, not the name it had.
    await expect(chips.getByText("photo.png")).toBeVisible();
    await expect(owner.getByRole("checkbox", { name: /^Remove hidden data/ })).toBeChecked();
    await owner.getByRole("textbox", { name: "Message #general" }).press("Enter");
    await expect(chips).toHaveCount(0);
    const waits = log(owner).getByText(/^Uploading its files: \d+ %$/);
    await owner.waitForTimeout(500);
    await expect(waits).toBeVisible();
    // What is written meanwhile goes ahead of it.
    await send(owner, "while that uploads");
    await expect(log(erin).getByText("while that uploads")).toBeVisible({ timeout: 30_000 });
    await expect(waits).toBeVisible();
    release();
    await expect(waits).toHaveCount(0, { timeout: 30_000 });
    await owner.context().unroute("**/v1/media/**");

    // A file taken out of the composer before sending isn't sent.
    let chooser = owner.waitForEvent("filechooser");
    await owner.getByRole("button", { name: "Attach files" }).click();
    await (await chooser).setFiles({ name: "draft.txt", mimeType: "text/plain", buffer: Buffer.from("not this one") });
    await expect(chips.getByText("draft.txt")).toBeVisible();
    await owner.getByRole("button", { name: "Remove draft.txt" }).click();
    await expect(chips).toHaveCount(0);

    // A file that fails while its message waits leaves the message
    // unsent, with its text, and says why.
    let fail = () => {};
    const failing = new Promise<void>((resolve) => (fail = resolve));
    await owner.context().route("**/v1/media/**", async (route) => {
      if (route.request().method() !== "PUT") return route.continue();
      await failing;
      await route.fulfill({ status: 500 });
    });
    const box = owner.getByRole("textbox", { name: "Message #general" });
    chooser = owner.waitForEvent("filechooser");
    await owner.getByRole("button", { name: "Attach files" }).click();
    await (await chooser).setFiles({ name: "broken.bin", mimeType: "application/octet-stream", buffer: Buffer.alloc(10) });
    await expect(chips.getByText("broken.bin")).toBeVisible();
    await box.fill("with the broken file");
    await box.press("Enter");
    await expect(waits).toBeVisible();
    fail();
    await expect(owner.getByText(/^broken\.bin: The server can't be reached/)).toBeVisible({ timeout: 30_000 });
    await expect(chips).toHaveCount(0);
    await expect(box).toHaveValue("");
    const unsent = log(owner).getByRole("article").filter({ hasText: "with the broken file" });
    await expect(unsent.getByText("Not sent", { exact: true })).toBeVisible();
    await unsent.getByRole("button", { name: "Remove" }).click();
    await expect(unsent).toHaveCount(0);
    await owner.context().unroute("**/v1/media/**");

    // The file goes by the Attach button, with text, labelled as a page.
    chooser = owner.waitForEvent("filechooser");
    await owner.getByRole("button", { name: "Attach files" }).click();
    await (await chooser).setFiles({ name: "notes.html", mimeType: "text/html", buffer: notes });
    await expect(chips.getByText("notes.html")).toBeVisible();
    await expect(chips.getByRole("progressbar")).toHaveCount(0, { timeout: 30_000 });
    await send(owner, "the notes");

    const image = log(erin).getByRole("button", { name: "Open photo.png" }).locator("img");
    await expect(image).toBeVisible({ timeout: 30_000 });
    // The page's security policy keeps it from fetching its own object
    // URLs, so the image is read back by its pixels: red, then blue.
    const pixels = await image.evaluate((img: HTMLImageElement) => {
      const canvas = document.createElement("canvas");
      canvas.width = img.naturalWidth;
      canvas.height = img.naturalHeight;
      const context = canvas.getContext("2d")!;
      context.drawImage(img, 0, 0);
      return { width: img.naturalWidth, data: [...context.getImageData(0, 0, canvas.width, canvas.height).data] };
    });
    expect(pixels.width).toBe(2);
    expect(pixels.data.slice(0, 8)).toEqual([255, 0, 0, 255, 0, 0, 255, 255]);

    await expect(log(erin).getByText("the notes")).toBeVisible();
    await expect(log(erin).getByText("draft.txt")).toHaveCount(0);
    await expect(log(erin).getByText("with the broken file")).toHaveCount(0);
    const card = log(erin).locator(".attachment.file", { hasText: "notes.html" });
    await expect(card.getByText("200.0 KB")).toBeVisible();
    // Only the image types shown keep their type: a file its sender
    // labels as a page is handed out as untyped bytes.
    await erin.evaluate(() => {
      const made = URL.createObjectURL;
      const types: string[] = [];
      (globalThis as { madeTypes?: string[] }).madeTypes = types;
      URL.createObjectURL = (o: Blob | MediaSource) => {
        if (o instanceof Blob) types.push(o.type);
        return made(o);
      };
    });
    const download = erin.waitForEvent("download");
    await card.getByRole("button", { name: "Download" }).click();
    const saved = await download;
    expect(saved.suggestedFilename()).toBe("notes.html");
    const got = readFileSync((await saved.path())!);
    expect(got.length).toBe(notes.length);
    expect(got.equals(notes)).toBe(true);
    expect(await erin.evaluate(() => (globalThis as { madeTypes?: string[] }).madeTypes)).toEqual(["application/octet-stream"]);
    await screen(erin, "3b-files");

    // A server that changes a stored file can't pass it off as the sender's.
    const dir = mediaDir(DB);
    // Stored as long as its padding makes it, 200,704 bytes, sealed in four.
    const stored = readdirSync(dir).find((name) => /^[0-9a-f]{32}$/.test(name) && readFileSync(`${dir}/${name}`).length === 200_768);
    expect(stored).toBeTruthy();
    const bytes = readFileSync(`${dir}/${stored}`);
    bytes[100_000] ^= 1;
    writeFileSync(`${dir}/${stored}`, bytes);
    await card.getByRole("button", { name: "Download" }).click();
    await expect(card.getByText("This file couldn't be opened.")).toBeVisible();

    // A file still being read when Enter is pressed goes with the words:
    // the picture's size is held back, so the worker hasn't heard of it.
    await owner.evaluate(() => {
      const g = globalThis as { releasePictures?: () => void };
      const src = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, "src")!;
      const held: [HTMLImageElement, string][] = [];
      Object.defineProperty(HTMLImageElement.prototype, "src", {
        configurable: true,
        get: src.get,
        set(this: HTMLImageElement, url: string) {
          if (url.startsWith("blob:")) held.push([this, url]);
          else src.set!.call(this, url);
        },
      });
      g.releasePictures = () => {
        Object.defineProperty(HTMLImageElement.prototype, "src", src);
        for (const [img, url] of held.splice(0)) img.src = url;
      };
    });
    chooser = owner.waitForEvent("filechooser");
    await owner.getByRole("button", { name: "Attach files" }).click();
    await (await chooser).setFiles({ name: "late.png", mimeType: "image/png", buffer: png });
    await box.fill("with the late picture");
    await box.press("Enter");
    await expect(waits).toBeVisible();
    await expect(box).toHaveValue("");
    await owner.evaluate(() => (globalThis as { releasePictures?: () => void }).releasePictures!());
    await expect(chips).toHaveCount(0, { timeout: 30_000 });
    const late = log(erin).getByRole("article").filter({ hasText: "with the late picture" });
    await expect(late.getByRole("button", { name: "Open photo.png" })).toBeVisible({ timeout: 30_000 });

    // Unticked, a picture goes under its own name. One that can't be cleaned
    // goes as it is byte for byte, and the one beside it without its place.
    const noted = Buffer.concat([png, Buffer.from("GPS 52.3702N")]);
    const broken = Buffer.from("fLaC, and then nothing a sound is made of");
    const hidden = owner.getByRole("checkbox", { name: /^Remove hidden data/ });
    const add = (name: string, mimeType: string, buffer: Buffer) => owner.locator('form input[type="file"]').setInputFiles({ name, mimeType, buffer });
    await add("trip.png", "image/png", noted);
    await expect(chips.getByText("photo.png")).toBeVisible();
    await screen(owner, "3c-hidden-data");
    await hidden.uncheck();
    await expect(chips.getByText("trip.png")).toBeVisible();
    await hidden.check();
    await expect(chips.getByText("photo.png")).toBeVisible();
    await add("half.flac", "audio/flac", broken);
    await chips.getByRole("button", { name: "Send as it is" }).click();
    await expect(chips.getByText("Goes as it is, with its hidden data")).toBeVisible();
    await expect(hidden).toBeChecked();
    await box.fill("as it is");
    await box.press("Enter");
    await expect(chips).toHaveCount(0, { timeout: 30_000 });
    const trip = log(erin).getByRole("article").filter({ hasText: "as it is" });
    const half = erin.waitForEvent("download");
    await trip.getByRole("button", { name: /^Download/ }).click({ timeout: 30_000 });
    expect((await half).suggestedFilename()).toBe("half.flac");
    expect(readFileSync((await (await half).path())!).equals(broken)).toBe(true);
    await trip.getByRole("button", { name: "Open photo.png" }).click();
    const kept = erin.waitForEvent("download");
    await erin.getByRole("dialog").getByRole("button", { name: "Download" }).click();
    expect(readFileSync((await (await kept).path())!).equals(png)).toBe(true);
    await erin.keyboard.press("Escape");

    // The next message's is ticked again. One that can't be cleaned holds the
    // message until it is taken out or goes as it is.
    await add("half.png", "image/png", png.subarray(0, 40));
    await expect(chips.getByText("Hidden data can't be removed")).toBeVisible();
    await expect(hidden).toBeChecked();
    await box.fill("with half a picture");
    await box.press("Enter");
    await expect(owner.getByText(/^Hidden data can't be removed from half\.png\./)).toBeVisible();
    await expect(box).toHaveValue("with half a picture");
    await owner.getByRole("button", { name: "Remove half.png" }).click();
    await expect(chips).toHaveCount(0);
    await box.fill("");
    // What Moose can't clean is only said.
    await add("letter.pdf", "application/pdf", Buffer.from("%PDF-1.7"));
    await expect(chips.getByText("May name its author")).toBeVisible();
    await expect(hidden).toHaveCount(0);
    await owner.getByRole("button", { name: "Remove letter.pdf" }).click();
    await expect(chips).toHaveCount(0);
  });

  test("a large file goes up in pieces and comes back the same, and one that changed on the way isn't sent", async ({}, info) => {
    const large = Buffer.alloc(40_000_000);
    for (let at = 0; at < large.length; at += 4096) large.writeUInt32LE(at + 1, at);
    const path = info.outputPath("large.bin");
    writeFileSync(path, large);
    const chips = owner.getByRole("list", { name: "Files to send" });
    const attach = async () => {
      const chooser = owner.waitForEvent("filechooser");
      await owner.getByRole("button", { name: "Attach files" }).click();
      await (await chooser).setFiles(path);
    };

    const ranges: string[] = [];
    await owner.context().route("**/v1/media/**", async (route) => {
      if (route.request().method() === "PUT") ranges.push(route.request().headers()["content-range"]);
      await route.continue();
    });
    await attach();
    await expect(chips.getByText("large.bin")).toBeVisible();
    await expect(chips.getByRole("progressbar")).toHaveCount(0, { timeout: 60_000 });
    expect(ranges).toHaveLength(3);
    expect(ranges[0]).toMatch(/^bytes 0-\d+\/\d+$/);
    await send(owner, "the large one");
    const card = log(erin).locator(".attachment.file", { hasText: "large.bin" });
    await expect(card).toBeVisible({ timeout: 30_000 });
    const download = erin.waitForEvent("download");
    await card.getByRole("button", { name: "Download" }).click();
    expect(readFileSync((await (await download).path())!).equals(large)).toBe(true);
    await owner.context().unroute("**/v1/media/**");

    // The second piece is lost, and the file is written to before it goes
    // again.
    const after: string[] = [];
    let pieces = 0;
    let changed = false;
    await owner.context().route("**/v1/media/**", async (route) => {
      if (route.request().method() !== "PUT") return route.continue();
      const range = route.request().headers()["content-range"];
      if (changed) after.push(range);
      if (range.startsWith("bytes *") || ++pieces !== 2) return route.continue();
      large[17_000_000] ^= 1;
      writeFileSync(path, large);
      // Whatever the clock's grain, it is another time than it was.
      utimesSync(path, new Date(0), new Date(0));
      changed = true;
      await route.abort("connectionfailed");
    });
    await attach();
    await expect(owner.getByText("large.bin changed while it was uploading. Add it again.")).toBeVisible({ timeout: 60_000 });
    await expect(chips).toHaveCount(0);
    expect(after.filter((range) => !range.startsWith("bytes *"))).toEqual([]);
    await owner.context().unroute("**/v1/media/**");
  });

  test("members reply to, react to and edit messages, formatted and with their own emoji, all sealed", async () => {
    // Erin's own emoji: redrawn small on her device, carried in each message.
    await settingsOf(erin, "Emoji");
    const settings = erin.getByRole("dialog", { name: "Settings" });
    await settings.getByRole("button", { name: "Add emoji…" }).click();
    await settings.getByLabel("Emoji name").fill("wave");
    await settings.getByLabel("Emoji image").setInputFiles({
      name: "wave.png",
      mimeType: "image/png",
      buffer: Buffer.from(
        "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4zwAE/xkgFAAb8gP91pbyKwAAAABJRU5ErkJggg==",
        "base64",
      ),
    });
    await settings.getByRole("button", { name: "Add emoji", exact: true }).click();
    await expect(settings.getByRole("list", { name: "Your custom emoji" }).getByText(":wave:")).toBeVisible();
    await settings.getByRole("button", { name: "Close" }).click();

    await send(owner, "is **anyone** reading the _first_ chapter?");
    const question = log(erin).locator(".message", { hasText: "is anyone reading the first chapter?" });
    await expect(question.locator("strong", { hasText: "anyone" })).toBeVisible({ timeout: 30_000 });
    await expect(question.locator("em", { hasText: "first" })).toBeVisible();

    // A reply names the message; the emoji shows for the owner, who never had it.
    await question.hover();
    await question.getByRole("button", { name: "Reply", exact: true }).click();
    await expect(erin.getByRole("status").getByText("Replying to")).toBeVisible();
    await send(erin, "me :wave:");
    const reply = log(owner).locator(".message", { has: owner.getByRole("img", { name: ":wave:" }) });
    await expect(reply).toBeVisible({ timeout: 30_000 });
    await expect(reply.locator(".replied")).toContainText("is anyone reading the first chapter?");

    // A reaction, and another member's on top of it.
    await reply.hover();
    await reply.getByRole("button", { name: "Add reaction" }).click();
    await owner.getByRole("dialog", { name: "Reaction" }).getByRole("button", { name: "party popper" }).click();
    const party = log(erin).getByRole("button", { name: /^🎉, 1 reaction from Ada/ });
    await expect(party).toBeVisible({ timeout: 30_000 });
    await party.click();
    await expect(log(owner).getByRole("button", { name: /^🎉, 2 reactions from Ada, Erin/ })).toBeVisible({ timeout: 30_000 });
    await screen(erin, "3d-reactions");
    // Taken back.
    await log(erin).getByRole("button", { name: /^🎉, 2 reactions/ }).click();
    await expect(log(owner).getByRole("button", { name: /^🎉, 1 reaction from Ada/ })).toBeVisible({ timeout: 30_000 });

    // Search finds a message by its words as shown, without formatting marks.
    const search = erin.getByRole("dialog", { name: "Search Book club" });
    const matches = search.getByRole("list", { name: "Matches" }).getByRole("listitem");
    async function find(query: string) {
      await search.getByRole("searchbox", { name: "Search messages" }).fill(query);
      await expect(search.getByRole("status")).not.toHaveText("Searching…", { timeout: 30_000 });
    }
    await erin.getByRole("button", { name: "Search messages" }).click();
    await find("first");
    await expect(matches).toHaveCount(1);
    await expect(matches.first()).toContainText("is anyone reading the first chapter?");
    await search.getByRole("button", { name: "Close" }).click();

    // The up arrow edits one's newest message; readers see the new text.
    const box = owner.getByRole("textbox", { name: "Message #general" });
    await box.press("ArrowUp");
    const editing = owner.getByRole("textbox", { name: "Edit your message" });
    await expect(editing).toHaveValue("is **anyone** reading the _first_ chapter?");
    await editing.fill("is anyone reading the second chapter?");
    await editing.press("Enter");
    const edited = log(erin).locator(".message .text", { hasText: "is anyone reading the second chapter?" });
    await expect(edited).toBeVisible({ timeout: 30_000 });
    await expect(edited.getByText("(edited)")).toBeVisible();
    // The reply shows the new text too.
    await expect(log(erin).locator(".replied")).toContainText("second chapter");
    // Search finds the edited message once, as it now reads, and no longer
    // by the words the edit took out; picking it shows it.
    await erin.getByRole("button", { name: "Search messages" }).click();
    await find("first");
    await expect(search.getByRole("status")).toContainText("Nothing found here since");
    await find("chapter");
    await expect(matches).toHaveCount(1);
    await expect(matches.first()).toContainText("second chapter");
    await matches.first().getByRole("button").click();
    await expect(log(erin).locator(".message.focused")).toContainText("second chapter");
  });

  test("a browser whose passkeys can't unlock a vault is asked for a password on the same screen, and a taken name is made unique", async ({
    browser,
  }) => {
    sam = (await person(browser, false)).page;
    await sam.goto(invite);
    // Erin's user name is taken, so this account gets another one.
    await sam.getByLabel("What should people call you?").fill("Erin");
    await sam.getByRole("button", { name: "Use a passkey instead" }).click();
    await sam.getByRole("button", { name: "Join Book club" }).click();
    await expect(sam.getByLabel("Choose a password")).toBeVisible({ timeout: 30_000 });
    await screen(sam, "4-password");
    await sam.getByLabel("Choose a password").fill("correct horse battery");
    await sam.getByRole("button", { name: "Join Book club" }).click();
    await send(sam, "hi, it's the other Erin");
    await expect(log(owner).getByText("hi, it's the other Erin")).toBeVisible({ timeout: 60_000 });
    const me = sam.locator("footer.me");
    await expect(me).toContainText(/erin\d{4}@localhost/);
  });

  test("a wrong invite link says so and what to do", async ({ browser }) => {
    const { page } = await person(browser);
    await page.goto(`${ORIGIN}/invite#AAAAAAAAAAAAAAAAAAAAAA`);
    await expect(page.getByRole("heading", { name: "This invite doesn't work" })).toBeVisible();
    // The server's reason says what to do, once.
    await expect(page.getByText("This invite doesn't exist. Check the link, or ask for a new one.")).toBeVisible();
    await expect(page.getByText("Ask whoever sent it for a new link.")).toHaveCount(0);
    await screen(page, "4a-wrong-invite");
    // Someone who joined with it before signs in from here.
    await page.getByLabel("Your name here").fill("erin");
    await page.getByLabel("Password", { exact: true }).fill("not the password");
    await signInCode(page, await keptCode(owner));
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(page.getByRole("alert")).toContainText("don't match an account here");
  });

  test("a used setup link is refused", async ({ browser }) => {
    const { page } = await person(browser);
    await page.goto(`${ORIGIN}/claim#not-the-token`);
    await expect(page.getByRole("heading", { name: "This setup link doesn't work" })).toBeVisible();
    await expect(page.getByLabel("Community name")).toHaveCount(0);
    await screen(page, "4b-used-setup-link");
  });

  test("members pin a message, reply in its thread and post in a forum, and a reply stays in its thread after a reload", async () => {
    test.setTimeout(300_000);
    // The owner may manage messages and pins one; Erin sees the pin.
    await send(owner, "the reading list is up");
    const listed = log(owner).locator(".message", { hasText: "the reading list is up" });
    await expect(listed).toBeVisible({ timeout: 30_000 });
    await act(listed, "Pin message");
    await expect(erin.getByRole("button", { name: "Pinned messages 1" })).toBeVisible({ timeout: 30_000 });
    await erin.getByRole("button", { name: "Pinned messages 1" }).click();
    const pins = erin.getByRole("dialog", { name: "Pinned in #general" });
    await expect(pins.getByText("the reading list is up")).toBeVisible();
    await screen(erin, "3d-pins");
    await pins.getByRole("button", { name: "Close" }).click();

    // Erin replies in its thread: the reply shows there, and the channel
    // shows only how many replies it has.
    await act(log(erin).locator(".message", { hasText: "the reading list is up" }), "Reply in thread");
    const reply = erin.getByRole("textbox", { name: "Reply in thread" });
    await reply.fill("can we add a mystery?");
    await reply.press("Enter");
    await expect(log(erin).getByText("can we add a mystery?")).toBeVisible({ timeout: 30_000 });
    await expect(erin.locator(".message.pending")).toHaveCount(0);
    await screen(erin, "3e-thread");
    await erin.getByRole("button", { name: "Back to #general" }).click();
    await expect(log(erin).getByRole("button", { name: "1 reply" })).toBeVisible();
    await expect(log(erin).getByText("can we add a mystery?")).toHaveCount(0);
    await expect(log(owner).getByRole("button", { name: "1 reply" })).toBeVisible({ timeout: 30_000 });
    await expect(log(owner).getByText("can we add a mystery?")).toHaveCount(0);
    await log(owner).getByRole("button", { name: "1 reply" }).click();
    await expect(log(owner).getByText("can we add a mystery?")).toBeVisible({ timeout: 30_000 });
    await owner.getByRole("button", { name: "Back to #general" }).click();

    // After a reload the reply is still in its thread, not the channel,
    // and the pin is still there.
    await erin.reload();
    await expect(log(erin).getByText("the reading list is up")).toBeVisible({ timeout: 30_000 });
    await expect(log(erin).getByRole("button", { name: "1 reply" })).toBeVisible({ timeout: 30_000 });
    await expect(log(erin).getByText("can we add a mystery?")).toHaveCount(0);
    await expect(erin.getByRole("button", { name: "Pinned messages 1" })).toBeVisible({ timeout: 30_000 });

    // A forum: each post has a title and its own thread.
    await owner.getByRole("button", { name: "Create channel", exact: true }).click();
    await owner.getByRole("radio", { name: "Forum" }).check();
    await owner.getByLabel("Channel name").fill("ideas");
    await owner.getByRole("button", { name: "Create channel" }).last().click();
    const forum = (page: Page) => page.getByRole("button", { name: /^ideas \(forum\)(\W+unread)?$/ });
    await expect(forum(erin)).toBeVisible({ timeout: 30_000 });
    await forum(erin).click();
    await erin.getByRole("textbox", { name: "Post title" }).fill("Meet in the park");
    await erin.getByRole("textbox", { name: "New post" }).fill("on sunny days, at least");
    await erin.getByRole("textbox", { name: "New post" }).press("Enter");
    const posts = (page: Page) => page.getByRole("list", { name: "Posts in ideas" });
    await expect(posts(erin).getByRole("button", { name: /Meet in the park/ })).toBeVisible({ timeout: 30_000 });
    await screen(erin, "3f-forum");
    await forum(owner).click();
    await posts(owner).getByRole("button", { name: /Meet in the park/ }).click();
    await expect(owner.getByRole("heading", { name: "Meet in the park" })).toBeVisible({ timeout: 30_000 });
    await owner.getByRole("textbox", { name: "Reply in thread" }).fill("yes please");
    await owner.getByRole("textbox", { name: "Reply in thread" }).press("Enter");
    await expect(posts(erin).getByRole("button", { name: /Meet in the park.*1 reply/ })).toBeVisible({ timeout: 30_000 });
    await owner.getByRole("button", { name: "Back to #ideas" }).click();

    // A post with more replies than a page of messages holds pushes no other
    // out: neither from what is kept nor from what the server gives.
    await owner.getByRole("textbox", { name: "Post title" }).fill("Ice cream");
    await owner.getByRole("textbox", { name: "New post" }).fill("which kind?");
    await owner.getByRole("textbox", { name: "New post" }).press("Enter");
    await posts(owner).getByRole("button", { name: /Ice cream/ }).click();
    for (let i = 1; i <= 105; i++) {
      await owner.getByRole("textbox", { name: "Reply in thread" }).fill(`kind ${i}`);
      await owner.getByRole("textbox", { name: "Reply in thread" }).press("Enter");
      await expect(owner.locator(".message:not(.pending)", { has: owner.getByText(`kind ${i}`, { exact: true }) })).toBeVisible({ timeout: 30_000 });
    }
    const both = async () => {
      await expect(posts(erin).getByRole("listitem")).toHaveText([/Ice cream.*105 replies/, /Meet in the park.*1 reply/], { timeout: 60_000 });
    };
    await both();
    // A reaction in a thread is no reply, though the server counts it as one.
    const last = owner.locator(".message", { has: owner.getByText("kind 105", { exact: true }) });
    await last.hover();
    await last.getByRole("button", { name: "Add reaction" }).click();
    await owner.getByRole("dialog", { name: "Reaction" }).getByRole("button", { name: "party popper" }).click();
    await expect(last.getByRole("button", { name: /^🎉, 1 reaction/ })).toBeVisible({ timeout: 30_000 });
    await posts(erin).getByRole("button", { name: /Ice cream/ }).click();
    await expect(erin.getByRole("button", { name: /^🎉, 1 reaction/ })).toBeVisible({ timeout: 30_000 });
    await erin.getByRole("button", { name: "Back to #ideas" }).click();
    await erin.reload();
    await forum(erin).click();
    await erin.waitForTimeout(3_000);
    await both();
    await erin.evaluate(
      () =>
        new Promise<void>((done, fail) => {
          const asked = indexedDB.open("moose-history");
          asked.onerror = () => fail(asked.error);
          asked.onsuccess = () => {
            const tx = asked.result.transaction(["messages", "meta"], "readwrite");
            tx.objectStore("messages").clear();
            // What a forum is listed by goes with them.
            const meta = tx.objectStore("meta");
            const keys = meta.getAllKeys();
            keys.onsuccess = () => keys.result.filter((k) => Array.isArray(k) && ["forum", "of", "on", "active"].includes(String(k[0]))).forEach((k) => meta.delete(k));
            tx.oncomplete = () => (asked.result.close(), done());
          };
        }),
    );
    await erin.reload();
    await forum(erin).click();
    // How many there are isn't known before the thread is here.
    await expect(posts(erin).getByRole("listitem")).toHaveText([/Ice cream.*(\d\+ replies|Has replies)/, /Meet in the park.*(1\+? repl|Has replies)/], { timeout: 60_000 });
    await posts(erin).getByRole("button", { name: /Ice cream/ }).click();
    // The whole thread comes as it is read back, not only its newest page.
    await expect(async () => {
      await erin.locator(".messages").evaluate((el) => (el.scrollTop = 0));
      await expect(erin.getByText("kind 1", { exact: true })).toBeInViewport({ timeout: 500 });
    }).toPass({ timeout: 30_000 });
    await erin.getByRole("button", { name: "Back to #ideas" }).click();
    await expect(posts(erin).getByRole("button", { name: /Ice cream.*105 replies/ })).toBeVisible();
    await owner.getByRole("button", { name: "Back to #ideas" }).click();

    // Nor do more posts than a page holds.
    for (let i = 1; i <= 52; i++) {
      await owner.getByRole("textbox", { name: "Post title" }).fill(`Idea ${i}.`);
      await owner.getByRole("textbox", { name: "New post" }).fill("another");
      await owner.getByRole("textbox", { name: "New post" }).press("Enter");
      await expect(posts(owner).getByRole("button", { name: new RegExp(`Idea ${i}\\.`) })).toBeVisible({ timeout: 30_000 });
    }
    await expect(posts(erin).getByRole("button", { name: /Idea 52\./ })).toBeVisible({ timeout: 60_000 });
    await erin.reload();
    await forum(erin).click();
    await expect(posts(erin).getByRole("button", { name: /Idea 52\./ })).toBeVisible({ timeout: 30_000 });
    await expect(async () => {
      await erin.locator(".messages").evaluate((el) => (el.scrollTop = el.scrollHeight));
      await expect(posts(erin).getByRole("button", { name: /Meet in the park/ })).toBeInViewport({ timeout: 500 });
    }).toPass({ timeout: 20_000 });
    for (const page of [owner, erin]) {
      await page.getByRole("button", { name: "general", exact: true }).click();
    }
  });

  test("the owner arranges channels and roles, makes a channel private and removes a member, all from the app", async () => {
    // A category with a channel in it.
    await owner.getByRole("button", { name: "Create category" }).click();
    await owner.getByLabel("Category name").fill("Projects");
    await owner.getByRole("button", { name: "Create category" }).last().click();
    await owner.getByRole("button", { name: "Create channel in Projects" }).click();
    await owner.getByLabel("Channel name").fill("Road Map");
    await owner.getByRole("button", { name: "Create channel" }).last().click();
    const nav = owner.getByRole("navigation", { name: "Channels" });
    await expect(nav.getByRole("heading", { name: "Projects" })).toBeVisible({ timeout: 30_000 });
    await expect(nav.getByRole("button", { name: "road-map", exact: true })).toBeVisible({ timeout: 30_000 });
    await expect(erin.getByRole("button", { name: "road-map", exact: true })).toBeVisible({ timeout: 30_000 });

    // A channel made outside the category is moved into it, and the voice
    // channel is renamed.
    await owner.getByRole("button", { name: "Create channel", exact: true }).click();
    await owner.getByLabel("Channel name").fill("chess");
    await owner.getByRole("button", { name: "Create channel" }).last().click();
    await owner.getByRole("button", { name: "Edit #chess" }).click();
    await owner.getByRole("combobox", { name: "Category" }).selectOption({ label: "Projects" });
    await owner.getByRole("button", { name: "Save" }).click();
    await screen(owner, "4c-channel");
    await owner.getByRole("button", { name: "Close" }).click();
    const projects = (page: Page) =>
      page.getByRole("navigation", { name: "Channels" }).locator("section", { has: page.getByRole("heading", { name: "Projects" }) });
    await expect(projects(erin).getByRole("button", { name: "chess", exact: true })).toBeVisible({ timeout: 30_000 });
    await owner.getByRole("button", { name: "Edit General" }).click();
    await owner.getByLabel("Channel name").fill("Lounge");
    await owner.getByRole("button", { name: "Save" }).click();
    await owner.getByRole("button", { name: "Close" }).click();
    await expect(erin.getByRole("button", { name: "Join Lounge", exact: true })).toBeVisible({ timeout: 30_000 });

    // An invite that lapses after a day and admits one person.
    await owner.getByRole("button", { name: "Invite people" }).click();
    await owner.getByRole("button", { name: "Options" }).click();
    await owner.getByLabel("Expires after").selectOption({ label: "1 day" });
    await owner.getByLabel("Can be used").selectOption({ label: "1 use" });
    await owner.getByRole("button", { name: "Create link" }).click();
    await expect(owner.getByLabel("Invite link", { exact: true })).toHaveValue(new RegExp(`^${ORIGIN}/invite#`));
    await owner.getByRole("button", { name: "Close" }).click();

    // A moderator's deletion reaches everyone.
    await send(erin, "delete me");
    await expect(log(owner).getByText("delete me")).toBeVisible({ timeout: 30_000 });
    await act(log(owner).locator(".message", { hasText: "delete me" }), "Delete message");
    await agree(owner);
    await expect(log(erin).getByText("delete me")).toHaveCount(0, { timeout: 30_000 });
    await expect(log(erin).getByText("hello from Erin")).toBeVisible();

    // A role that may kick, given to Erin.
    await owner.getByRole("button", { name: "Community settings" }).click();
    await owner.getByRole("button", { name: "Roles", exact: true }).click();
    await owner.getByRole("button", { name: "New role…" }).click();
    await owner.getByLabel("New role name").fill("Moderator");
    await owner.getByRole("button", { name: "Create", exact: true }).click();
    await owner.getByRole("button", { name: "Moderator" }).click();
    await owner.getByRole("checkbox", { name: "Remove members" }).check();
    await screen(owner, "5-roles");
    await owner.getByRole("button", { name: "Close" }).click();
    const members = owner.getByRole("complementary", { name: "Members" });
    await expect(members.getByRole("heading", { name: /^Online/ })).toBeVisible();
    // Two members go by Erin; the first has the address erin@localhost.
    await members.locator('button[title="erin@localhost"]').click();
    await owner.getByRole("checkbox", { name: "Moderator" }).check();
    await screen(owner, "6a-member");
    await owner.getByRole("button", { name: "Close" }).click();

    // Private: Erin loses the channel, then gets it back through her role.
    await owner.getByRole("button", { name: "Edit #road-map" }).click();
    await owner.getByRole("button", { name: "Permissions", exact: true }).click();
    await owner.getByRole("checkbox", { name: /Private channel/ }).check();
    await expect(erin.getByRole("button", { name: "road-map", exact: true })).toHaveCount(0, { timeout: 30_000 });
    await owner.getByLabel("Add a role or member").selectOption({ label: "Moderator" });
    await owner.getByRole("button", { name: "Add", exact: true }).click();
    await screen(owner, "6-channel-permissions");
    await owner.getByRole("button", { name: "Close" }).click();
    await expect(erin.getByRole("button", { name: "road-map", exact: true })).toBeVisible({ timeout: 30_000 });
    // The member list shows who can see the channel open.
    await nav.getByRole("button", { name: "road-map", exact: true }).click();
    await expect(members.locator("button.member")).toHaveCount(2);
    await nav.getByRole("button", { name: "general", exact: true }).click();
    await expect(members.locator("button.member")).toHaveCount(3);
    // A role's own deny hides the channel from its members, and the list
    // leaves them out.
    await owner.getByRole("button", { name: "Edit #chess" }).click();
    await owner.getByRole("button", { name: "Permissions", exact: true }).click();
    await owner.getByLabel("Add a role or member").selectOption({ label: "Moderator" });
    await owner.getByRole("button", { name: "Add", exact: true }).click();
    await owner.getByRole("button", { name: "Permissions of Moderator" }).click();
    await owner.getByRole("radiogroup", { name: "View channels for Moderator" }).getByText("Deny").click();
    await owner.getByRole("button", { name: "Close" }).click();
    await expect(erin.getByRole("button", { name: "chess", exact: true })).toHaveCount(0, { timeout: 30_000 });
    await nav.getByRole("button", { name: "chess", exact: true }).click();
    await expect(members.locator("button.member")).toHaveCount(2);
    await nav.getByRole("button", { name: "general", exact: true }).click();

    // Erin may kick now, but not the owner.
    await erin.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /Ada/ }).click();
    await expect(erin.getByRole("button", { name: "Remove…" })).toHaveCount(0);
    await erin.getByRole("button", { name: "Close" }).click();

    // The owner removes the second Erin.
    await members.locator('button[title^="erin"]:not([title="erin@localhost"])').click();
    await owner.getByRole("button", { name: "Remove…" }).click();
    await owner.getByRole("dialog", { name: /^Remove or ban/ }).getByRole("button", { name: "Remove", exact: true }).click();
    await expect(members.locator("button.member")).toHaveCount(2, { timeout: 30_000 });
    await expect(sam.getByRole("heading", { name: "You're no longer in Book club" })).toBeVisible({ timeout: 30_000 });

    // Each change is in the audit log, by whom it was made.
    await owner.getByRole("button", { name: "Community settings" }).click();
    await owner.getByRole("button", { name: "Audit log", exact: true }).click();
    const audit = owner.getByRole("list", { name: "Audit log" });
    await expect(audit).toContainText("Ada made the category ");
    await expect(audit).toContainText("Ada made the role ");
    await expect(audit).toContainText("Ada gave Erin the role ");
    await expect(audit).toContainText(/Ada in #.+, for .+: (allowed|denied)/);
    await expect(audit).toContainText("Ada removed Erin");
    await expect(audit).toContainText("Ada deleted a message");
    await screen(owner, "7-audit");
    await owner.getByRole("button", { name: "Close" }).click();
  });

  test("the owner hands the community to a member once they accept, by keyboard and on a phone, and gets it back the same way", async () => {
    const card = async (page: Page, name: string) => {
      await page.getByRole("complementary", { name: "Members" }).getByRole("button", { name }).first().click();
      return page.getByRole("dialog").getByRole("region", { name: "Ownership" });
    };
    // Offered with the keyboard alone, by the recovery key Ada saved.
    const ownership = await card(owner, "Erin");
    await ownership.getByRole("button", { name: "Hand over…" }).focus();
    await owner.keyboard.press("Enter");
    const asked = owner.getByRole("dialog", { name: "Hand over Book club to Erin?" });
    await expect(asked).toContainText("only Erin can give it back to you");
    const typed = asked.getByLabel("Your recovery key");
    await typed.focus();
    await owner.keyboard.type("not my recovery key");
    await owner.keyboard.press("Enter");
    await expect(asked.getByRole("alert")).toHaveText("That isn't your recovery key.");
    await typed.fill(ownerRecovery);
    await owner.keyboard.press("Enter");
    await expect(ownership).toContainText("Offered to them");
    const become = erin.getByRole("button", { name: "Become the owner…" });
    await expect(become).toBeVisible({ timeout: 30_000 });
    // Taken back, then made again.
    await ownership.getByRole("button", { name: "Take back" }).click();
    await expect(become).toHaveCount(0, { timeout: 30_000 });
    await ownership.getByRole("button", { name: "Hand over…" }).click();
    await typed.fill(ownerRecovery);
    await asked.getByRole("button", { name: "Hand over", exact: true }).click();
    await expect(ownership).toContainText("Offered to them");
    await owner.getByRole("button", { name: "Close" }).click();

    // Accepted on a phone's screen.
    const wide = erin.viewportSize()!;
    await erin.setViewportSize({ width: 360, height: 740 });
    const channels = erin.getByRole("button", { name: "Channels", exact: true });
    if (await channels.isVisible()) await channels.click();
    await become.click();
    const taken = erin.getByRole("alertdialog", { name: "Take over Book club from Ada?" });
    await expect(taken).toBeVisible();
    expect(await erin.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    await screen(erin, "8-take-over-phone");
    await agree(erin);
    await expect(become).toHaveCount(0);
    await erin.setViewportSize(wide);
    const members = owner.getByRole("complementary", { name: "Members" });
    await expect(members.getByRole("button", { name: /Erin.*owner/ })).toBeVisible({ timeout: 30_000 });
    await expect(members.getByRole("button", { name: /Ada.*owner/ })).toHaveCount(0);

    // Ada may leave now, and Erin may not.
    const leaving = async (page: Page, may: boolean) => {
      await page.getByRole("button", { name: "Community settings" }).click();
      await expect(page.getByRole("button", { name: "Leave Book club" })).toHaveCount(may ? 1 : 0);
      await page.getByRole("button", { name: "Close" }).click();
    };
    await leaving(owner, true);
    await leaving(erin, false);
    // Neither has the other's texts held back meanwhile.
    await send(erin, "written as the owner");
    await expect(log(owner).getByText("written as the owner")).toBeVisible({ timeout: 30_000 });

    // Erin hasn't saved her recovery key, so her browser still holds it.
    const erins = await card(erin, "Ada");
    await erins.getByRole("button", { name: "Hand over…" }).click();
    const back = erin.getByRole("dialog", { name: "Hand over Book club to Ada?" });
    await expect(back).toContainText("This device still has your recovery key");
    await back.getByRole("button", { name: "Hand over", exact: true }).click();
    await expect(erins).toContainText("Offered to them");
    await erin.getByRole("button", { name: "Close" }).click();
    await owner.getByRole("button", { name: "Become the owner…" }).click({ timeout: 30_000 });
    await agree(owner);
    await expect(members.getByRole("button", { name: /Ada.*owner/ })).toBeVisible({ timeout: 30_000 });
    await owner.getByRole("button", { name: "Community settings" }).click();
    await owner.getByRole("button", { name: "Audit log", exact: true }).click();
    const audit = owner.getByRole("list", { name: "Audit log" });
    await expect(audit).toContainText("Ada offered to hand the community over to Erin");
    await expect(audit).toContainText("Erin became the owner in place of Ada");
    await owner.getByRole("button", { name: "Close" }).click();
  });

  test("a third member joins a community whose channels share encryption groups, and every channel they may read opens", async ({
    browser,
  }) => {
    // #general and the private #road-map have the same readers (Ada and
    // Erin, a moderator), so they share one group; #chess, which
    // moderators may not view, is Ada's alone. Cy joins: #general's group
    // adds him once, and #chess, now Ada's and his, moves to a group of
    // their own. #road-map stays hidden from him.
    const cy = (await person(browser)).page;
    await cy.goto(invite);
    await cy.getByLabel("What should people call you?").fill("Cy");
    await cy.getByRole("button", { name: "Use a passkey instead" }).click();
    await cy.getByRole("button", { name: "Join Book club" }).click();
    await expect(log(cy).getByText("welcome, Erin")).toBeVisible({ timeout: 30_000 });
    const nav = cy.getByRole("navigation", { name: "Channels" });
    await expect(nav.getByRole("button", { name: "chess", exact: true })).toBeVisible();
    await expect(nav.getByRole("button", { name: "road-map", exact: true })).toHaveCount(0);

    await send(owner, "hello Cy");
    await expect(log(cy).getByText("hello Cy")).toBeVisible({ timeout: 30_000 });
    await expect(log(erin).getByText("hello Cy")).toBeVisible({ timeout: 30_000 });
    await send(cy, "hi all");
    await expect(log(owner).getByText("hi all")).toBeVisible({ timeout: 30_000 });
    await expect(log(erin).getByText("hi all")).toBeVisible({ timeout: 30_000 });

    const chess = (page: Page) => page.getByRole("log", { name: "Messages in chess" });
    const ownerNav = owner.getByRole("navigation", { name: "Channels" });
    await ownerNav.getByRole("button", { name: "chess", exact: true }).click();
    await owner.getByRole("textbox", { name: "Message #chess" }).fill("your move, Cy");
    await owner.getByRole("textbox", { name: "Message #chess" }).press("Enter");
    await nav.getByRole("button", { name: "chess", exact: true }).click();
    await expect(chess(cy).getByText("your move, Cy")).toBeVisible({ timeout: 30_000 });
    await cy.getByRole("textbox", { name: "Message #chess" }).fill("e4");
    await cy.getByRole("textbox", { name: "Message #chess" }).press("Enter");
    await expect(chess(owner).getByText("e4")).toBeVisible({ timeout: 30_000 });
    await expect(cy.locator(".message.pending")).toHaveCount(0);
    await ownerNav.getByRole("button", { name: "general", exact: true }).click();

    // Cy leaves again, so the community is as the later tests expect.
    await cy.getByRole("button", { name: "Community settings" }).click();
    await cy.getByRole("button", { name: "Leave Book club" }).click();
    await agree(cy);
    await expect(
      owner.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /Cy/ }),
    ).toHaveCount(0, { timeout: 30_000 });
    await cy.context().close();
  });

  test("a mention is picked as it is typed and highlighted for its member, and what arrived offline is counted until read", async () => {
    // Ada names Erin from the list "@" opens.
    const box = owner.getByRole("textbox", { name: "Message #general" });
    await box.fill("");
    await box.pressSequentially("thanks @er");
    const picker = owner.getByRole("listbox", { name: "Mention someone" });
    await expect(picker.getByRole("option", { name: /@Erin/ })).toBeVisible();
    await screen(owner, "8-mention");
    await box.press("Enter");
    await expect(box).toHaveValue("thanks @Erin ");
    await box.pressSequentially("for the notes");
    await box.press("Enter");
    const line = log(erin).locator(".message", { hasText: "for the notes" });
    await expect(line.locator(".mention")).toHaveText("@Erin", { timeout: 30_000 });
    await expect(line).toHaveClass(/\bmentioned\b/);
    await expect(log(owner).locator(".message", { hasText: "for the notes" })).not.toHaveClass(/\bmentioned\b/);
    // Editing it shows the name, not its token, and keeps the mention.
    await box.press("ArrowUp");
    const editing = owner.getByRole("textbox", { name: "Edit your message" });
    await expect(editing).toHaveValue("thanks @Erin for the notes");
    await editing.fill("thanks @Erin for all the notes");
    await editing.press("Enter");
    const edited = log(erin).locator(".message", { hasText: "for all the notes" });
    await expect(edited.locator(".mention")).toHaveText("@Erin", { timeout: 30_000 });

    // While Erin's device hears nothing, Ada writes in #road-map, once
    // naming her: when it hears again, the channel is unread with one
    // mention, and the server in the rail says so.
    await gatewayOf(erin).evaluate(() => {
      (globalThis as unknown as { __gateway: { cut: boolean } }).__gateway.cut = true;
    });
    const ownerNav = owner.getByRole("navigation", { name: "Channels" });
    await ownerNav.getByRole("button", { name: "road-map", exact: true }).click();
    const roadMap = owner.getByRole("textbox", { name: "Message #road-map" });
    await roadMap.fill("plan is up");
    await roadMap.press("Enter");
    await roadMap.pressSequentially("@er");
    await roadMap.press("Enter");
    await roadMap.pressSequentially("please check it");
    await roadMap.press("Enter");
    await expect(owner.locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });
    await gatewayOf(erin).evaluate(() => {
      (globalThis as unknown as { __gateway: { release(): void } }).__gateway.release();
    });
    const nav = erin.getByRole("navigation", { name: "Channels" });
    const unread = nav.getByRole("button", { name: /^road-map\W+1 mention, unread$/ });
    await expect(unread).toBeVisible({ timeout: 60_000 });
    await expect(unread.locator(".count")).toHaveText("1");
    await expect(erin.getByRole("navigation", { name: "Servers" }).getByRole("img", { name: /^Book club, 1 mention/ })).toBeVisible();
    await screen(erin, "8a-unread");

    // Opening it reads it, and the count stays gone after a reload.
    await unread.click();
    await expect(erin.getByRole("log", { name: "Messages in road-map" }).getByText("please check it")).toBeVisible();
    await expect(nav.getByRole("button", { name: "road-map", exact: true })).toBeVisible();
    await nav.getByRole("button", { name: "general", exact: true }).click();
    await expect(nav.getByRole("button", { name: "road-map", exact: true })).toBeVisible();
    await expect(log(erin).getByText("for all the notes")).toBeVisible();
    // The device writes down where she is in a moment; nothing shows when.
    await erin.waitForTimeout(500);
    await erin.reload();
    await expect(log(erin).getByText("for all the notes")).toBeVisible({ timeout: 30_000 });
    await expect(nav.getByRole("button", { name: "road-map", exact: true })).toBeVisible();
    // Unread counts are in the navigation; a pin count shows in the header.
    await expect(erin.locator("nav .count")).toHaveCount(0);
    await ownerNav.getByRole("button", { name: "general", exact: true }).click();
  });

  test("a message the app was closed on before its server had it goes out when it opens again, once", async () => {
    const box = erin.getByRole("textbox", { name: "Message #general" });
    await box.fill("sent as the lid closed");
    await gatewayOf(erin).evaluate(() => {
      (globalThis as unknown as { __gateway: { cut: boolean } }).__gateway.cut = true;
    });
    const saved = () =>
      erin.evaluate(async () => {
        const db = await new Promise<IDBDatabase>((done) => {
          const opening = indexedDB.open("moose");
          opening.onsuccess = () => done(opening.result);
        });
        const store = db.transaction(db.objectStoreNames[0]!).objectStore(db.objectStoreNames[0]!);
        const read = <T>(reading: IDBRequest<T>) => new Promise<T>((done) => (reading.onsuccess = () => done(reading.result)));
        const [keys, all] = await Promise.all([read(store.getAllKeys()), read(store.getAll())]);
        db.close();
        const iv = (all[keys.indexOf("account")] as { iv: Uint8Array }).iv;
        return { mark: iv.join(), beside: keys.some((k) => String(k).endsWith("-queued")) };
      });
    // Once what came before is saved, nothing but the message is left to
    // save: it stays beside the saved state for a moment.
    let last = "";
    await expect
      .poll(
        async () => {
          const before = last;
          last = (await saved()).mark;
          return last === before;
        },
        { intervals: [2_000], timeout: 30_000 },
      )
      .toBe(true);
    await box.press("Enter");
    await expect.poll(async () => (await saved()).beside, { intervals: [10], timeout: 10_000 }).toBe(true);
    await erin.reload();
    for (const page of [owner, erin]) {
      await expect(log(page).locator(".message:not(.pending)", { hasText: "sent as the lid closed" })).toHaveCount(1, { timeout: 30_000 });
    }
  });

  test("a mention notifies while the page isn't looked at, and nothing else does; push says why it is off", async () => {
    // The browser's Notification, recorded, with permission given.
    await erin.evaluate(() => {
      const shown: { title: string; body?: string; tag?: string }[] = [];
      (globalThis as { shownNotifications?: typeof shown }).shownNotifications = shown;
      class Recorded {
        static permission = "granted";
        static requestPermission = () => Promise.resolve("granted");
        onclick: (() => void) | null = null;
        constructor(title: string, options?: { body?: string; tag?: string }) {
          shown.push({ title, body: options?.body, tag: options?.tag });
        }
        close() {}
      }
      (globalThis as { Notification: unknown }).Notification = Recorded;
    });
    const shown = () => erin.evaluate(() => (globalThis as { shownNotifications?: unknown[] }).shownNotifications);
    await settingsOf(erin, "Notifications");
    const settings = erin.getByRole("dialog", { name: "Settings" });
    await settings.getByRole("checkbox", { name: /Show notifications/ }).check();
    // The tests run without the app's service worker: no pushes, and the
    // settings say so.
    await expect(settings.getByText("can't receive pushes, so notifications show only while it is open")).toBeVisible();
    await expect(settings.getByRole("combobox")).toHaveValue("mentions");
    await screen(erin, "9-notifications");
    await settings.getByRole("button", { name: "Close" }).click();

    const box = owner.getByRole("textbox", { name: "Message #general" });
    const mention = async (text: string) => {
      await box.pressSequentially("@er");
      await box.press("Enter");
      await box.pressSequentially(text);
      await box.press("Enter");
    };
    // Looked at: a mention in the channel shown notifies nothing.
    await mention("seen as it arrives");
    await expect(log(erin).getByText("seen as it arrives")).toBeVisible({ timeout: 30_000 });
    // Not looked at: a plain message notifies nothing, a mention does.
    await erin.evaluate(() => {
      document.hasFocus = () => false;
      window.dispatchEvent(new Event("blur"));
    });
    await send(owner, "plain while away");
    // Its text shows as it reads, a spoiler still hidden.
    await mention("are you ||there||?");
    await expect.poll(shown, { timeout: 30_000 }).toEqual([
      { title: "Ada in #general (Book club)", body: "@Erin are you (spoiler)?", tag: `localhost:${PORT}` },
    ]);
    await erin.evaluate(() => {
      document.hasFocus = () => true;
      window.dispatchEvent(new Event("focus"));
    });
  });

  test("someone with an account joins a community on another server from its invite, and leaves it", async ({ browser }) => {
    // Bea sets up a community on a second server.
    bea = (await person(browser)).page;
    await bea.goto(setupLink(`${DB}_b`, DOMAIN_B, ORIGIN_B));
    await bea.getByLabel("Community name").fill("Go club");
    await bea.getByLabel("What should people call you?").fill("Bea");
    await bea.getByLabel("Choose a password").fill("correct horse battery");
    await bea.getByRole("button", { name: "Create community" }).click();
    await expect(bea.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    await bea.getByRole("button", { name: "Invite people" }).click();
    goInvite = await bea.getByLabel("Community invite link").inputValue();
    expect(goInvite).toMatch(new RegExp(`^${ORIGIN_B}/invite#`));
    await bea.getByRole("button", { name: "Close" }).click();
    await expect(log(bea).getByText("Say hello!")).toBeVisible({ timeout: 30_000 });
    await send(bea, "first stone");
    await expect(log(bea).getByText("first stone")).toBeVisible();

    // Ada opens it in a browser without her keys for that server: she
    // gives her address and lands in her own app. Her server would answer
    // at its domain alone; here it has a port.
    await owner.route(
      (url) => url.host === "localhost",
      (route) => {
        const to = route.request().url().replace("http://localhost", ORIGIN);
        return route.request().isNavigationRequest() ? sendOn(route, to) : route.continue({ url: to });
      },
    );
    await owner.goto(goInvite);
    await expect(owner.getByRole("heading", { name: "Go club" })).toBeVisible();
    await owner.getByRole("button", { name: "Already have a Moose account?" }).click();
    // An e-mail address leads nowhere, and says why.
    await owner.getByLabel("Your Moose address").fill("ada@mail.localhost.invalid");
    await owner.getByRole("button", { name: "Continue" }).click();
    await expect(owner.getByRole("alert")).toContainText("No Moose server answers at mail.localhost.invalid. Your e-mail address doesn't work here.");
    await expect(owner.getByRole("button", { name: "Go on anyway" })).toBeVisible();
    await owner.getByLabel("Your Moose address").fill("ada@localhost");
    await owner.getByRole("button", { name: "Continue" }).click();
    const join = owner.getByRole("dialog", { name: "Join Go club" });
    await expect(join).toContainText("has 1 member");
    await screen(owner, "8-join");
    expect(new URL(owner.url()).hash).toBe("");
    expect(new URL(owner.url()).pathname).toBe("/");
    await join.getByRole("button", { name: "Join Go club" }).click();
    await expect(join).toHaveCount(0, { timeout: 30_000 });
    await expect(owner.getByRole("heading", { name: "Go club" })).toBeVisible();

    const rail = owner.getByRole("navigation", { name: "Servers" });
    await expect(rail.locator("button:not(.home, .own)")).toHaveText(["BC", "GC", ""]);
    await expect(log(owner).getByText("first stone")).toBeVisible({ timeout: 30_000 });
    await send(owner, "hello from another server");
    await expect(log(bea).getByText("hello from another server")).toBeVisible({ timeout: 30_000 });
    await expect(bea.getByRole("complementary", { name: "Members" }).locator('button[title="ada@localhost"]')).toBeVisible();
    // Ada joined under a member key: Bea's server holds its document, which
    // names no one, and never Ada's own; Bea learned who it is from the
    // profile Ada's message carried, sealed.
    const goIdentities = (where: string) =>
      execFileSync("psql", [databaseUrl(`${DB}_b`), "-tAc", `SELECT count(*) FROM identities WHERE ${where}`]).toString().trim();
    expect(goIdentities("address = 'ada@localhost'")).toBe("0");
    expect(goIdentities("address LIKE 'm-%@member.invalid'")).toBe("1");
    await screen(owner, "9-two-servers");

    // News on the server not shown marks it in the rail.
    await send(erin, "news in the book club");
    const unread = rail.getByRole("button", { name: "Book club, new messages" });
    await expect(unread).toBeVisible({ timeout: 30_000 });
    await unread.click();
    await expect(log(owner).getByText("news in the book club")).toBeVisible();
    await expect(rail.getByRole("button", { name: "Book club", exact: true })).toBeVisible();

    // Both servers come back after a reload, and the list is saved, sealed,
    // with the account.
    await owner.reload();
    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await rail.getByRole("button", { name: "Go club" }).click();
    await expect(log(owner).getByText("hello from another server")).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => serverListVersion("ada")).toBe(2);

    // A notification for Go club, clicked while Ada's app was closed, opens
    // Go club rather than the community at her home, however long the app
    // takes to show its first screen (as on a locked device, until it is
    // unlocked).
    let engineMayLoad = () => {};
    const held = new Promise<void>((go) => (engineMayLoad = go));
    await owner.context().route(ENGINE_WORKER, async (route) => {
      await held;
      await route.continue();
    });
    const tab = await owner.context().newPage();
    await tab.clock.install();
    await tab.goto(`${ORIGIN}/?open=${encodeURIComponent(`${DOMAIN_B}:${PORT_B}`)}&c=0`);
    await tab.clock.fastForward(20_000);
    engineMayLoad();
    await expect(tab.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    await owner.context().unroute(ENGINE_WORKER);
    await tab.close();

    // Leaving takes Go club off the list, here and in the saved copy, and
    // the messages this browser kept of it go.
    const goClub = `${DOMAIN_B}:${PORT_B}`;
    expect(await keptMessages(owner, goClub)).toBeGreaterThan(0);
    await owner.getByRole("button", { name: "Community settings" }).click();
    await owner.getByRole("button", { name: "Leave Go club" }).click();
    await agree(owner);
    await expect(rail.locator("button:not(.home, .own)")).toHaveText(["BC", ""], { timeout: 30_000 });
    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible();
    await expect(bea.getByRole("complementary", { name: "Members" }).locator('button[title="ada@localhost"]')).toHaveCount(0, {
      timeout: 30_000,
    });
    await expect.poll(() => serverListVersion("ada")).toBe(3);
    await expect.poll(() => keptMessages(owner, goClub)).toBe(0);
    expect(await keptMessages(owner)).toBeGreaterThan(0);
    await owner.reload();
    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(rail.locator("button:not(.home, .own)")).toHaveText(["BC", ""]);

    // Her sign-in ends for good; the list then can't be saved, and the app
    // says so instead of failing quietly.
    sql(`UPDATE account_sessions SET expires_at = now() - interval '1 day', proved_device = NULL WHERE name = 'ada'`);
    await owner.reload();
    await expect(owner.getByRole("region", { name: "You're signed out" })).toContainText("You're signed out on this device", {
      timeout: 30_000,
    });
  });

  test("an invite to a server that can't be reached says so and adds nothing", async () => {
    const rail = owner.getByRole("navigation", { name: "Servers" });
    await rail.getByRole("button", { name: "Add a server" }).click();
    const dialog = owner.getByRole("dialog", { name: "Add a server" });
    await dialog.getByLabel("Invite link").fill("not a link");
    await dialog.getByRole("button", { name: "Continue" }).click();
    await expect(dialog.getByRole("alert")).toContainText("That isn't an invite link");
    await dialog.getByLabel("Invite link").fill(`http://c.localhost:${PORT_B + 1}/invite#abc`);
    await dialog.getByRole("button", { name: "Continue" }).click();
    const join = owner.getByRole("dialog", { name: "Join a server" });
    await expect(join.getByRole("alert")).toContainText("c.localhost can't be reached");
    // It can be asked again, and joined only once it has answered.
    await expect(join.getByRole("button", { name: "Join" })).toHaveCount(0);
    await join.getByRole("button", { name: "Try again" }).click();
    await expect(join.getByRole("alert")).toContainText("c.localhost can't be reached");
    await join.getByRole("button", { name: "Cancel" }).click();
    await expect(rail.locator("button:not(.home, .own)")).toHaveText(["BC", ""]);
  });

  test("an invite whose community the server doesn't serve joins nothing", async () => {
    // The same server and code, naming another community's root.
    const forged = goInvite.replace(/(#[\w-]+\.)[\w-]+/, `$1${"A".repeat(43)}`);
    expect(forged).not.toBe(goInvite);
    const rail = owner.getByRole("navigation", { name: "Servers" });
    await rail.getByRole("button", { name: "Add a server" }).click();
    await owner.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(forged);
    await owner.getByRole("button", { name: "Continue" }).click();
    const join = owner.getByRole("dialog", { name: "Join Go club" });
    // Signed out, the account can't save a key to take part there under.
    await join.getByRole("button", { name: "Join Go club" }).click();
    await expect(join.getByRole("alert")).toContainText("You're signed out on this device. Sign in again, then join this community.");
    sql(`UPDATE account_sessions SET expires_at = now() + interval '30 days' WHERE name = 'ada'`);
    await owner.reload();
    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(owner.getByRole("region", { name: "You're signed out" })).toHaveCount(0);
    await rail.getByRole("button", { name: "Add a server" }).click();
    await owner.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(forged);
    await owner.getByRole("button", { name: "Continue" }).click();
    await join.getByRole("button", { name: "Join Go club" }).click();
    await expect(join.getByRole("alert")).toContainText("isn't serving the community your invite is for", { timeout: 30_000 });
    await join.getByRole("button", { name: "Cancel" }).click();
    await expect(rail.locator("button:not(.home, .own)")).toHaveText(["BC", ""]);
  });

  for (const [what, root] of [
    ["cut short", "abc"],
    // 43 characters, but the last one sets bits past the root's 32 bytes.
    ["with a mangled root", `${"A".repeat(42)}B`],
  ]) test(`an invite link ${what} says so, and the app still starts`, async () => {
    const cut = goInvite.replace(/(#[\w-]+\.).+$/, `$1${root}`);
    const rail = owner.getByRole("navigation", { name: "Servers" });
    await rail.getByRole("button", { name: "Add a server" }).click();
    await owner.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(cut);
    await owner.getByRole("button", { name: "Continue" }).click();
    const join = owner.getByRole("dialog", { name: "Join a server" });
    await expect(join.getByRole("alert")).toContainText("That invite link is incomplete");
    await expect(join.getByRole("button", { name: "Join" })).toBeDisabled();
    await join.getByRole("button", { name: "Cancel" }).click();
    await dialogGone(owner);
    await owner.reload();
    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(rail.locator("button:not(.home, .own)")).toHaveText(["BC", ""]);
  });

  test("a server that turns sign-ins away for their rate is tried again, and nothing is kept once cancelled", async () => {
    await cuttable(owner);
    await owner.reload();
    await expect(owner.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    const rail = owner.getByRole("navigation", { name: "Servers" });
    await rail.getByRole("button", { name: "Add a server" }).click();
    await owner.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(goInvite);
    await owner.getByRole("button", { name: "Continue" }).click();
    const join = owner.getByRole("dialog", { name: "Join Go club" });
    await expect(join).toContainText("has 1 member");
    await whileSignInsAreRefused(owner, PORT_B, async () => {
      await join.getByRole("button", { name: "Join Go club" }).click();
      await expect(join.getByRole("status")).toContainText("Many people are joining from your network. Trying again…", {
        timeout: 30_000,
      });
    });
    await join.getByRole("button", { name: "Cancel" }).click();
    await expect(rail.locator("button:not(.home, .own)")).toHaveText(["BC", ""]);
  });

  test("an account signs in on another device by password or passkey, and finds its servers, friends and history there", async ({
    browser,
  }) => {
    // Bea is friends with Erin, whose server hosts a group of theirs.
    await atItsDomain(erin.context(), ORIGIN_B);
    await atItsDomain(bea.context(), ORIGIN);
    await befriend(erin, bea, `bea@${DOMAIN_B}`, { asker: "Erin", other: "Bea" });
    await erin.getByRole("textbox", { name: "Message Bea" }).fill("hi Bea, it's Erin");
    await erin.getByRole("textbox", { name: "Message Bea" }).press("Enter");
    await expect(bea.getByRole("log", { name: "Messages in Erin" }).getByText("hi Bea, it's Erin")).toBeVisible({ timeout: 30_000 });
    await erin.getByRole("button", { name: "Start a group" }).click();
    const group = erin.getByRole("dialog", { name: "Start a group" });
    await group.getByLabel("Group name").fill("Weekend plans");
    await group.getByLabel("Bea").check();
    await group.getByRole("button", { name: "Start group" }).click();
    await expect(group).toHaveCount(0, { timeout: 30_000 });
    await erin.getByRole("textbox", { name: "Message Weekend plans" }).fill("Saturday?");
    await erin.getByRole("textbox", { name: "Message Weekend plans" }).press("Enter");
    await chatsOn(bea).getByRole("button", { name: /^Weekend plans/ }).click({ timeout: 60_000 });
    await expect(bea.getByRole("log", { name: "Messages in Weekend plans" }).getByText("Saturday?")).toBeVisible({ timeout: 30_000 });

    // Bea, whose home is the second server, opens it on two new browsers
    // at once.
    const code = await keptCode(bea);
    const { context: laptop, page: bea2 } = await browserOfBea(browser);
    const { context: tablet, page: bea3 } = await browserOfBea(browser);
    await bea2.getByRole("textbox", { name: "Password" }).fill("wrong horse battery");
    await signInCode(bea2, code);
    await bea2.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(bea2.getByRole("alert")).toContainText("That name and password don't match an account here.");
    await screen(bea2, "12a-sign-in");

    const homeVersion = () =>
      execFileSync("psql", [
        databaseUrl(`${DB}_b`),
        "-tAc",
        "SELECT i.version FROM identities i JOIN home_accounts a ON a.identity_key = i.identity_key WHERE a.name = 'bea'",
      ])
        .toString()
        .trim();
    const identityPut = (url: URL) => url.pathname === "/v1/account/identity";

    // The tablet reads the home's document, then stores its own only after
    // the laptop has: the home turns it away, and the tablet adds itself
    // to the laptop's document at the next version.
    let release!: () => void;
    const released = new Promise<void>((done) => (release = done));
    let tabletWaits!: () => void;
    const tabletWaiting = new Promise<void>((done) => (tabletWaits = done));
    let tabletPuts = 0;
    await tablet.route(identityPut, async (route) => {
      if (tabletPuts++ === 0) {
        tabletWaits();
        await released;
      }
      await route.continue();
    });
    await bea3.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(bea3, code);
    await bea3.getByRole("button", { name: "Sign in", exact: true }).click();
    await tabletWaiting;

    // The home stores the laptop's document, but the answer is lost: the
    // laptop says so, and signing in again lists no second new device.
    let laptopPuts = 0;
    await laptop.route(identityPut, async (route) => {
      if (laptopPuts++ > 0) return route.continue();
      const landed = await route.fetch({ url: route.request().url().replace(DOMAIN_B, "127.0.0.1") });
      expect(landed.status()).toBe(204);
      await route.abort("connectionreset");
    });
    await bea2.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(bea2, code);
    await bea2.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(bea2.getByRole("alert")).toContainText("Can't reach your server", { timeout: 30_000 });
    expect(homeVersion()).toBe("2");
    // She reloads before trying again: the browser kept the device.
    await bea2.reload();
    await bea2.getByLabel("Your name here").fill("bea");
    await bea2.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(bea2, code);
    await bea2.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(bea2.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    expect(laptopPuts).toBe(1);
    expect(homeVersion()).toBe("2");
    release();
    await expect(bea3.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    expect(tabletPuts).toBe(2);
    expect(homeVersion()).toBe("3");
    await tablet.close();

    // Her community, history and direct conversation are there.
    await expect(bea2.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    await expect(log(bea2).getByText("first stone")).toBeVisible({ timeout: 60_000 });
    const rail = bea2.getByRole("navigation", { name: "Servers" });
    await rail.getByRole("button", { name: /^Home/ }).click();
    await expect(bea2.getByRole("region", { name: "Your friends" })).toContainText("Erin", { timeout: 30_000 });
    const devices = await settingsOf(bea2, "Devices");
    await expect(devicesIn(devices)).toHaveCount(3, { timeout: 30_000 });
    await expect(devicesIn(devices).filter({ hasText: "This device" })).toHaveCount(1);
    await expect(devicesIn(devices).first()).not.toContainText("This device");
    await closeSettings(bea2);
    await bea2.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Erin/ }).click({ timeout: 30_000 });
    const chat = bea2.getByRole("log", { name: "Messages in Erin" });
    await expect(chat.getByText("hi Bea, it's Erin")).toBeVisible({ timeout: 60_000 });
    const box = bea2.getByRole("textbox", { name: "Message Erin" });
    await box.fill("Bea here, on my laptop");
    await box.press("Enter");
    await erin.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Bea(, [A-Z][a-z ]+)?, \d+ unread messages?$/ }).click({
      timeout: 60_000,
    });
    await expect(erin.getByRole("log", { name: "Messages in Bea" }).getByText("Bea here, on my laptop")).toBeVisible({
      timeout: 60_000,
    });
    await screen(bea2, "13-second-device");

    // Her first browser learns of the new devices without a reload.
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    const first = await settingsOf(bea, "Devices");
    await expect(devicesIn(first)).toHaveCount(3, { timeout: 30_000 });
    await expect(devicesIn(first).first()).toContainText("This device");
    await closeSettings(bea);
    await laptop.close();

    // Gil joins with a passkey, then opens the app where nothing of his is
    // kept yet, as a new device with a synced passkey would.
    // The page keeps its passkey authenticator, so it is reused: leaving
    // the app stops its worker, and its saved state is then deleted.
    const { context, page: gil } = await person(browser);
    await gil.goto(invite);
    await gil.getByLabel("What should people call you?").fill("Gil");
    await gil.getByRole("button", { name: "Use a passkey instead" }).click();
    await gil.getByRole("button", { name: "Join Book club" }).click();
    await saidBefore(gil, "the club starts here");
    await send(gil, "Gil on the first device");
    await expect(log(owner).getByText("Gil on the first device")).toBeVisible({ timeout: 30_000 });
    const fresh = gil;
    await fresh.goto(`${ORIGIN}/healthz`);
    await fresh.evaluate(
      () =>
        new Promise<void>((done, fail) => {
          const request = indexedDB.deleteDatabase("moose");
          request.onsuccess = () => done();
          request.onerror = () => fail(request.error);
          request.onblocked = () => fail(new Error("blocked"));
        }),
    );
    await fresh.goto(ORIGIN);
    await fresh.getByRole("button", { name: "Sign in with a passkey instead" }).click();
    await fresh.getByRole("button", { name: "Sign in with your passkey" }).click();
    await expect(fresh.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(log(fresh).getByText("Gil on the first device")).toBeVisible({ timeout: 60_000 });
    await send(fresh, "Gil on the second device");
    await expect(log(owner).getByText("Gil on the second device")).toBeVisible({ timeout: 60_000 });
    await expect(log(fresh).getByText("Gil on the second device")).toBeVisible();
    await context.close();
  });

  test("a removed device keeps nothing, is signed out everywhere, and reads nothing sent after", async ({ browser }) => {
    const code = await keptCode(bea);
    const signIn = async (page: Page) => {
      await page.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
      await signInCode(page, code);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      await expect(page.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
      await expect(log(page).getByText("first stone")).toBeVisible({ timeout: 60_000 });
    };
    // A phone that stays online, and a tablet whose connections go quiet
    // before the removal, as a device that is off would.
    const { context: phoneContext, page: phone } = await browserOfBea(browser);
    await signIn(phone);
    const { context: tabletContext, page: tablet } = await browserOfBea(browser, cuttable);
    await signIn(tablet);
    await expect.poll(() => keptMessages(phone)).toBeGreaterThan(0);
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    const devices = await settingsOf(bea, "Devices");
    await expect(devicesIn(devices)).toHaveCount(5, { timeout: 30_000 });
    const sql = (db: string, query: string) => execFileSync("psql", [databaseUrl(db), "-tAc", query]).toString().trim();
    const beaKey = sql(
      `${DB}_b`,
      "SELECT encode(i.identity_key, 'hex') FROM identities i JOIN home_accounts a USING (identity_key) WHERE a.name = 'bea'",
    );
    const version = (db: string) =>
      sql(db, `SELECT version FROM identities WHERE identity_key = decode('${beaKey}', 'hex')`);
    const before = Number(version(`${DB}_b`));
    const listed = sql(`${DB}_b`, `SELECT encode(document, 'hex') FROM identities WHERE identity_key = decode('${beaKey}', 'hex')`);

    // Bea removes the two newest devices (each listed last) from her first
    // browser.
    await gatewayOf(tablet).evaluate(() => {
      (globalThis as unknown as { __gateway: { cut: boolean } }).__gateway.cut = true;
    });
    for (let i = 0; i < 2; i++) {
      await devicesIn(devices).last().getByRole("button", { name: /^Remove/ }).click();
      await removeLater(bea);
      await expect(devicesIn(devices)).toHaveCount(4 - i, { timeout: 30_000 });
    }
    expect(Number(version(`${DB}_b`))).toBe(before + 2);
    await closeSettings(bea);

    // The phone hears of it at once: it keeps nothing and says so.
    await expect(phone.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible({
      timeout: 30_000,
    });
    expect(await kept(phone)).toEqual(["key", "signIn", "signedOut"]);
    expect(await marks(phone)).toEqual([expect.stringMatching(/^[0-9a-f]{32}$/)]);
    expect(await keptMessages(phone)).toBe(0);
    // Its mark is none of what servers have of it: keys, address, names.
    expect(listed).not.toContain((await marks(phone))[0]);

    // A conversation's server that isn't Bea's home learns of it without
    // anyone reconnecting, from her first browser.
    await expect.poll(() => version(DB), { timeout: 30_000 }).toBe(String(before + 2));
    // The community's log carries it too, so members drop the devices from
    // their groups, whatever the removed devices do.
    const removal = sql(
      `${DB}_b`,
      `SELECT encode(document, 'hex') FROM identities WHERE identity_key = decode('${beaKey}', 'hex')`,
    );
    await expect
      .poll(() => sql(`${DB}_b`, `SELECT count(*) FROM governance_log WHERE position(decode('${removal}', 'hex') in entry) > 0`), {
        timeout: 30_000,
      })
      .not.toBe("0");

    // Said after the removal: the tablet, back in touch, is turned away by
    // every server and finds itself removed, never showing it.
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Go club/ }).click();
    await send(bea, "said after the removals");
    await expect(log(bea).getByText("said after the removals")).toBeVisible({ timeout: 30_000 });
    await gatewayOf(tablet).evaluate(() => {
      (globalThis as unknown as { __gateway: { release(): void } }).__gateway.release();
    });
    await expect(tablet.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible({
      timeout: 30_000,
    });
    expect(await kept(tablet)).toEqual(["key", "signIn", "signedOut"]);
    expect(await marks(tablet)).toEqual([expect.stringMatching(/^[0-9a-f]{32}$/)]);
    expect(await keptMessages(tablet)).toBe(0);
    await expect(tablet.getByText("said after the removals")).toHaveCount(0);
    // Signing in again makes it a new device.
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await tablet.getByLabel("Your name here").fill("bea");
    await signIn(tablet);
    await expect(log(tablet).getByText("said after the removals")).toBeVisible({ timeout: 60_000 });
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    await settingsOf(bea, "Devices");
    await expect(devicesIn(devices)).toHaveCount(4, { timeout: 30_000 });
    await closeSettings(bea);
    await dialogGone(bea);
    await phoneContext.close();
    await tabletContext.close();
  });

  test("a new device signs in from a signed-in one by its link and the code it shows, and wrong codes send nothing", async ({
    browser,
  }) => {
    const context = await browser.newContext();
    await context.route(
      (url) => url.host === "localhost",
      (route) => route.continue({ url: route.request().url().replace("http://localhost/", `${ORIGIN}/`) }),
    );
    const fresh = await context.newPage();
    await fresh.goto(ORIGIN_B);
    await fresh.getByRole("button", { name: "Use a signed-in device" }).click();
    const linkField = fresh.getByLabel("Link to open on your signed-in device");
    await expect(fresh.getByRole("img", { name: "QR code of the link below" })).toBeVisible({ timeout: 30_000 });
    const firstLink = await linkField.inputValue();
    expect(firstLink).toMatch(new RegExp(`^${ORIGIN_B}/link#[\\w-]{22}\\.[\\w-]{43}$`));

    // Bea pastes it on her first browser; three wrong codes end the link
    // with nothing sent, and the new device stays signed out.
    const devices = await settingsOf(bea, "Devices");
    await expect(devicesIn(devices)).toHaveCount(4, { timeout: 30_000 });
    await devices.getByRole("button", { name: "Link a device…" }).click();
    let dialog = bea.getByRole("dialog", { name: "Link a device" });
    // A link to sign in at another server than her home is refused.
    await dialog.getByLabel("Link from the new device").fill(firstLink.replace(ORIGIN_B, ORIGIN));
    await dialog.getByRole("button", { name: "Continue" }).click();
    await expect(dialog.getByRole("alert")).toContainText(`That link signs in at ${new URL(ORIGIN).host}`);
    await dialog.getByLabel("Link from the new device").fill(firstLink);
    await dialog.getByRole("button", { name: "Continue" }).click();
    await expect(dialog.getByRole("note")).toContainText(`bea@${DOMAIN_B}:${PORT_B}`, { timeout: 30_000 });
    const shown = fresh.locator(".link-code");
    await expect(shown).toHaveText(/^\d{6}$/, { timeout: 30_000 });
    const firstCode = (await shown.textContent())!;
    const wrong = (n: number) => String((Number(firstCode) + n) % 1_000_000).padStart(6, "0");
    for (const n of [1, 2]) {
      await dialog.getByLabel("Code shown on the new device").fill(wrong(n));
      await dialog.getByRole("button", { name: "Link device" }).click();
      await expect(dialog.getByRole("alert")).toContainText("That code doesn't match the one on your other device.");
    }
    await dialog.getByLabel("Code shown on the new device").fill(wrong(3));
    await dialog.getByRole("button", { name: "Link device" }).click();
    await expect(dialog.getByRole("alert")).toContainText("That code doesn't match either. Nothing was sent");
    await expect(dialog.getByLabel("Code shown on the new device")).toHaveCount(0);
    await dialog.getByRole("button", { name: "Close" }).click();
    await expect(fresh.getByRole("status").filter({ hasText: "Waiting for your other device…" })).toBeVisible();
    await expect(devicesIn(devices)).toHaveCount(4);

    // A new link, opened on her first browser as a scanned QR code would
    // open it: the right code signs the new device in.
    await fresh.getByRole("button", { name: "Back" }).click();
    await fresh.getByRole("button", { name: "Use a signed-in device" }).click();
    await expect(linkField).not.toHaveValue(firstLink, { timeout: 30_000 });
    // The field is there, empty, while the next one is made.
    await expect(linkField).toHaveValue(/\/link#/, { timeout: 30_000 });
    const link = await linkField.inputValue();
    await bea.goto(link);
    // As long as the app takes to open there: "Loading…" shows meanwhile.
    await expect(bea).toHaveURL(`${ORIGIN_B}/`, { timeout: 30_000 });
    dialog = bea.getByRole("dialog", { name: "Link a device" });
    await expect(dialog.getByRole("note")).toContainText(`bea@${DOMAIN_B}:${PORT_B}`, { timeout: 30_000 });
    await expect(shown).toHaveText(/^\d{6}$/, { timeout: 30_000 });
    await dialog.getByLabel("Code shown on the new device").fill((await shown.textContent())!);
    await dialog.getByRole("button", { name: "Link device" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Now press Sign in on the new device.", { timeout: 30_000 });
    await dialog.getByRole("button", { name: "Done" }).click();

    // The new device names the account it was sent before using it, and
    // still does after a reload. The home stores its document, but the
    // answer is lost; after another reload it offers the same account
    // again and finishes.
    const sent = fresh.getByText(`Your other device sent the account bea@${DOMAIN_B}:${PORT_B}`);
    await expect(sent).toBeVisible({ timeout: 30_000 });
    await fresh.reload();
    await expect(sent).toBeVisible({ timeout: 30_000 });
    let puts = 0;
    await context.route(
      (url) => url.pathname === "/v1/account/identity",
      async (route) => {
        if (puts++ > 0) return route.continue();
        const landed = await route.fetch({ url: route.request().url().replace(DOMAIN_B, "127.0.0.1") });
        expect(landed.status()).toBe(204);
        await route.abort("connectionreset");
      },
    );
    await fresh.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(fresh.getByRole("alert")).toContainText("Can't reach your server", { timeout: 30_000 });
    await fresh.reload();
    await expect(sent).toBeVisible({ timeout: 30_000 });

    // Meanwhile Bea removes the half-added device her home now lists: its
    // session ends, so the new device starts again with a new key. (Her
    // browser reads the home's document when it starts.)
    await bea.reload();
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    await settingsOf(bea, "Devices");
    await expect(devicesIn(devices)).toHaveCount(5, { timeout: 30_000 });
    await devicesIn(devices).last().getByRole("button", { name: /^Remove/ }).click();
    await removeLater(bea);
    await expect(devicesIn(devices)).toHaveCount(4, { timeout: 30_000 });
    await closeSettings(bea);
    await fresh.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(fresh.getByRole("alert")).toContainText("That sign-in has ended.", { timeout: 30_000 });
    await fresh.getByRole("button", { name: "Show a new link" }).click();
    await expect(linkField).not.toHaveValue(link, { timeout: 30_000 });
    await expect(linkField).toHaveValue(/\/link#/, { timeout: 30_000 });

    // The name the new device shows is its home's for the session sent,
    // whatever name the message carries.
    const sessions = (url: URL) => url.pathname === "/v1/account/sessions";
    await bea.context().route(
      sessions,
      async (route) => {
        const minted = await route.fetch({ url: route.request().url().replace(DOMAIN_B, "127.0.0.1") });
        const body = (await minted.json()) as { token: string; name: string };
        await route.fulfill({ response: minted, json: { ...body, name: "erin" } });
      },
    );
    await bea.goto(await linkField.inputValue());
    await expect(dialog.getByRole("note")).toContainText(`bea@${DOMAIN_B}:${PORT_B}`, { timeout: 30_000 });
    await expect(shown).toHaveText(/^\d{6}$/, { timeout: 30_000 });
    await dialog.getByLabel("Code shown on the new device").fill((await shown.textContent())!);
    await dialog.getByRole("button", { name: "Link device" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Now press Sign in on the new device.", { timeout: 30_000 });
    await dialog.getByRole("button", { name: "Done" }).click();
    await bea.context().unroute(sessions);
    await expect(sent).toBeVisible({ timeout: 30_000 });
    await fresh.getByRole("button", { name: "Sign in", exact: true }).click();

    await expect(fresh.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    expect(puts).toBe(2);
    await expect(log(fresh).getByText("said after the removals")).toBeVisible({ timeout: 60_000 });
    await send(fresh, "Bea on a linked device");
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Go club/ }).click();
    await expect(log(bea).getByText("Bea on a linked device")).toBeVisible({ timeout: 60_000 });
    await screen(fresh, "14-linked-device");
    // The code came with the account.
    expect(await accountCode(fresh)).toBe(await keptCode(bea));
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    await settingsOf(bea, "Devices");
    await expect(devicesIn(devices)).toHaveCount(5, { timeout: 30_000 });
    await closeSettings(bea);
    await context.close();
  });
});

test.describe.serial("friends at home on two servers", () => {
  // Servers of their own, so this runs beside the chain above. Calls run at
  // the first; the second has no call service.
  const portB = PORT + 234;
  const originB = `http://${DOMAIN_B}:${portB}`;
  const dbB = `${DB}_friends_b`;
  const liveKit = LIVEKIT_PORT + 144;
  let a: Awaited<ReturnType<typeof namesake>>;
  const processes: ChildProcess[] = [];
  const contexts: BrowserContext[] = [];
  let owner: Page;
  let erin: Page;
  let bea: Page;
  // Erin's second device, linked before she verifies Bea.
  let erinLaptop: Page;

  test.beforeAll(async () => {
    processes.push(await startLiveKit(liveKit, PORT + 233));
    a = await namesake(233, "friends_a", [{ domain: DOMAIN_B, port: portB }], callsOn(liveKit));
    processes.push(a.server);
    freshDatabase(dbB);
    processes.push(await startServer(dbB, DOMAIN_B, portB, a.peers));
  });
  test.afterAll(async () => {
    for (const page of [owner, erin, bea, erinLaptop]) await page?.context().close();
    for (const context of contexts) await context.close();
    for (const process of processes) await stop(process);
  });

  test("two people on different servers become friends, then talk directly and in a group", async ({ browser }) => {
    test.setTimeout(240_000);
    // Erin and Sam, whose user name is another as hers is taken, are at home
    // on the first server, Bea on the second.
    owner = (await person(browser)).page;
    await enters(owner, setupLink(a.db, "localhost", a.origin), "Book club", "Ada");
    const invite = await inviteFrom(owner);
    erin = (await person(browser)).page;
    await enters(erin, invite, "Book club", "Erin");
    const sam = (await person(browser)).page;
    contexts.push(sam.context());
    await enters(sam, invite, "Book club", "Erin");
    await expect(sam.locator("footer.me")).toContainText(/erin\d{4}@localhost/);
    bea = (await person(browser)).page;
    await enters(bea, setupLink(dbB, DOMAIN_B, originB), "Go club", "Bea", "correct horse battery");
    const goInvite = await inviteFrom(bea);
    await send(bea, "first stone");
    await expect(log(bea).locator(".message:not(.pending)", { hasText: "first stone" })).toBeVisible({ timeout: 30_000 });

    // Each home answers at its domain alone; here each has a port.
    await erin.context().route(
      (url) => url.host === DOMAIN_B,
      (route) => route.continue({ url: route.request().url().replace(`http://${DOMAIN_B}/`, `${originB}/`) }),
    );
    await bea.context().route(
      (url) => url.host === "localhost",
      (route) => route.continue({ url: route.request().url().replace("http://localhost/", `${a.origin}/`) }),
    );
    // Whoever asks to be a friend names a home of their choosing: Bea's
    // device asks it nothing, so it never learns her network address.
    const asked: string[] = [];
    const ask = (request: { url: () => string }) => void (new URL(request.url()).hostname === "localhost" && asked.push(request.url()));
    bea.context().on("request", ask);
    const erinRail = erin.getByRole("navigation", { name: "Servers" });
    const beaRail = bea.getByRole("navigation", { name: "Servers" });

    await erinRail.getByRole("button", { name: "Home" }).click();
    await erin.getByLabel("Add a friend by their address").fill("nobody@b.localhost");
    await erin.getByRole("button", { name: "Send request" }).click();
    await expect(erin.getByRole("alert")).toContainText("No one has the address nobody@b.localhost");
    await erin.getByLabel("Add a friend by their address").fill("bea@b.localhost");
    await erin.getByRole("button", { name: "Send request" }).click();
    const sent = erin.getByRole("region", { name: "Sent requests" });
    await expect(sent).toContainText("Bea");
    await expect(sent).toContainText("Waiting for them to accept", { timeout: 30_000 });

    // Bea sees the request on Home, and accepting it starts a direct
    // conversation on her server.
    await beaRail.getByRole("button", { name: "Home, news" }).click({ timeout: 30_000 });
    const asks = bea.getByRole("region", { name: "Friend requests" });
    await expect(asks).toContainText("erin@localhost");
    await screen(bea, "10-friend-request");
    expect(asked).toEqual([]);
    bea.context().off("request", ask);
    // Erin's home turns away Bea's answer once; the conversation invite
    // queued after it waits for it rather than arriving first.
    let answers = 0;
    await bea.context().route(
      (url) => url.host === "localhost" && url.pathname.startsWith("/v1/inbox/"),
      (route) =>
        answers++ === 0
          ? route.fulfill({ status: 503 })
          : route.continue({ url: route.request().url().replace("http://localhost/", `${a.origin}/`) }),
    );
    await asks.getByRole("button", { name: "Accept" }).click();
    await expect(bea.getByRole("region", { name: "Your friends" })).toContainText("Erin", { timeout: 30_000 });
    await expect(sent).toHaveCount(0, { timeout: 30_000 });
    const erinFriends = erin.getByRole("region", { name: "Your friends" });
    await expect(erinFriends.getByRole("button", { name: "Message" })).toBeVisible({ timeout: 60_000 });
    expect(answers).toBeGreaterThan(2);
    await erinFriends.getByRole("button", { name: "Message" }).click();

    const erinBox = erin.getByRole("textbox", { name: "Message Bea" });
    await expect(erin.getByRole("log", { name: "Messages in Bea" }).getByText("Say hello!")).toBeVisible({
      timeout: 60_000,
    });
    await erinBox.fill("hi Bea, it's Erin");
    await erinBox.press("Enter");
    const beaChats = bea.getByRole("navigation", { name: "Conversations" });
    await beaChats.getByRole("button", { name: /^Erin(, [A-Z][a-z ]+)?, \d+ unread messages?$/ }).click({ timeout: 60_000 });
    const beaLog = bea.getByRole("log", { name: "Messages in Erin" });
    await expect(beaLog.getByText("hi Bea, it's Erin")).toBeVisible({ timeout: 30_000 });
    const beaBox = bea.getByRole("textbox", { name: "Message Erin" });
    await beaBox.fill("hello from the Go club's server");
    await beaBox.press("Enter");
    await expect(erin.getByRole("log", { name: "Messages in Bea" }).getByText("hello from the Go club's server")).toBeVisible({
      timeout: 30_000,
    });
    await screen(erin, "11-direct");
    // Erin links a second device first; it stays open, so it learns of the
    // mark she makes only when it next reads her vault.
    const laptopContext = await browser.newContext();
    await laptopContext.route(
      (url) => url.host === DOMAIN_B,
      (route) => route.continue({ url: route.request().url().replace(`http://${DOMAIN_B}/`, `${originB}/`) }),
    );
    erinLaptop = await laptopContext.newPage();
    await erinLaptop.goto(a.origin);
    await erinLaptop.getByRole("button", { name: "Use a signed-in device" }).click();
    const laptopLink = erinLaptop.getByLabel("Link to open on your signed-in device");
    await expect(laptopLink).toHaveValue(/\/link#/, { timeout: 30_000 });
    await erin.goto(await laptopLink.inputValue());
    const linkDialog = erin.getByRole("dialog", { name: "Link a device" });
    const laptopCode = erinLaptop.locator(".link-code");
    await expect(laptopCode).toHaveText(/^\d{6}$/, { timeout: 30_000 });
    await linkDialog.getByLabel("Code shown on the new device").fill((await laptopCode.textContent())!);
    await linkDialog.getByRole("button", { name: "Link device" }).click();
    await expect(linkDialog.getByRole("status")).toHaveText("Now press Sign in on the new device.", { timeout: 30_000 });
    await linkDialog.getByRole("button", { name: "Done" }).click();
    await erinLaptop.getByRole("button", { name: "Sign in", exact: true }).click();
    await erinLaptop.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    const laptopChats = erinLaptop.getByRole("navigation", { name: "Conversations" });
    await expect(laptopChats.getByRole("button", { name: /^Bea/ })).toBeVisible({ timeout: 60_000 });
    await erin.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    await erin.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Bea/ }).click();

    // Each opens the other's safety number, Erin from the conversation and
    // Bea from her friends: both see the same one, and Erin marks Bea
    // verified.
    await erin.getByRole("button", { name: "Verify" }).click();
    const erinCheck = erin.getByRole("dialog", { name: "Verify Bea" });
    const safetyNumber = erinCheck.locator(".safety-number");
    await expect(safetyNumber).toHaveText(/^Safety number: \d{5}( \d{5}){11}\s*$/, { timeout: 30_000 });
    await screen(erin, "11b-verify");
    await beaChats.getByRole("button", { name: "Friends" }).click();
    await bea.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Verify Erin" }).click();
    const beaCheck = bea.getByRole("dialog", { name: "Verify Erin" });
    await expect(beaCheck.locator(".safety-number")).toHaveText((await safetyNumber.textContent())!, { timeout: 30_000 });
    await beaCheck.getByRole("button", { name: "Close" }).click();
    await erinCheck.getByRole("button", { name: "Mark as verified" }).click();
    await expect(erinCheck.getByRole("button", { name: "Clear verification" })).toBeVisible();
    await erinCheck.getByRole("button", { name: "Close" }).click();
    await expect(erin.getByRole("heading", { name: /^Bea\W+verified$/ })).toBeVisible();
    // Neither asked to keep direct messages at home, so the conversation
    // is on the server of Bea, who accepted.
    const directOn = (db: string) =>
      execFileSync("psql", [databaseUrl(db), "-tAc", "SELECT count(*) FROM spaces WHERE kind = 1 AND NOT replica"]).toString().trim();
    expect([directOn(a.db), directOn(dbB)]).toEqual(["0", "1"]);

    // A group on Erin's server; Bea's server is out of reach for the
    // first try of the invite, which is delivered on a later one.
    let refused = 0;
    await erin.context().route(
      (url) => url.host === DOMAIN_B && url.pathname.startsWith("/v1/inbox/"),
      (route) => {
        if (refused++ === 0) return route.abort("connectionrefused");
        return route.continue({ url: route.request().url().replace(`http://${DOMAIN_B}/`, `${originB}/`) });
      },
    );
    await erin.getByRole("button", { name: "Start a group" }).click();
    const group = erin.getByRole("dialog", { name: "Start a group" });
    await group.getByLabel("Group name").fill("Weekend plans");
    await group.getByLabel("Bea").check();
    await screen(erin, "11a-start-group");
    // The home keeps the invite until Bea's app has stored what it says.
    const invited = bea.context().waitForEvent("response", {
      predicate: async (r) => r.url().endsWith("/v1/inbox") && r.ok() && ((await r.json()) as { items: unknown[] }).items.length > 0,
      timeout: 60_000,
    });
    const taken: string[] = [];
    bea.context().on("request", (r) => {
      if (r.method() === "DELETE" && r.url().includes("/v1/inbox/")) taken.push(r.url());
    });
    await holdShut(bea, "moose", "kv");
    await group.getByRole("button", { name: "Start group" }).click();
    await invited;
    await bea.waitForTimeout(1500);
    expect(taken).toEqual([]);
    await letGo(bea);
    await expect.poll(() => taken.length, { timeout: 30_000 }).toBeGreaterThan(0);
    await expect(group).toHaveCount(0, { timeout: 30_000 });
    const erinGroupBox = erin.getByRole("textbox", { name: "Message Weekend plans" });
    await expect(erin.getByRole("log", { name: "Messages in Weekend plans" }).getByText("Say hello!")).toBeVisible({
      timeout: 60_000,
    });
    await erinGroupBox.fill("Saturday?");
    await erinGroupBox.press("Enter");
    await beaChats.getByRole("button", { name: /^Weekend plans/ }).click({ timeout: 60_000 });
    await expect(bea.getByRole("log", { name: "Messages in Weekend plans" }).getByText("Saturday?")).toBeVisible({
      timeout: 30_000,
    });
    expect(refused).toBeGreaterThan(1);

    // A refused join to the server hosting a conversation leaves the
    // conversation going.
    const forged = goInvite.replace(/(#[\w-]+\.)[\w-]+/, `$1${"A".repeat(43)}`);
    await erinRail.getByRole("button", { name: "Add a server" }).click();
    await erin.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(forged);
    await erin.getByRole("button", { name: "Continue" }).click();
    const join = erin.getByRole("dialog", { name: "Join Go club" });
    await join.getByRole("button", { name: "Join Go club" }).click();
    await expect(join.getByRole("alert")).toContainText("isn't serving the community your invite is for", { timeout: 30_000 });
    await join.getByRole("button", { name: "Cancel" }).click();
    await beaChats.getByRole("button", { name: /^Erin/ }).click();
    await beaBox.fill("still talking after your refused join");
    await beaBox.press("Enter");
    await erinRail.getByRole("button", { name: /^Home/ }).click();
    await erin.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Bea/ }).click();
    await expect(erin.getByRole("log", { name: "Messages in Bea" }).getByText("still talking after your refused join")).toBeVisible({
      timeout: 30_000,
    });
    await erin.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Weekend plans/ }).click();

    // Both find their conversations again after a reload.
    await bea.reload();
    await beaRail.getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    await beaChats.getByRole("button", { name: /^Erin/ }).click();
    await expect(beaLog.getByText("hi Bea, it's Erin")).toBeVisible({ timeout: 30_000 });
    await beaBox.fill("still here after a reload");
    await beaBox.press("Enter");
    await expect(erin.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Bea(, [A-Z][a-z ]+)?, \d+ unread messages?$/ })).toBeVisible({
      timeout: 30_000,
    });
    await screen(bea, "12-group");

    // A request whose sender's home doesn't confirm the address it claims
    // isn't shown, and a home that never answers holds nothing else up;
    // once the home confirms it, it is shown.
    const unconfirmed = (url: URL) => /\/id\/erin\d{4}$/.test(url.pathname);
    await bea.context().route(unconfirmed, () => new Promise<void>(() => {}));
    await sam.context().route(
      (url) => url.host === DOMAIN_B,
      (route) => route.continue({ url: route.request().url().replace(`http://${DOMAIN_B}/`, `${originB}/`) }),
    );
    const inboxB = () =>
      Number(
        execFileSync("psql", [databaseUrl(dbB), "-tAc", "SELECT count(*) FROM inbox_items WHERE recipient = 'bea' AND NOT deleted"])
          .toString()
          .trim(),
      );
    // Bea's inbox starts empty, so the two items waited for below can only
    // be Sam's and Finn's requests.
    await expect.poll(inboxB, { timeout: 30_000 }).toBe(0);
    await sam.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    await sam.getByLabel("Add a friend by their address").fill("bea@b.localhost");
    await sam.getByRole("button", { name: "Send request" }).click();
    // Finn's home confirms him, so his request showing marks the end of
    // the pass that also looked at Sam's.
    const finn = (await person(browser)).page;
    contexts.push(finn.context());
    await finn.goto(invite);
    await finn.getByLabel("What should people call you?").fill("Finn");
    await finn.getByRole("button", { name: "Use a passkey instead" }).click();
    await finn.getByRole("button", { name: "Join Book club" }).click();
    await expect(finn.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await finn.context().route(
      (url) => url.host === DOMAIN_B,
      (route) => route.continue({ url: route.request().url().replace(`http://${DOMAIN_B}/`, `${originB}/`) }),
    );
    await finn.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    await finn.getByLabel("Add a friend by their address").fill("bea@b.localhost");
    await finn.getByRole("button", { name: "Send request" }).click();
    await expect.poll(inboxB, { timeout: 30_000 }).toBe(2);
    await erin.getByRole("button", { name: "Start a group" }).click();
    const second = erin.getByRole("dialog", { name: "Start a group" });
    await second.getByLabel("Group name").fill("Second group");
    await second.getByLabel("Bea").check();
    await second.getByRole("button", { name: "Start group" }).click();
    // The invite carries no name (Bea's home would read it): Bea learns it
    // from the first message she can open, sent once she has joined.
    const secondBox = erin.getByRole("textbox", { name: "Message Second group" });
    await expect
      .poll(
        async () => {
          await secondBox.fill("hello, group");
          await secondBox.press("Enter");
          return beaChats.getByRole("button", { name: /^Second group/ }).isVisible();
        },
        { timeout: 90_000, intervals: [5_000] },
      )
      .toBe(true);
    await bea.reload();
    await beaRail.getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    await beaChats.getByRole("button", { name: "Friends" }).click();
    await expect(bea.getByRole("region", { name: "Your friends" })).toContainText("Erin");
    const pending = bea.getByRole("region", { name: "Friend requests" });
    // Well before the app gives up on Sam's home, 30 seconds after it asked.
    await expect(pending).toContainText("Finn", { timeout: 15_000 });
    await expect(pending).not.toContainText(/erin\d{4}@localhost/);
    await bea.context().unroute(unconfirmed);
    await bea.reload();
    await beaRail.getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    await beaChats.getByRole("button", { name: /^Friends/ }).click();
    await expect(bea.getByRole("region", { name: "Friend requests" })).toContainText(/erin\d{4}@localhost/, { timeout: 30_000 });
  });

  test("a call in a group rings friends on another server, who join it from wherever they are", async () => {
    test.skip(WEBKIT, CALLS);
    const home = async (page: Page) => {
      await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    };
    const open = async (page: Page, name: RegExp) => {
      await home(page);
      await page.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name }).click({ timeout: 30_000 });
    };
    // Bea is looking at her community, not at the group, when Erin calls.
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Go club/ }).click();
    await expect(bea.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    await open(erin, /^Weekend plans/);
    await expect(erin.getByRole("log", { name: "Messages in Weekend plans" }).getByText("Saturday?")).toBeVisible({
      timeout: 30_000,
    });
    await erin.getByRole("button", { name: "Call", exact: true }).click();
    const erinBar = erin.getByRole("region", { name: "Call" });
    await expect(erinBar).toContainText("Calling…", { timeout: 30_000 });

    const ring = (page: Page) => page.getByRole("region", { name: "Incoming call" });
    await expect(ring(bea)).toContainText("Erin is calling", { timeout: 30_000 });
    await screen(bea, "16-ringing");
    await ring(bea).getByRole("button", { name: "Answer" }).click();
    await expect(ring(bea)).toHaveCount(0);
    await expect(bea.getByRole("region", { name: "Call" })).toContainText("Connected", { timeout: 30_000 });

    // Each hears the other through Erin's server, which hosts the group.
    const people = (page: Page) => page.getByRole("list", { name: "In this call" });
    await expect(people(erin).locator("li.speaking", { hasText: "Bea" })).toBeVisible({ timeout: 30_000 });
    await expect(people(bea).locator("li.speaking", { hasText: "Erin" })).toBeVisible({ timeout: 30_000 });
    await expect(bea.getByRole("region", { name: "Call" })).toContainText("End-to-end encrypted");
    await screen(bea, "17-group-call");
    await bea.getByRole("button", { name: "Leave call" }).click();
    await expect(people(erin).getByRole("listitem")).toHaveCount(1, { timeout: 30_000 });

    // A declined ring goes quiet; the call still shows as under way, to
    // join later.
    await erin.getByRole("button", { name: "Leave call" }).click();
    await expect(bea.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /call in progress/ })).toHaveCount(0, {
      timeout: 30_000,
    });
    await erin.getByRole("button", { name: "Call", exact: true }).click();
    await expect(erinBar).toContainText("Calling…", { timeout: 30_000 });
    await expect(ring(bea)).toBeVisible({ timeout: 30_000 });
    await ring(bea).getByRole("button", { name: "Decline" }).click();
    await expect(ring(bea)).toHaveCount(0);
    await open(bea, /^Weekend plans, call in progress/);
    await expect(bea.locator("header.channel-header").getByText("Call in progress")).toBeVisible();
    await expect(bea.getByRole("button", { name: "Join the call" })).toBeVisible();
    await erin.getByRole("button", { name: "Leave call" }).click();
    await expect(bea.getByRole("button", { name: "Call", exact: true })).toBeVisible({ timeout: 30_000 });
    // Nobody came, so the call leaves a line for those it rang for, and
    // none did for the first, which Bea answered.
    await expect(bea.getByText("Missed call from Erin")).toHaveCount(1, { timeout: 30_000 });
    await expect(erin.getByText("You called. No one answered.")).toHaveCount(1);

    // Their direct conversation lives on Bea's server, which has no call
    // service here: calling there says so, and the connection carries on.
    const broken: string[] = [];
    bea.on("console", (m) => {
      if (m.text().includes("after a bad frame")) broken.push(m.text());
    });
    await open(bea, /^Erin/);
    await bea.getByRole("button", { name: "Call", exact: true }).click();
    await expect(bea.getByRole("alert").filter({ hasText: "Voice isn't available on this server right now." })).toBeVisible({
      timeout: 30_000,
    });
    // The call's commits, asked for before the refusal, arrive after it.
    await bea.waitForTimeout(2_000);
    expect(broken).toEqual([]);
  });

  test("changing keys locks out every other device: each keeps nothing, the old password opens nothing, and the account goes on", async ({
    browser,
  }) => {
    // A minute with nothing else running, and twice that on a busy machine.
    test.setTimeout(240_000);
    const signIn = async (page: Page, password: string, code: string) => {
      await page.getByRole("textbox", { name: "Password" }).fill(password);
      await signInCode(page, code);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
    };
    const home = async (page: Page) => {
      await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    };
    const open = async (page: Page, name: RegExp) => {
      await home(page);
      await page.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name }).click({ timeout: 30_000 });
    };
    const say = async (page: Page, where: string, text: string) => {
      const box = page.getByRole("textbox", { name: `Message ${where}` });
      await box.fill(text);
      await box.press("Enter");
    };
    const code = await keptCode(bea);
    // A phone that stays online, and a tablet that is off while the keys
    // change: either may be in someone else's hands.
    const { context: phoneContext, page: phone } = await browserOfBea(browser, undefined, originB, a.origin);
    await signIn(phone, "correct horse battery", code);
    await expect(log(phone).getByText("first stone")).toBeVisible({ timeout: 60_000 });
    const { context: tabletContext, page: tablet } = await browserOfBea(browser, cuttable, originB, a.origin);
    await signIn(tablet, "correct horse battery", code);
    await expect(log(tablet).getByText("first stone")).toBeVisible({ timeout: 60_000 });
    await gatewayOf(tablet).evaluate(() => {
      (globalThis as unknown as { __gateway: { cut: boolean } }).__gateway.cut = true;
    });

    // A home can't make a device delete what it kept: a statement its own
    // recovery key didn't sign changes nothing.
    const rotation = (url: URL) => url.pathname.startsWith("/.well-known/moose/rotation/");
    await phone.route(rotation, (route) => route.fulfill({ status: 200, body: Buffer.from("not a statement of hers") }));
    await phone.reload();
    await expect(log(phone).getByText("first stone")).toBeVisible({ timeout: 60_000 });
    await phone.unroute(rotation);

    // Until told otherwise, Erin hears from Bea's home that Bea's key is
    // the one she had: as when someone holding a stolen key of a friend's
    // moves it in a log of their own, the home doesn't back the log.
    const beaLookup = (url: URL) => url.pathname.endsWith("/id/bea");
    const oldLookup = await erin.context().request.get(`http://127.0.0.1:${portB}/.well-known/moose/id/bea`, {
      headers: { origin: a.origin },
    });
    expect(oldLookup.ok()).toBe(true);
    await erin.context().route(beaLookup, (route) => route.fulfill({ response: oldLookup }));
    await erinLaptop.context().route(beaLookup, (route) => route.fulfill({ response: oldLookup }));

    // Bea reads the recovery key her first browser keeps.
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Go club/ }).click();
    // Home shows the banner too: wait for the community's own, or the click
    // can land on Home's just before it goes.
    await expect(bea.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    const recovery = await readsKey(bea);
    expect(recovery.length).toBeGreaterThan(20);

    await box(bea).fill("half a thought");
    await home(bea);
    const account = await settingsOf(bea, "Recovery");
    await account.getByRole("button", { name: "Change keys…" }).click();
    const dialog = bea.getByRole("dialog", { name: "Change keys" });
    // Her account has a password, so she makes a new one, beside a passkey.
    await expect(dialog.getByLabel("New password")).toBeVisible({ timeout: 30_000 });
    // The hint, as the change itself, refuses her own name.
    await dialog.getByLabel("New password").fill("bea staple horses");
    await expect(dialog.locator("#changed-password-hint")).toContainText("Don't use your name");
    await dialog.getByLabel("Recovery key").fill("not my recovery key");
    await dialog.getByLabel("New password").fill("staple horse battery");
    await dialog.getByRole("button", { name: "Change keys" }).click();
    await expect(dialog.getByRole("alert")).toContainText("That isn't your recovery key.");
    // The home takes the change, but a proxy answers 502: the browser
    // finds the change at its home and goes on with the keys it kept.
    // A message comes meanwhile, and the store of messages is busy until
    // the page ends: when the old keys' engines end, it is only beside the
    // account, and must still be there under the new keys.
    await holdShut(bea, "moose-history", "messages");
    await gatewayOf(bea).evaluate(() => {
      const g = globalThis as unknown as { __beside: boolean };
      const { put } = IDBObjectStore.prototype;
      g.__beside = false;
      IDBObjectStore.prototype.put = function (value, key) {
        if (typeof key === "string" && key.startsWith("unkept+")) g.__beside = true;
        return put.call(this, value, key);
      };
    });
    const beside = () => gatewayOf(bea).evaluate(() => (globalThis as unknown as { __beside: boolean }).__beside);
    await open(erin, /^Bea/);
    const finish = (url: URL) => url.pathname === "/v1/account/rotate/finish";
    await bea.context().route(finish, async (route) => {
      const landed = await route.fetch({ url: route.request().url().replace(DOMAIN_B, "127.0.0.1") });
      expect(landed.status()).toBe(204);
      await say(erin, "Bea", "said while the keys change");
      await expect.poll(beside, { timeout: 30_000 }).toBe(true);
      // A save under the old keys is still under way as the new ones come.
      await holdShut(bea, "moose", "kv");
      await say(erin, "Bea", "said once more");
      await bea.waitForTimeout(3000);
      const found = bea.context().waitForEvent("requestfinished", (r) => r.url().includes("/.well-known/moose/id/"));
      await route.fulfill({ status: 502, body: "" });
      void found.then(async () => {
        await bea.waitForTimeout(1500);
        await letGo(bea);
      });
    });
    await dialog.getByLabel("Recovery key").fill(recovery);
    await dialog.getByRole("button", { name: "Change keys" }).click();
    await expect(dialog).toHaveCount(0, { timeout: 60_000 });
    await bea.context().unroute(finish);
    await expect(bea.getByText("Your keys were changed.")).toBeVisible();
    await closeSettings(bea);
    const devices = await settingsOf(bea, "Devices");
    await expect(devicesIn(devices)).toHaveCount(1);
    await expect(devicesIn(devices)).toContainText("This device");
    await screen(bea, "18-keys-changed");
    await closeSettings(bea);

    // The phone hears of it from the community's log at once: it keeps
    // nothing and says so.
    await expect(phone.getByRole("heading", { name: "Your account's keys were changed." })).toBeVisible({
      timeout: 30_000,
    });
    expect(await kept(phone)).toEqual(["key", "signIn", "signedOut"]);
    expect(await marks(phone)).toEqual([expect.stringMatching(/^[0-9a-f]{32}$/)]);

    // The account goes on, with new keys, in her community and in both
    // conversations, the one hosted on Erin's server too.
    // What she was writing is still there, kept under the new keys.
    await dialogGone(bea);
    await bea.reload();
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Go club/ }).click({ timeout: 60_000 });
    await expect(box(bea)).toHaveValue("half a thought", { timeout: 60_000 });
    await send(bea, "said after the key change");
    await expect(log(bea).getByText("said after the key change")).toBeVisible({ timeout: 60_000 });
    await open(bea, /^Erin/);
    await expect(bea.getByRole("log", { name: "Messages in Erin" }).getByText("said while the keys change")).toBeVisible({
      timeout: 60_000,
    });
    await say(bea, "Erin", "new keys, same Bea");
    await open(erin, /^Bea/);
    await expect(erin.getByRole("log", { name: "Messages in Bea" }).getByText("new keys, same Bea")).toBeVisible({
      timeout: 60_000,
    });
    // Erin had verified Bea: their conversation says Bea's safety number
    // changed, drops the mark, and holds what Erin would send until she
    // has read it.
    const changed = erin.getByRole("status").filter({ hasText: "Bea's safety number changed" });
    await expect(changed).toBeVisible({ timeout: 30_000 });
    await expect(erin.getByRole("textbox", { name: "Message Bea" })).toBeDisabled();
    await screen(erin, "18a-safety-number-changed");
    // Her laptop heard of the change before its copy of the vault held
    // the mark; once it reads the vault, it holds the conversation too.
    await erinLaptop.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click();
    await erinLaptop.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Bea/ }).click();
    await expect(erinLaptop.getByRole("log", { name: "Messages in Bea" }).getByText("new keys, same Bea")).toBeVisible({
      timeout: 60_000,
    });
    await erinLaptop.reload();
    await erinLaptop.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 60_000 });
    await erinLaptop.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Bea/ }).click({
      timeout: 60_000,
    });
    await expect(erinLaptop.getByRole("status").filter({ hasText: "Bea's safety number changed" })).toBeVisible({
      timeout: 30_000,
    });
    await expect(erinLaptop.getByRole("textbox", { name: "Message Bea" })).toBeDisabled({ timeout: 30_000 });
    await erinLaptop.context().close();
    await changed.getByRole("button", { name: "Continue" }).click();
    await expect(changed).toHaveCount(0);
    await expect(erin.getByRole("textbox", { name: "Message Bea" })).toBeEnabled();
    // The mark was for her old key, so her friend entry shows none either.
    await home(erin);
    await erin.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: "Friends" }).click();
    const erinBea = erin.getByRole("region", { name: "Your friends" }).getByRole("listitem").filter({ hasText: "bea@b.localhost" });
    await expect(erinBea).toHaveCount(1);
    await expect(erinBea).not.toContainText("verified");
    // Nor is she asked which key is Bea's: Bea's recovery key signed for it.
    await expect(erin.getByRole("region", { name: /^Two keys for / })).toHaveCount(0);
    await open(bea, /^Weekend plans/);
    await say(bea, "Weekend plans", "Sunday instead?");
    await open(erin, /^Weekend plans/);
    await expect(erin.getByRole("log", { name: "Messages in Weekend plans" }).getByText("Sunday instead?")).toBeVisible({
      timeout: 60_000,
    });
    // Erin doesn't follow Bea to a key her home doesn't name: a group Bea
    // starts now can't reach her yet, and Bea is still one friend.
    await home(bea);
    await bea.getByRole("button", { name: "Start a group" }).click();
    const group = bea.getByRole("dialog", { name: "Start a group" });
    await group.getByLabel("Group name").fill("Movie night");
    await group.getByLabel("Erin").check();
    await group.getByRole("button", { name: "Start group" }).click();
    await expect(group).toHaveCount(0, { timeout: 30_000 });
    await say(bea, "Movie night", "Friday?");
    const startGroup = async () => {
      await home(erin);
      await erin.getByRole("button", { name: "Start a group" }).click();
      const erinGroup = erin.getByRole("dialog", { name: "Start a group" });
      await expect(erinGroup.getByLabel("Bea")).toHaveCount(1);
      await erinGroup.getByRole("button", { name: "Cancel" }).click();
    };
    await erin.waitForTimeout(15_000);
    await home(erin);
    await expect(erin.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Movie night/ })).toHaveCount(0);
    await startGroup();

    // The tablet, back in touch, finds its account's keys changed, keeps
    // nothing, and never shows what was said after.
    await gatewayOf(tablet).evaluate(() => {
      (globalThis as unknown as { __gateway: { release(): void } }).__gateway.release();
    });
    await expect(tablet.getByRole("heading", { name: "Your account's keys were changed." })).toBeVisible({
      timeout: 30_000,
    });
    expect(await kept(tablet)).toEqual(["key", "signIn", "signedOut"]);
    expect(await marks(tablet)).toEqual([expect.stringMatching(/^[0-9a-f]{32}$/)]);

    // The old password opens nothing; the new one does, as a new device.
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await tablet.getByLabel("Your name here").fill("bea");
    await signIn(tablet, "correct horse battery", code);
    await expect(tablet.getByRole("alert")).toContainText("That name and password don't match an account here.");
    // Nor does the code from before the change, with the new password.
    await signIn(tablet, "staple horse battery", code);
    await expect(tablet.getByRole("alert")).toContainText("That name, password and account code don't match an account here.");
    const renewed = await keptCode(bea);
    expect(renewed).not.toBe(code);
    await signIn(tablet, "staple horse battery", renewed);
    await expect(tablet.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    await expect(log(tablet).getByText("said after the key change")).toBeVisible({ timeout: 60_000 });
    // History from before the change too: the browser that changed keys
    // kept the keys it held, though every other device of hers is gone.
    await expect(log(tablet).getByText("first stone")).toBeVisible({ timeout: 60_000 });
    await home(bea);
    await settingsOf(bea, "Devices");
    await expect(devicesIn(devices)).toHaveCount(2, { timeout: 30_000 });
    await closeSettings(bea);
    await dialogGone(bea);
    await phoneContext.close();

    // The new passkey opens her account too, where nothing of hers is kept;
    // the tablet, online, adds that device to her community's group.
    await bea.goto(`${originB}/healthz`);
    await bea.evaluate(
      () =>
        new Promise<void>((done, fail) => {
          const request = indexedDB.deleteDatabase("moose");
          request.onsuccess = () => done();
          request.onerror = () => fail(request.error);
          request.onblocked = () => fail(new Error("blocked"));
        }),
    );
    await cuttable(bea);
    await bea.goto(originB);
    await bea.getByRole("button", { name: "Sign in with a passkey instead" }).click();
    await bea.getByRole("button", { name: "Sign in with your passkey" }).click();
    await expect(bea.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    await expect(log(bea).getByText("said after the key change")).toBeVisible({ timeout: 60_000 });
    await expect(log(bea).getByText("first stone")).toBeVisible({ timeout: 60_000 });

    // She changes keys again from here, with her servers hearing nothing
    // she sends. Her first try is answered 502 before the home has it, and
    // the home takes it only while her second try is under way; the
    // second's answer is cut off. She reopens the app before the change
    // reaches any log: it ends on the keys the home took, and the keys it
    // held still open her history, though every other device of hers is
    // gone.
    const gateway = gatewayOf(bea);
    await gateway.evaluate(() => {
      const g = (globalThis as unknown as { __gateway: { mute: boolean; mark(): void } }).__gateway;
      g.mark();
      g.mute = true;
    });
    await home(bea);
    await (await settingsOf(bea, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    await expect(dialog.getByLabel("New password")).toBeVisible({ timeout: 30_000 });
    let first: { url: string; headers: Record<string, string>; body: string } | null = null;
    await bea.context().route(finish, async (route) => {
      const request = route.request();
      const url = request.url().replace(DOMAIN_B, "127.0.0.1");
      if (!first) {
        const headers = { ...request.headers() };
        delete headers.host;
        delete headers["content-length"];
        headers["cache-control"] = "no-store";
        first = { url, headers, body: request.postData() ?? "" };
        return route.fulfill({ status: 502, body: "" });
      }
      const taken = await fetch(first.url, { method: "POST", headers: first.headers, body: first.body });
      expect(taken.status).toBe(204);
      // The home refuses it: the first change ended its ceremony.
      const second = await route.fetch({ url });
      expect(second.status()).toBe(400);
      await route.abort("connectionreset");
    });
    await dialog.getByLabel("Recovery key").fill(recovery);
    await dialog.getByLabel("New password").fill("battery staple horse");
    await dialog.getByRole("button", { name: "Change keys" }).click();
    await expect(dialog.getByRole("alert")).toContainText("can't be reached right now");
    await dialog.getByRole("button", { name: "Change keys" }).click();
    await expect(dialog).toHaveCount(0, { timeout: 60_000 });
    await bea.context().unroute(finish);
    // Each new session saves its state before it sends, so a send the
    // servers never hear, on each of her two servers, shows it saved.
    await expect
      .poll(() => gateway.evaluate(() => (globalThis as unknown as { __gateway: { dropped: Set<unknown> } }).__gateway.dropped.size), {
        timeout: 30_000,
      })
      .toBe(2);
    await bea.reload();
    // It opens where she left it, on Home.
    await bea.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Go club/ }).click({ timeout: 30_000 });
    await expect(bea.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    await expect(log(bea).getByText("first stone")).toBeVisible({ timeout: 60_000 });

    await expect(tablet.getByRole("heading", { name: "Your account's keys were changed." })).toBeVisible({
      timeout: 30_000,
    });
    // Erin, whose lookups still named Bea's first key through both
    // changes, follows her to the key her home names now, past the one
    // between (a reload asks the home again at once): a group Bea starts
    // from the tablet, signed in again after the change, is refused until
    // then, tried again, and reaches her as a friend's.
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await tablet.getByLabel("Your name here").fill("bea");
    await signIn(tablet, "battery staple horse", await keptCode(bea));
    await expect(tablet.getByRole("heading", { name: "Go club" })).toBeVisible({ timeout: 30_000 });
    await home(tablet);
    await tablet.getByRole("button", { name: "Start a group" }).click();
    const tabletGroup = tablet.getByRole("dialog", { name: "Start a group" });
    await tabletGroup.getByLabel("Group name").fill("Board games");
    await tabletGroup.getByLabel("Erin").check();
    await tabletGroup.getByRole("button", { name: "Start group" }).click();
    await expect(tabletGroup).toHaveCount(0, { timeout: 30_000 });
    await say(tablet, "Board games", "Chess?");
    await erin.context().unroute(beaLookup);
    await erin.reload();
    await home(erin);
    await expect(erin.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Board games/ })).toBeVisible({
      timeout: 120_000,
    });
    await open(erin, /^Board games/);
    await expect(erin.getByRole("log", { name: "Messages in Board games" }).getByText("Chess?")).toBeVisible({
      timeout: 60_000,
    });
    await startGroup();
    await tabletContext.close();
  });
});

test.describe.serial("a call in a community's voice channel", () => {
  test.skip(WEBKIT, CALLS);
  // A server and a LiveKit of their own, so this runs beside the chains
  // above, with the stand-in for its room service (scripts/e2e-livekit-api.mjs).
  const liveKit = LIVEKIT_PORT + 140;
  const liveKitApi = liveKit + 3;
  let club: Awaited<ReturnType<typeof namesake>>;
  const processes: ChildProcess[] = [];
  const contexts: BrowserContext[] = [];
  let erin: Page;
  /// Erin's call signalling marks other members' tracks unencrypted.
  let unmark = false;
  /// Whose signalling breaks as they next offer the call server a track.
  let breaks: "owner" | "erin" | null = null;
  const breaksNow = (who: "owner" | "erin", message: string | Buffer) => {
    if (breaks !== who || typeof message === "string" || SignalRequest.fromBinary(new Uint8Array(message)).message.case !== "addTrack") return false;
    breaks = null;
    return true;
  };

  test.beforeAll(async () => {
    processes.push(await startLiveKit(liveKit, PORT + 232));
    processes.push(
      spawn("node", ["scripts/e2e-livekit-api.mjs"], {
        env: { ...process.env, E2E_LIVEKIT_PORT: String(liveKit), E2E_LIVEKIT_API_PORT: String(liveKitApi) },
        stdio: "ignore",
      }),
    );
    await expect.poll(() => fetch(`http://127.0.0.1:${liveKitApi}/healthz`).then((r) => r.ok, () => false), { timeout: 30_000, intervals: [25, 50, 100] }).toBe(true);
    club = await namesake(232, "voice", [], callsOn(liveKit, liveKitApi));
    processes.push(club.server);
  });
  test.afterAll(async () => {
    for (const context of contexts) await context.close();
    for (const process of processes) await stop(process);
  });

  test("two members talk in a voice channel, each hearing only what the call's keys decrypt", async ({ browser }) => {
    test.setTimeout(300_000);
    // Both stand between a browser and the call server's signalling, set
    // before the page loads, which is when Playwright takes over its
    // WebSockets. The browsers' peer connections are kept, so the test can
    // read what they decode. Erin's engine worker can be cut off from the
    // server (GATEWAY_CUT).
    const owner = (await person(browser)).page;
    contexts.push(owner.context());
    await keepPeers(owner);
    await keepFrameKeys(owner);
    await owner.routeWebSocket(/\/rtc/, (page) => {
      const server = page.connectToServer();
      page.onMessage((message) => (breaksNow("owner", message) ? page.close() : server.send(message)));
      server.onMessage((message) => page.send(message));
    });
    erin = (await person(browser)).page;
    contexts.push(erin.context());
    await keepPeers(erin);
    await keepFrameKeys(erin);
    await cuttable(erin);
    await erin.routeWebSocket(/\/rtc/, (page) => {
      const server = page.connectToServer();
      page.onMessage((message) => (breaksNow("erin", message) ? page.close() : server.send(message)));
      server.onMessage((message) => {
        if (!unmark || typeof message === "string") return page.send(message);
        const response = SignalResponse.fromBinary(new Uint8Array(message));
        const others: ParticipantInfo[] = [];
        if (response.message.case === "join") others.push(...response.message.value.otherParticipants);
        if (response.message.case === "update") others.push(...response.message.value.participants);
        for (const participant of others) for (const track of participant.tracks) track.encryption = Encryption_Type.NONE;
        page.send(Buffer.from(response.toBinary()));
      });
    });
    await enters(owner, setupLink(club.db, "localhost", club.origin), "Book club", "Ada");
    await enters(erin, await inviteFrom(owner), "Book club", "Erin");

    // The voice channel is the Lounge, and Erin has a role there.
    await owner.getByRole("button", { name: "Edit General" }).click();
    await owner.getByLabel("Channel name").fill("Lounge");
    await owner.getByRole("button", { name: "Save" }).click();
    await owner.getByRole("button", { name: "Close" }).click();
    await owner.getByRole("button", { name: "Community settings" }).click();
    await owner.getByRole("button", { name: "Roles", exact: true }).click();
    await owner.getByRole("button", { name: "New role…" }).click();
    await owner.getByLabel("New role name").fill("Moderator");
    await owner.getByRole("button", { name: "Create", exact: true }).click();
    await expect(owner.getByRole("button", { name: "Moderator" })).toBeVisible({ timeout: 30_000 });
    await owner.getByRole("button", { name: "Close" }).click();
    await memberAt(owner, "erin@localhost").click({ timeout: 30_000 });
    await owner.getByRole("checkbox", { name: "Moderator" }).check();
    await owner.getByRole("button", { name: "Close" }).click();

    const enter = async (page: Page) => {
      await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Book club/ }).click();
      await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
      await expect(page.getByText("You're offline. Messages go when you're back.")).toHaveCount(0, { timeout: 30_000 });
    };
    await enter(owner);
    await enter(erin);
    const inLounge = (page: Page) => page.getByRole("list", { name: "In Lounge" });

    await owner.getByRole("button", { name: "Join Lounge" }).click();
    const ownerBar = owner.getByRole("region", { name: "Call" });
    await expect(ownerBar).toContainText("Connected", { timeout: 30_000 });
    // Erin, not in the call, sees who is, by the server's word.
    await expect(inLounge(erin)).toContainText("Ada", { timeout: 30_000 });

    await erin.getByRole("button", { name: "Join Lounge" }).click();
    await expect(erin.getByRole("region", { name: "Call" })).toContainText("Connected", { timeout: 30_000 });
    // Each hears the other: audio shows as speaking only where this
    // browser decrypted it with the other's key.
    await expect(inLounge(owner).locator("li.speaking", { hasText: "Erin" })).toBeVisible({ timeout: 30_000 });
    await expect(inLounge(erin).locator("li.speaking", { hasText: "Ada" })).toBeVisible({ timeout: 30_000 });
    await expect(inLounge(owner).locator("li.joining")).toHaveCount(0);
    await expect(ownerBar).toContainText("End-to-end encrypted");
    // Past the time old keys are kept, the current ones still decode, and
    // the browser's memory cleanup leaves the call's audio meters running.
    for (let i = 0; i < 35; i++) {
      await owner.waitForTimeout(200);
      for (const page of CHROMIUM ? [owner, erin] : [])
        await page.evaluate(() => {
          const gc = (globalThis as { gc?: () => void }).gc;
          if (!gc) throw new Error("Run Chromium with --js-flags=--expose-gc.");
          gc();
        });
    }
    await expect(inLounge(owner).locator("li.speaking", { hasText: "Erin" })).toBeVisible({ timeout: 5_000 });
    await expect(inLounge(erin).locator("li.speaking", { hasText: "Ada" })).toBeVisible({ timeout: 5_000 });
    await screen(owner, "14-voice");

    // No server beside the call's own is asked for this device's address,
    // though LiveKit names some.
    for (const page of [owner, erin]) {
      const asked = await page.evaluate(() =>
        ((globalThis as { __peers?: RTCPeerConnection[] }).__peers ?? []).map((c) => (c.getConfiguration().iceServers ?? []).flatMap((s) => s.urls)),
      );
      expect(asked.length).toBeGreaterThan(0);
      expect(asked.flat()).toEqual([]);
    }

    // Neither the call server nor the network can tell when someone speaks
    // (callSound.ts): the browser's test sound beeps with silence between,
    // and a packet of one size leaves every 20 ms all the same. A busy
    // machine sends some late, or a few never, so they are counted over all of
    // the time: were silence left out, few would be sent at all, as most of
    // that sound is silence.
    for (const page of [owner, erin]) {
      const sent = await page.evaluate(async () => {
        const connections = (globalThis as { __peers?: RTCPeerConnection[] }).__peers ?? [];
        const read = async () => {
          for (const c of connections.filter((c) => c.connectionState === "connected")) {
            for (const s of (await c.getStats()).values()) if (s.type === "outbound-rtp" && s.kind === "audio") return s as { packetsSent: number; bytesSent: number; timestamp: number };
          }
          throw new Error("no sound is sent");
        };
        const rates: { packets: number; size: number; ms: number }[] = [];
        for (let i = 0, before = await read(); i < 12; i++) {
          await new Promise((done) => setTimeout(done, 250));
          const now = await read();
          rates.push({ packets: now.packetsSent - before.packetsSent, size: (now.bytesSent - before.bytesSent) / (now.packetsSent - before.packetsSent), ms: now.timestamp - before.timestamp });
          before = now;
        }
        // Whether every codec for speech is to leave nothing out, at one rate.
        const asked = connections.flatMap((c) => c.remoteDescription?.sdp.match(/^a=fmtp:\d+ .*usedtx=.*$/gm) ?? []);
        return { rates, asked, told: connections.map((c) => c.remoteDescription?.sdp ?? "").filter((sdp) => sdp.includes("ssrc-audio-level")).length };
      });
      const sum = (of: "packets" | "ms") => sent.rates.reduce((all, r) => all + r[of], 0);
      expect(new Set(sent.rates.filter((r) => r.packets > 0).map((r) => r.size)).size, JSON.stringify(sent.rates)).toBe(1);
      expect(sum("packets") / (sum("ms") / 20), JSON.stringify(sent.rates)).toBeGreaterThan(0.5);
      expect(sent.told).toBe(0);
      // Firefox's description names neither, whatever it was given.
      if (!FIREFOX) expect(sent.asked.length).toBeGreaterThan(0);
      for (const line of sent.asked) expect(line.split(/[ ;]/)).toEqual(expect.arrayContaining(["usedtx=0", "cbr=1"]));
    }

    // Erin saves data: half the packets, each a fraction of the size and all
    // of them alike, and Ada hears her as before.
    const sound = () =>
      erin.evaluate(async () => {
        // Published anew, it is another stream; the one before may still be listed.
        const read = async () => {
          const all = { packetsSent: 0, bytesSent: 0, at: 0 };
          for (const c of (globalThis as { __peers?: RTCPeerConnection[] }).__peers ?? []) {
            if (c.connectionState !== "connected") continue;
            for (const s of (await c.getStats()).values()) {
              if (s.type !== "outbound-rtp" || s.kind !== "audio") continue;
              all.packetsSent += s.packetsSent;
              all.bytesSent += s.bytesSent;
              all.at = Math.max(all.at, s.timestamp);
            }
          }
          return all;
        };
        const before = await read();
        await new Promise((done) => setTimeout(done, 1_000));
        const now = await read();
        const packets = now.packetsSent - before.packetsSent;
        return { packets, size: (now.bytesSent - before.bytesSent) / packets, ms: now.at - before.at };
      });
    const saves = async (name: string) => {
      await (await settingsOf(erin, "Voice and video")).getByRole("radiogroup", { name: "Sound quality" }).locator("label", { hasText: name }).click();
      await closeSettings(erin);
    };
    await saves("Less data");
    // Firefox counts more to a packet: some 415 to 445 bytes before.
    await expect.poll(async () => (await sound()).size, { timeout: 30_000 }).toBeLessThan(FIREFOX ? 250 : 200);
    const saved: Awaited<ReturnType<typeof sound>>[] = [];
    for (let i = 0; i < 4; i++) saved.push(await sound());
    const each = saved.reduce((ms, s) => ms + s.ms, 0) / saved.reduce((packets, s) => packets + s.packets, 0);
    expect(each, JSON.stringify(saved)).toBeGreaterThan(33);
    expect(each, JSON.stringify(saved)).toBeLessThan(50);
    expect(new Set(saved.map((s) => s.size)).size, JSON.stringify(saved)).toBe(1);
    await expect(inLounge(owner).locator("li.speaking", { hasText: "Erin" })).toBeVisible({ timeout: 30_000 });
    await saves("Standard");
    await expect.poll(async () => (await sound()).size, { timeout: 30_000 }).toBeGreaterThan(FIREFOX ? 350 : 250);
    await expect(inLounge(owner).locator("li.speaking", { hasText: "Erin" })).toBeVisible({ timeout: 30_000 });

    // Ada turns Erin down for herself alone: Erin's voice goes silent on
    // Ada's device and comes back, and Erin's own device is untouched.
    const audibleFor = (page: Page) => () =>
      page.evaluate(() => [...document.querySelectorAll("audio")].filter((audio) => !audio.muted).length);
    const erinMenu = inLounge(owner).getByRole("button", { name: "Erin, volume and more" });
    await erinMenu.click();
    const erinPanel = owner.getByRole("dialog", { name: "Erin, in this call" });
    await expect(erinPanel.getByRole("slider", { name: /Volume/ })).toBeFocused();
    await screen(owner, "14a-call-person");
    await erinPanel.getByRole("checkbox", { name: /Mute for me/ }).check();
    await expect.poll(audibleFor(owner), { timeout: 5_000 }).toBe(0);
    expect(await audibleFor(erin)()).toBe(1);
    await erinPanel.getByRole("checkbox", { name: /Mute for me/ }).uncheck();
    await expect.poll(audibleFor(owner), { timeout: 5_000 }).toBe(1);
    await owner.keyboard.press("Escape");
    await expect(erinPanel).toHaveCount(0);
    await expect(erinMenu).toBeFocused();

    // Ada shows her camera: Erin's browser shows it once the track
    // is sent encrypted by a device the log lets in (callMedia.ts),
    // and Ada sees her own picture.
    await owner.getByRole("button", { name: "Camera" }).click();
    await expect(owner.getByRole("button", { name: "Camera" })).toHaveAttribute("aria-pressed", "true");
    await expect(owner.getByRole("region", { name: "Video" }).getByText("You")).toBeVisible({ timeout: 30_000 });
    const adaOnCamera = erin.getByRole("region", { name: "Video" }).locator("figure", { hasText: "Ada" }).locator("video");
    await expect(adaOnCamera).toBeVisible({ timeout: 30_000 });
    const playing = (video: Locator) => () =>
      video.evaluate(async (video: HTMLVideoElement) => {
        const before = video.currentTime;
        await new Promise((done) => setTimeout(done, 500));
        return video.videoWidth > 0 && video.currentTime > before;
      });
    await expect.poll(playing(adaOnCamera), { timeout: 30_000 }).toBe(true);
    await screen(erin, "15-video");
    await owner.getByRole("button", { name: "Camera" }).click();
    await expect(erin.getByRole("region", { name: "Video" })).toHaveCount(0, { timeout: 30_000 });

    // Ada shares her screen with its sound, on the same terms as her
    // camera: Erin sees it and hears it, and Ada sees what she shares.
    const audible = () =>
      erin.evaluate(() => [...document.querySelectorAll("audio")].filter((audio) => !audio.muted).length);
    expect(await audible()).toBe(1);
    const share = owner.getByRole("button", { name: "Share screen" });
    await share.click();
    if (FIREFOX) {
      // No screen to share where the tests run, and no stand-in for one; what
      // follows compares what Chromium shares.
      await expect(ownerBar).toContainText("Your screen couldn't be shared.");
      return;
    }
    await expect(share).toHaveAttribute("aria-pressed", "true");
    await expect(owner.getByRole("region", { name: "Video" }).getByText("Your screen")).toBeVisible({ timeout: 30_000 });
    const adaScreen = erin.getByRole("region", { name: "Video" }).locator("figure", { hasText: "Ada's screen" }).locator("video");
    await expect.poll(playing(adaScreen), { timeout: 30_000 }).toBe(true);
    await expect.poll(audible, { timeout: 30_000 }).toBe(2);
    await screen(erin, "19-screen-share");
    await share.click();
    await expect(erin.getByRole("region", { name: "Video" })).toHaveCount(0, { timeout: 30_000 });
    await expect.poll(audible, { timeout: 30_000 }).toBe(1);

    // Where the connection breaks as she shares, nothing is wrong with her
    // screen: she is told what happened, and one press shares it, with its
    // sound. Then with the screen's first picture late, which LiveKit waits
    // for a second: only the sound is on its way as the connection breaks.
    for (let i = 0; i < 3; i++) {
      if (i > 0) await owner.evaluate(() => void (HTMLVideoElement.prototype.requestVideoFrameCallback = () => 0));
      breaks = "owner";
      await share.click();
      await expect(ownerBar).toContainText("The call dropped, so your screen isn't shared.", { timeout: 30_000 });
      await expect(ownerBar).toContainText("Connected", { timeout: 30_000 });
      if (i === 0) await screen(owner, "19a-share-dropped");
      await ownerBar.getByRole("button", { name: "Share again" }).click();
      await expect.poll(audible, { timeout: 30_000 }).toBe(2);
      await expect.poll(playing(adaScreen), { timeout: 30_000 }).toBe(true);
      await expect(ownerBar.getByRole("alert")).toHaveCount(0);
      await share.click();
      await expect.poll(audible, { timeout: 30_000 }).toBe(1);
      await expect(erin.getByRole("region", { name: "Video" })).toHaveCount(0, { timeout: 30_000 });
    }

    // The call server never holds a frame key: none of the keys either
    // browser gave LiveKit is anywhere in the LiveKit server's memory, as
    // bytes, hex, base64 or base64url, though its own API secret is.
    const frameKeys = [owner, erin].flatMap((page) => page.evaluate(() => (globalThis as { __frameKeys?: string[] }).__frameKeys ?? []));
    const keys = [...new Set((await Promise.all(frameKeys)).flat())].map((hex) => Buffer.from(hex, "hex"));
    expect(keys.length).toBeGreaterThanOrEqual(4);
    const forms = keys.flatMap((key) => [key, ...(["hex", "base64", "base64url"] as const).map((form) => Buffer.from(key.toString(form)))]);
    const [secret, ...held] = await inLiveKitMemory(liveKit, [Buffer.from("e2e-livekit-secret-of-at-least-32-characters"), ...forms]);
    expect(secret).toBe(true);
    expect(held.filter(Boolean)).toHaveLength(0);

    // A call server's unencrypted track: LiveKit would play a track
    // marked unencrypted without decrypting it, so whatever the server
    // sent would show and sound as Ada. Erin is warned and shown and
    // played nothing of Ada's.
    unmark = true;
    await owner.getByRole("button", { name: "Camera" }).click();
    await share.click();
    await expect(erin.getByRole("region", { name: "Call" })).toContainText("Someone in this call isn't encrypting what they send.", {
      timeout: 30_000,
    });
    await expect.poll(audible, { timeout: 5_000 }).toBe(0);
    // Erin's browser still decrypts Ada's camera with the call's keys, so
    // a frame the server makes up, not sealed with them, would be dropped:
    // the frames go on decoding, which frames passed on undecrypted don't.
    const decoded = () =>
      erin.evaluate(async () => {
        let frames = 0;
        for (const peer of (globalThis as { __peers?: RTCPeerConnection[] }).__peers ?? []) {
          (await peer.getStats()).forEach((entry: { type: string; kind?: string; framesDecoded?: number }) => {
            if (entry.type === "inbound-rtp" && entry.kind === "video") frames += entry.framesDecoded ?? 0;
          });
        }
        return frames;
      });
    const before = await decoded();
    await expect.poll(async () => (await decoded()) - before, { timeout: 15_000 }).toBeGreaterThan(30);
    // Ada's screen sound reaches Erin's page too, and stays as silent as
    // her voice.
    await expect.poll(() => erin.evaluate(() => document.querySelectorAll("audio").length), { timeout: 30_000 }).toBe(2);
    for (let i = 0; i < 10; i++) {
      await expect(erin.getByRole("region", { name: "Video" })).toHaveCount(0);
      expect(await audible()).toBe(0);
      await expect(inLounge(erin).locator("li.speaking", { hasText: "Ada" })).toHaveCount(0);
      await erin.waitForTimeout(500);
    }
    unmark = false;
    await owner.getByRole("button", { name: "Camera" }).click();
    await share.click();
    await expect(owner.getByRole("button", { name: "Camera" })).toHaveAttribute("aria-pressed", "false");

    // Erin may no longer join calls, but a hostile server leaves her in the call's
    // room, and her device never hears of the change. The owner's app
    // gives her no key any more and opens none of hers, so from then on neither
    // browser can decrypt the other's audio.
    expect(await undecoded(owner)).toBeLessThan(0.1);
    expect(await undecoded(erin)).toBeLessThan(0.1);
    await hostileCalls(liveKitApi, true);
    const gateway = () => gatewayOf(erin);
    await gateway().evaluate(() => {
      (globalThis as unknown as { __gateway: { cut: boolean } }).__gateway.cut = true;
    });
    const connect = async (setting: "Deny" | "Default") => {
      await owner.getByRole("button", { name: "Edit Lounge" }).click();
      await owner.getByRole("button", { name: "Permissions", exact: true }).click();
      if (setting === "Deny") {
        await owner.getByLabel("Add a role or member").selectOption({ label: "Moderator" });
        await owner.getByRole("button", { name: "Add", exact: true }).click();
      }
      await owner.getByRole("button", { name: "Permissions of Moderator" }).click();
      await owner.getByRole("radiogroup", { name: "Join calls for Moderator" }).getByText(setting).click();
      await owner.getByRole("button", { name: "Close" }).click();
    };
    await connect("Deny");
    const erinIsOut = ownerBar.getByText("Your sound doesn't go to Erin, who can't be in this call.");
    await expect(erinIsOut).toBeVisible({ timeout: 30_000 });
    await expect(inLounge(erin).getByRole("listitem")).toHaveCount(2);
    await expect.poll(() => undecoded(owner), { timeout: 20_000, intervals: [0] }).toBeGreaterThan(0.9);
    await expect.poll(() => undecoded(erin), { timeout: 20_000, intervals: [0] }).toBeGreaterThan(0.9);
    // And it stays so, with Erin still in the room.
    expect(await undecoded(owner)).toBeGreaterThan(0.9);
    expect(await undecoded(erin)).toBeGreaterThan(0.9);
    await expect(erinIsOut).toBeVisible();
    await erin.getByRole("button", { name: "Leave call" }).click();
    await expect(erin.getByRole("region", { name: "Call" })).toHaveCount(0);
    await hostileCalls(liveKitApi, false);
    await gateway().evaluate(() => {
      (globalThis as unknown as { __gateway: { release(): void } }).__gateway.release();
    });
    await expect(inLounge(owner).getByRole("listitem")).toHaveCount(1, { timeout: 30_000 });
    // Back in touch, her device learns she may no longer join.
    await expect(erin.getByRole("button", { name: "Join Lounge" })).toBeDisabled({ timeout: 30_000 });
    await connect("Default");
    // Her connection breaks as her microphone starts: she isn't left muted.
    breaks = "erin";
    await erin.getByRole("button", { name: "Join Lounge" }).click();
    await expect(erin.getByRole("region", { name: "Call" })).toContainText("Connected", { timeout: 30_000 });
    await expect(inLounge(owner).locator("li.speaking", { hasText: "Erin" })).toBeVisible({ timeout: 30_000 });
    expect(breaks).toBe(null);
    await expect(erin.getByRole("button", { name: "Mute" })).toHaveAttribute("aria-pressed", "false");

    // Deafened, Erin plays nothing and is muted too; undeafened, her
    // microphone is back as it was.
    await erin.getByRole("button", { name: "Deafen" }).click();
    await expect(erin.getByRole("button", { name: "Mute" })).toHaveAttribute("aria-pressed", "true");
    await erin.getByRole("button", { name: "Deafen" }).click();
    await expect(erin.getByRole("button", { name: "Mute" })).toHaveAttribute("aria-pressed", "false");

    // Erin leaves.
    await erin.getByRole("button", { name: "Leave call" }).click();
    await expect(erin.getByRole("region", { name: "Call" })).toHaveCount(0);
    await expect(inLounge(owner).getByRole("listitem")).toHaveCount(1, { timeout: 30_000 });
    await owner.getByRole("button", { name: "Leave call" }).click();
    await expect(inLounge(erin)).toHaveCount(0, { timeout: 30_000 });
  });

  test("the voice settings choose devices and test the microphone", async () => {
    await settingsOf(erin, "Voice and video");
    const voiceSettings = erin.getByRole("dialog", { name: "Settings" });
    await voiceSettings.getByRole("button", { name: "Choose devices…" }).click();
    await expect(voiceSettings.getByLabel("Microphone", { exact: true })).toBeVisible();
    await voiceSettings.getByRole("button", { name: "Test microphone" }).click();
    // Without a sound device Firefox's AudioContext, which measures it, never starts.
    if (!FIREFOX)
      await expect
        .poll(() => voiceSettings.getByRole("meter", { name: "Microphone level" }).getAttribute("aria-valuenow"), { timeout: 10_000 })
        .not.toBe("0");
    await screen(erin, "14b-voice-settings");
    await voiceSettings.getByRole("button", { name: "Stop test" }).click();

    // Settings closed while the browser is still opening the microphone:
    // once it opens, it is let go at once, not left capturing.
    await erin.evaluate(() => {
      const devices = navigator.mediaDevices;
      const open = devices.getUserMedia.bind(devices);
      const held = globalThis as unknown as { __release?: () => void; __opened?: MediaStream };
      devices.getUserMedia = (constraints) => {
        devices.getUserMedia = open;
        return new Promise((resolve, reject) => {
          held.__release = () =>
            open(constraints).then((stream) => {
              held.__opened = stream;
              resolve(stream);
            }, reject);
        });
      };
    });
    await voiceSettings.getByRole("button", { name: "Test microphone" }).click();
    await voiceSettings.getByRole("button", { name: "Close" }).click();
    await expect(voiceSettings).toHaveCount(0);
    await erin.evaluate(() => (globalThis as unknown as { __release: () => void }).__release());
    await expect
      .poll(() =>
        erin.evaluate(() => {
          const opened = (globalThis as unknown as { __opened?: MediaStream }).__opened;
          return opened?.getTracks().map((track) => track.readyState);
        }),
      )
      .toEqual(["ended"]);
  });
});

test("an account moves its home to a server whose community it belongs to, from a page opened with its old home down", async ({
  browser,
}) => {
  test.setTimeout(180_000);
  // Ana's home is a second server this test starts and stops.
  const portC = PORT + 2;
  const domainC = "c.localhost";
  const originC = `http://${domainC}:${portC}`;
  const dbC = `${DB}_c`;
  const club = await bookClub(browser, 235, "ana", [{ domain: domainC, port: portC }]);
  freshDatabase(dbC);
  const startC = () => startServer(dbC, domainC, portC, club.peers);
  const served = (origin: string) => servedDocument(origin, "ana");
  let serverC = await startC();
  try {
    // Ana founds a community at her home, with the app kept by the
    // browser, and joins Book club on the first server.
    const context = await browser.newContext({ serviceWorkers: "allow" });
    const ana = await context.newPage();
    await ana.goto(setupLink(dbC, domainC, originC));
    await ana.getByLabel("Community name").fill("Chess club");
    await ana.getByLabel("What should people call you?").fill("Ana");
    await ana.getByLabel("Choose a password").fill("correct horse battery");
    await ana.getByRole("button", { name: "Create community" }).click();
    await expect(ana.getByRole("heading", { name: "Chess club" })).toBeVisible({ timeout: 30_000 });
    const anaCode = await keptCode(ana);
    await expect
      .poll(() => ana.evaluate(() => navigator.serviceWorker.controller !== null), { timeout: 30_000 })
      .toBe(true);
    const rail = ana.getByRole("navigation", { name: "Servers" });
    await rail.getByRole("button", { name: "Add a server" }).click();
    await ana.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(club.invite);
    await ana.getByRole("dialog", { name: "Add a server" }).getByRole("button", { name: "Continue" }).click();
    await ana.getByRole("dialog", { name: "Join Book club" }).getByRole("button", { name: "Join Book club" }).click();
    await expect(ana.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await saidBefore(ana, "the club starts here");
    await send(ana, "ana says hi");
    await expect(log(ana).getByText("ana says hi")).toBeVisible({ timeout: 30_000 });
    // Stored at Book club's server before the page reloads below: a text
    // still sending is shown at once, and the reload can cut it short.
    await expect(log(ana).locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });

    // Her home goes down; the app still opens there, from what the
    // browser kept, and the move starts from it.
    await stop(serverC);
    await ana.reload();
    await rail.getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    await expect(await settingsOf(ana, "Account")).toContainText("ana@c.localhost");
    await ana.getByRole("button", { name: "Move home…" }).click();
    const dialog = ana.getByRole("dialog", { name: "Move home" });
    const moving = await moveHome(dialog);
    await expect(moving.getByRole("heading", { name: "Make localhost your home" })).toBeVisible({ timeout: 30_000 });
    await expect(moving.getByText("ana@c.localhost moves here from c.localhost")).toBeVisible();
    await screen(moving, "20-move-here");
    await moving.getByLabel("Choose a password").fill("correct horse battery staple");
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    expect(new URL(moving.url()).pathname).toBe("/");

    // The page that handed the account over takes the moved document.
    await expect(dialog.getByRole("status")).toContainText("It's ana@localhost now.", { timeout: 30_000 });
    await dialog.getByRole("button", { name: "Done" }).click();
    await closeSettings(ana);

    // The new home's device reads what was said before and talks; Book
    // club's log names Ana's new address.
    await expect(log(moving).getByText("ana says hi")).toBeVisible({ timeout: 60_000 });
    await send(moving, "moved in");
    await rail.getByRole("button", { name: /^Book club/ }).click();
    await expect(log(ana).getByText("moved in")).toBeVisible({ timeout: 60_000 });
    await expect(
      moving.getByRole("complementary", { name: "Members" }).locator('button[title="ana@localhost"]'),
    ).toBeVisible({ timeout: 30_000 });

    // Back up, the old home is given the moved document when the page
    // that kept it signs in there, and serves it.
    // The new home's page is closed first, so only the old page, the
    // device left at the old home, can tell it.
    await moving.close();
    serverC = await startC();
    const moved = await served(club.origin);
    await ana.reload();
    await ana.getByRole("button", { name: "Tell it…" }).click({ timeout: 60_000 });
    const telling = ana.getByRole("dialog", { name: /^Tell .* that you moved$/ });
    await telling.getByLabel("Your password").fill("correct horse battery");
    await telling.getByRole("button", { name: "Tell it", exact: true }).click();
    await expect.poll(() => served(`http://127.0.0.1:${portC}`), { timeout: 30_000 }).toBe(moved);
    await context.close();

    // Signing in at the old home moves the account back: it serves a
    // document naming it again.
    const back = await browser.newContext();
    const again = await back.newPage();
    await again.goto(originC);
    await expect(again.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    await again.getByLabel("Your name here").fill("ana");
    await again.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(again, anaCode);
    await again.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(again.getByRole("heading", { name: "Chess club" })).toBeVisible({ timeout: 30_000 });
    const naming = async () => Buffer.from(await served(`http://127.0.0.1:${portC}`), "base64").includes("ana@c.localhost");
    await expect.poll(naming, { timeout: 30_000 }).toBe(true);
    await back.close();
  } finally {
    await club.end();
    await stop(serverC);
  }
});

test("a device that missed a move removes another device at the old home, and both changes stand", async ({ browser }) => {
  test.setTimeout(240_000);
  // Eve's home is a second server this test starts and stops.
  const portE = PORT + 3;
  const domainE = "e.localhost";
  const originE = `http://${domainE}:${portE}`;
  const dbE = `${DB}_e`;
  const club = await bookClub(browser, 236, "eve", [{ domain: domainE, port: portE }]);
  freshDatabase(dbE);
  // The test's own lookups don't resolve the second server's name.
  const atE = `http://127.0.0.1:${portE}`;
  const served = (origin: string) => servedDocument(origin, "eve");
  const document = async (origin: string) => Buffer.from(await served(origin), "base64").toString("latin1");
  let serverE = await startServer(dbE, domainE, portE, club.peers);
  try {
    // Eve founds Rook club at her home, with the app kept by the
    // browser, and joins Book club on the first server.
    const context = await browser.newContext({ serviceWorkers: "allow" });
    const eve = await context.newPage();
    await eve.goto(setupLink(dbE, domainE, originE));
    await eve.getByLabel("Community name").fill("Rook club");
    await eve.getByLabel("What should people call you?").fill("Eve");
    await eve.getByLabel("Choose a password").fill("correct horse battery");
    await eve.getByRole("button", { name: "Create community" }).click();
    await expect(eve.getByRole("heading", { name: "Rook club" })).toBeVisible({ timeout: 30_000 });
    await expect
      .poll(() => eve.evaluate(() => navigator.serviceWorker.controller !== null), { timeout: 30_000 })
      .toBe(true);
    // The move reaches the laptop through Book club's log, which names
    // only members' identities that joined by them: Eve joins with hers,
    // as before communities away from home had member keys.
    const rail = eve.getByRole("navigation", { name: "Servers" });
    await joinsByIdentity(eve, club.invite);
    await rail.getByRole("button", { name: /^Book club/ }).click({ timeout: 30_000 });
    await expect(eve.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });

    // Her laptop signs in at her home too, then goes off.
    const laptopContext = await browser.newContext();
    let laptop = await laptopContext.newPage();
    await laptop.goto(originE);
    await expect(laptop.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    await laptop.getByLabel("Your name here").fill("eve");
    await laptop.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(laptop, await keptCode(eve));
    await laptop.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(laptop.getByRole("heading", { name: "Rook club" })).toBeVisible({ timeout: 30_000 });
    const devices = await settingsOf(laptop, "Devices");
    await expect(devicesIn(devices)).toHaveCount(2, { timeout: 30_000 });
    await laptop.close();

    // Her home goes down and she moves it to the first server.
    await stop(serverE);
    await eve.reload();
    await settingsOf(eve, "Account");
    await eve.getByRole("button", { name: "Move home…" }).click();
    const dialog = eve.getByRole("dialog", { name: "Move home" });
    const moving = await moveHome(dialog);
    await expect(moving.getByRole("heading", { name: "Make localhost your home" })).toBeVisible({ timeout: 30_000 });
    await moving.getByLabel("Choose a password").fill("correct horse battery staple");
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(dialog.getByRole("status")).toContainText("It's eve@localhost now.", { timeout: 30_000 });
    await expect
      .poll(() => document(club.origin), { timeout: 30_000 })
      .toContain("eve@localhost");
    await moving.close();
    await eve.close();

    // Her home comes back, knowing nothing of the move. The laptop,
    // which can't reach the first server, still holds her old document
    // and removes the browser she moved from.
    serverE = await startServer(dbE, domainE, portE, club.peers);
    laptop = await laptopContext.newPage();
    reloadsAgain(laptop);
    await cuttable(laptop, [`//localhost:${club.port}/`]);
    await laptop.goto(originE);
    await expect(laptop.getByRole("heading", { name: "Rook club" })).toBeVisible({ timeout: 30_000 });
    await expect(await settingsOf(laptop, "Account")).toContainText("eve@e.localhost");
    await closeSettings(laptop);
    const left = await settingsOf(laptop, "Devices");
    await expect(devicesIn(left)).toHaveCount(2, { timeout: 30_000 });
    await left.getByRole("button", { name: /^Remove/ }).click();
    await signOutEarlier(laptop);
    // The browser was on the account before the laptop, so it's only
    // signed out, and stays shown as that.
    const listed = devicesIn(left).filter({ hasNotText: "Signed out." });
    await expect(listed).toHaveCount(1, { timeout: 30_000 });
    await expect.poll(() => document(atE), { timeout: 30_000 }).toContain("eve@e.localhost");
    const removal = await served(atE);

    // Back in reach of the first server, the laptop meets the move in
    // Book club's log at the same version as its removal: the move
    // stands, and the removal is made again on top of it.
    await laptop.unroute(ENGINE_WORKER);
    await laptop.reload();
    // Only a device that is signed in tells her home of a move, so the
    // laptop asks before it follows what a log says.
    const asked = laptop.getByRole("region", { name: "Did you move your account?" });
    await expect(asked).toContainText("Did you move your account to eve@localhost?", { timeout: 60_000 });
    await expect(laptop.locator("footer.me")).toContainText("eve@e.localhost");
    await asked.getByRole("button", { name: "I moved it" }).click();
    await expect(await settingsOf(laptop, "Account")).toContainText("eve@localhost", { timeout: 60_000 });
    await closeSettings(laptop);
    await settingsOf(laptop, "Devices");
    await expect(listed).toHaveCount(2, { timeout: 30_000 });
    await closeSettings(laptop);
    // Her old home takes no move from the laptop, as the browser was on
    // the account before it, and the laptop says so.
    await expect(laptop.getByRole("region", { name: "Your account moved" })).toContainText("That server doesn't know", {
      timeout: 60_000,
    });
    expect(await served(atE)).toBe(removal);
    // Book club's log, on the new home, carries the merged document,
    // before any device at the new home could have put it there.
    const { document: kept } = JSON.parse((await keptAccount(laptop)).identity as string) as { document: string };
    const merged = Buffer.from(kept, "base64url").toString("hex");
    const logged = () =>
      execFileSync("psql", [
        databaseUrl(club.db),
        "-tAc",
        `SELECT count(*) FROM governance_log WHERE position('\\x${merged}'::bytea IN entry) > 0`,
      ])
        .toString()
        .trim();
    await expect.poll(logged, { timeout: 30_000 }).toBe("1");

    // The page at the new home takes it too, and her new home serves it.
    const here = await context.newPage();
    await here.goto(club.origin);
    await expect(devicesIn(await settingsOf(here, "Devices"))).toHaveCount(2, {
      timeout: 60_000,
    });
    await here.reload();
    await expect.poll(() => served(club.origin), { timeout: 30_000 }).toBe(Buffer.from(merged, "hex").toString("base64"));
    await context.close();
    await laptopContext.close();
  } finally {
    await club.end();
    await stop(serverE);
  }
});

test("friends reach an account that moved home, its group on the gone home starts again, and a device left there points to the new one", async ({
  browser,
}) => {
  test.setTimeout(300_000);
  // Uma's home is a second server this test starts and stops.
  const portM = PORT + 4;
  const domainM = "m.localhost";
  const originM = `http://${domainM}:${portM}`;
  const dbM = `${DB}_m`;
  const club = await bookClub(browser, 237, "uma", [{ domain: domainM, port: portM }]);
  freshDatabase(dbM);
  const toHome = (page: Page) =>
    page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
  const friendsOf = async (page: Page) => {
    await toHome(page);
    await page.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    return page.getByRole("region", { name: "Your friends" });
  };
  const signIn = async (page: Page, origin: string, password: string, code: string) => {
    await page.goto(origin);
    await expect(page.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    await page.getByLabel("Your name here").fill("uma");
    await page.getByRole("textbox", { name: "Password" }).fill(password);
    await signInCode(page, code);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
  };
  const directOn = (db: string) =>
    Number(execFileSync("psql", [databaseUrl(db), "-tAc", "SELECT count(*) FROM spaces WHERE kind = 1 AND NOT replica"]).toString().trim());
  let serverM = await startServer(dbM, domainM, portM, club.peers);
  try {
    // Uma founds Moss club at her home and joins Book club on the first
    // server, whose names her browser reaches at their ports.
    const context = await browser.newContext();
    await context.route(
      (url) => url.host === "localhost",
      (route) => route.continue({ url: route.request().url().replace("http://localhost/", `${club.origin}/`) }),
    );
    // Each of her pages' engines can have its clock set off.
    await cuttable(context);
    const uma = await context.newPage();
    await uma.goto(setupLink(dbM, domainM, originM));
    await uma.getByLabel("Community name").fill("Moss club");
    await uma.getByLabel("What should people call you?").fill("Uma");
    await uma.getByLabel("Choose a password").fill("correct horse battery");
    await uma.getByRole("button", { name: "Create community" }).click();
    await expect(uma.getByRole("heading", { name: "Moss club" })).toBeVisible({ timeout: 30_000 });
    const rail = uma.getByRole("navigation", { name: "Servers" });
    await rail.getByRole("button", { name: "Add a server" }).click();
    await uma.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(club.invite);
    await uma.getByRole("dialog", { name: "Add a server" }).getByRole("button", { name: "Continue" }).click();
    await uma.getByRole("dialog", { name: "Join Book club" }).getByRole("button", { name: "Join Book club" }).click();
    await expect(uma.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });

    // Her laptop signs in at her home too, then goes off.
    const laptopContext = await browser.newContext();
    await laptopContext.route(
      (url) => url.host === domainM,
      (route) => route.continue({ url: route.request().url().replace(`http://${domainM}/`, `${originM}/`) }),
    );
    await laptopContext.route(
      (url) => url.host === "localhost",
      (route) => route.continue({ url: route.request().url().replace("http://localhost/", `${club.origin}/`) }),
    );
    let laptop = await laptopContext.newPage();
    await signIn(laptop, originM, "correct horse battery", await keptCode(uma));
    await expect(laptop.getByRole("heading", { name: "Moss club" })).toBeVisible({ timeout: 30_000 });
    // Her page knows of the laptop before it goes off, as a move starts
    // from the newest document.
    await friendsOf(uma);
    await expect(devicesIn(await settingsOf(uma, "Devices"))).toHaveCount(2, { timeout: 30_000 });
    await closeSettings(uma);
    await laptop.close();

    // Fay and Gus, at home on the first server, become her friends: Uma
    // asks Fay, so their conversation is on Fay's server; Gus asks Uma,
    // so theirs is on Uma's.
    const join = async (name: string) => {
      const { page } = await person(browser);
      await page.goto(club.invite);
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByRole("button", { name: "Use a passkey instead" }).click();
      await page.getByRole("button", { name: "Join Book club" }).click();
      await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
      await page.context().route(
        (url) => url.host === domainM,
        (route) => route.continue({ url: route.request().url().replace(`http://${domainM}/`, `${originM}/`) }),
      );
      await page.context().route(
        (url) => url.host === "localhost",
        (route) => route.continue({ url: route.request().url().replace("http://localhost/", `${club.origin}/`) }),
      );
      return page;
    };
    const fay = await join("Fay");
    const gus = await join("Gus");
    const directBefore = directOn(club.db);
    const ask = async (from: Page, to: Page, address: string) => {
      await toHome(from);
      await from.getByLabel("Add a friend by their address").fill(address);
      await from.getByRole("button", { name: "Send request" }).click();
      await toHome(to);
      await to.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
      await to.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    };
    await ask(uma, fay, "fay@localhost");
    await ask(gus, uma, "uma@m.localhost");
    const umaFriends = await friendsOf(uma);
    await expect(umaFriends.getByRole("button", { name: "Message" })).toHaveCount(2, { timeout: 60_000 });
    await expect.poll(() => directOn(club.db), { timeout: 30_000 }).toBe(directBefore + 1);
    await expect.poll(() => directOn(dbM), { timeout: 30_000 }).toBe(1);
    // And a group of the three, on her home.
    await toHome(uma);
    await uma.getByRole("button", { name: "Start a group" }).click();
    const mossTalk = uma.getByRole("dialog", { name: "Start a group" });
    await mossTalk.getByLabel("Group name").fill("Moss talk");
    await mossTalk.getByLabel("Fay").check();
    await mossTalk.getByLabel("Gus").check();
    await mossTalk.getByRole("button", { name: "Start group" }).click();
    await expect(mossTalk).toHaveCount(0, { timeout: 30_000 });
    const chatsOf = (page: Page) => page.getByRole("navigation", { name: "Conversations" });
    await toHome(fay);
    // The invite carries no name: Fay learns it from the first message
    // she can open, sent once she has joined.
    await expect
      .poll(
        async () => {
          await uma.getByRole("textbox", { name: "Message Moss talk" }).fill("moss before the move");
          await uma.getByRole("textbox", { name: "Message Moss talk" }).press("Enter");
          return chatsOf(fay).getByRole("button", { name: /^Moss talk/ }).isVisible();
        },
        { timeout: 90_000, intervals: [5_000] },
      )
      .toBe(true);
    await chatsOf(fay).getByRole("button", { name: /^Moss talk/ }).click();
    await expect(fay.getByRole("log", { name: "Messages in Moss talk" }).getByText("moss before the move").first()).toBeVisible({
      timeout: 30_000,
    });
    // Gus writes in their direct conversation, on her home.
    await toHome(gus);
    await chatsOf(gus).getByRole("button", { name: /^Uma/ }).click({ timeout: 60_000 });
    await gus.getByRole("textbox", { name: "Message Uma" }).fill("gus before the move");
    await gus.getByRole("textbox", { name: "Message Uma" }).press("Enter");
    await expect(gus.getByRole("log", { name: "Messages in Uma" }).getByText("gus before the move")).toBeVisible({
      timeout: 30_000,
    });
    await friendsOf(uma);

    // Her new home's vault listing at first hides the friends list, as
    // a failed read would, so nothing the old home hosted is judged on
    // a list that didn't arrive.
    let hideFriends = true;
    await context.route(
      (url) => url.hostname === "localhost" && url.pathname === "/v1/account/vault",
      async (route) => {
        if (!hideFriends || route.request().method() !== "GET") return route.fallback();
        const response = await route.fetch({ url: route.request().url().replace("http://localhost/", `${club.origin}/`) });
        const body = (await response.json()) as { items: { item: string; ciphertext: string }[] };
        for (const i of body.items) if (i.item === "friends") i.ciphertext = "AAAA";
        return route.fulfill({ response, json: body });
      },
    );

    // Uma moves home to the first server.
    await settingsOf(uma, "Account");
    await uma.getByRole("button", { name: "Move home…" }).click();
    const dialog = uma.getByRole("dialog", { name: "Move home" });
    const moving = await moveHome(dialog);
    await expect(moving.getByRole("heading", { name: "Make localhost your home" })).toBeVisible({ timeout: 30_000 });
    await moving.getByLabel("Choose a password").fill("correct horse battery staple");
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Book club" })).toBeVisible({ timeout: 30_000 });
    await expect(dialog.getByRole("status")).toContainText("It's uma@localhost now.", { timeout: 30_000 });
    await dialog.getByRole("button", { name: "Done" }).click();
    await closeSettings(uma);
    // The page left at her old home starts nothing there any more.
    await expect(uma.getByRole("region", { name: "Your account moved" })).toBeVisible({ timeout: 30_000 });
    await uma.getByRole("button", { name: "Start a group" }).click();
    const leftBehind = uma.getByRole("dialog", { name: "Start a group" });
    await leftBehind.getByLabel("Group name").fill("Left behind");
    await leftBehind.getByLabel("Fay").check();
    await leftBehind.getByRole("button", { name: "Start group" }).click();
    await expect(leftBehind.getByRole("alert")).toContainText("Your account moved to uma@localhost.");
    await leftBehind.getByRole("button", { name: "Close" }).click();

    // The old home's direct conversation with Gus stays while her
    // friends list hasn't arrived, and is replaced once it has.
    await toHome(moving);
    await expect(chatsOf(moving).getByRole("button", { name: /^Moss talk/ })).toBeVisible({ timeout: 60_000 });
    await expect(chatsOf(moving).getByRole("button", { name: /^(Fay|Gus)/ })).toHaveCount(2);
    hideFriends = false;
    await moving.reload();

    // The laptop, opened at her old home, says where she went and signs
    // in there, finding her servers.
    laptop = await laptopContext.newPage();
    await laptop.goto(originM);
    const banner = laptop.getByRole("region", { name: "Your account moved" });
    await expect(banner).toContainText("Your account moved to uma@localhost.", { timeout: 60_000 });
    await banner.getByRole("button", { name: "Sign in there" }).click();
    await expect(laptop).toHaveURL(`${club.origin}/`);
    await signIn(laptop, club.origin, "correct horse battery staple", await keptCode(moving));
    const laptopRail = laptop.getByRole("navigation", { name: "Servers" });
    await expect(laptopRail.getByRole("button", { name: /^Book club/ })).toBeVisible({ timeout: 30_000 });
    await expect(laptopRail.getByRole("button", { name: /^Moss club/ })).toBeVisible({ timeout: 30_000 });
    // It reads Moss talk there, so keeps what it read.
    await toHome(laptop);
    await chatsOf(laptop).getByRole("button", { name: /^Moss talk/ }).click({ timeout: 60_000 });
    await expect(laptop.getByRole("log", { name: "Messages in Moss talk" }).getByText("moss before the move").first()).toBeVisible({
      timeout: 60_000,
    });

    // Fay, who shares conversations with her but has had nothing from
    // her new home yet, learns her new address from their logs.
    await expect(await friendsOf(fay)).toContainText("uma@localhost", { timeout: 60_000 });

    // Her new page reads her direct conversation with Gus, which her old
    // home hosts and her move replaced, so it keeps what it read of it
    // once that home is gone.
    await toHome(moving);
    await chatsOf(moving).getByRole("button", { name: /^Gus(, [A-Z][a-z ]+)?, replaced/ }).click({ timeout: 60_000 });
    await expect(moving.getByRole("log", { name: "Messages in Gus" }).getByText("gus before the move")).toBeVisible({
      timeout: 60_000,
    });

    // Her old home goes down, and stays down a week (her new page's
    // clock is set back while it goes, so it was lost a week ago): the
    // group it hosted is shown as gone, and starts again on her new
    // home with the same friends.
    await toHome(moving);
    await chatsOf(moving).getByRole("button", { name: /^Moss talk/ }).click({ timeout: 60_000 });
    await expect(moving.getByRole("log", { name: "Messages in Moss talk" }).getByText("moss before the move").first()).toBeVisible({
      timeout: 30_000,
    });
    const oldMoss = `${domainM}:${portM}/${execFileSync("psql", [databaseUrl(dbM), "-tAc", "SELECT id FROM spaces WHERE kind = 2"]).toString().trim()}`;
    // Shown before it is stored, and only her device has it from here on.
    await expect.poll(() => keptMessages(moving, oldMoss), { timeout: 30_000 }).toBeGreaterThan(0);
    const reconnecting = moving.getByText(/^(You're offline\.|Connecting…)/);
    await expect(reconnecting).toHaveCount(0, { timeout: 30_000 });
    const skew = (ms: number) =>
      gatewayOf(moving).evaluate((ms) => {
        (globalThis as unknown as { __gateway: { skew: number } }).__gateway.skew = ms;
      }, ms);
    await skew(-8 * 24 * 3600 * 1000);
    await uma.close();
    await stop(serverM);
    await expect(reconnecting).toBeVisible({ timeout: 30_000 });
    await skew(0);
    // Reopened, it still counts from when the server was first lost.
    await moving.reload();
    await toHome(moving);
    await chatsOf(moving).getByRole("button", { name: /^Moss talk/ }).click({ timeout: 60_000 });
    const gone = moving.getByRole("region", { name: "This conversation's server is gone" });
    await expect(gone).toBeVisible({ timeout: 60_000 });
    await gone.getByRole("button", { name: "Start a new group" }).click();
    await expect(moving.getByRole("log", { name: "Messages in Moss talk" }).getByText("Say hello!")).toBeVisible({
      timeout: 60_000,
    });
    await expect(gone).toHaveCount(0);
    // Fay learns the new group's name from its first message she opens.
    await expect
      .poll(
        async () => {
          await moving.getByRole("textbox", { name: "Message Moss talk" }).fill("moss, started again");
          await moving.getByRole("textbox", { name: "Message Moss talk" }).press("Enter");
          return chatsOf(fay).getByRole("button", { name: /^Moss talk/ }).count();
        },
        { timeout: 90_000, intervals: [5_000] },
      )
      .toBe(2);
    // The old group stays listed, read-only, with what this device kept
    // of it, across a reload too.
    const replaced = moving.getByRole("region", { name: "This conversation was replaced" });
    for (const reload of [false, true]) {
      if (reload) {
        await moving.reload();
        await toHome(moving);
      }
      await chatsOf(moving).getByRole("button", { name: /^Moss talk, replaced/ }).click({ timeout: 60_000 });
      await expect(moving.getByRole("log", { name: "Messages in Moss talk" }).getByText("moss before the move").first()).toBeVisible({
        timeout: 30_000,
      });
      await expect(replaced).toBeVisible();
      await expect(moving.getByRole("textbox", { name: "Message Moss talk" })).toBeDisabled();
      await expect(chatsOf(moving).getByRole("button", { name: /^Moss talk/ })).toHaveCount(2);
    }
    // Her laptop, which read it too, lists it the same way.
    await laptop.reload();
    await toHome(laptop);
    await expect(chatsOf(laptop).getByRole("button", { name: /^Moss talk, replaced/ })).toBeVisible({ timeout: 60_000 });
    expect(await keptMessages(laptop, oldMoss)).toBeGreaterThan(0);
    // Removed, it goes from the list, and what each of her devices kept
    // of it is deleted.
    await replaced.getByRole("button", { name: "Remove from list" }).click();
    await agree(moving);
    await expect(chatsOf(moving).getByRole("button", { name: /^Moss talk/ })).toHaveCount(1, { timeout: 30_000 });
    await expect.poll(() => keptMessages(moving, oldMoss), { timeout: 30_000 }).toBe(0);
    await expect
      .poll(
        async () => {
          await laptop.reload();
          await toHome(laptop);
          return keptMessages(laptop, oldMoss);
        },
        { timeout: 60_000 },
      )
      .toBe(0);
    await expect(chatsOf(laptop).getByRole("button", { name: /^Moss talk/ })).toHaveCount(1);
    await laptopContext.close();

    // Gus's conversation with her, which her old home hosted, starts
    // again on her new home, and they talk there.
    await expect(await friendsOf(gus)).toContainText("uma@localhost", { timeout: 60_000 });
    await expect.poll(() => directOn(club.db), { timeout: 30_000 }).toBe(directBefore + 2);
    await gus.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click();
    await expect(gus.getByRole("log", { name: "Messages in Uma" }).getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    await gus.getByRole("textbox", { name: "Message Uma" }).fill("found you");
    await gus.getByRole("textbox", { name: "Message Uma" }).press("Enter");
    await toHome(moving);
    await chatsOf(moving).getByRole("button", { name: /^Gus(, [A-Z][a-z ]+)?(, \d+ unread messages?)?$/ }).click({ timeout: 60_000 });
    await expect(moving.getByRole("log", { name: "Messages in Gus" }).getByText("found you")).toBeVisible({ timeout: 30_000 });
    // The new conversation replaced the old one on both sides, which
    // each still reads from what it kept.
    for (const [page, name] of [
      [gus, "Uma"],
      [moving, "Gus"],
    ] as const) {
      await expect(chatsOf(page).getByRole("button", { name: new RegExp(`^(${name}|chat)`) })).toHaveCount(2);
      await chatsOf(page).getByRole("button", { name: new RegExp(`^${name}(, [A-Z][a-z ]+)?, replaced`) }).click();
      await expect(page.getByRole("log", { name: `Messages in ${name}` }).getByText("gus before the move")).toBeVisible({
        timeout: 30_000,
      });
      await expect(page.getByRole("log", { name: `Messages in ${name}` }).getByText("found you")).toHaveCount(0);
      await expect(page.getByRole("region", { name: "This conversation was replaced" })).toBeVisible();
    }

    // Her new home takes Fay's invite, as it lets every friend reach her.
    await friendsOf(fay);
    await fay.getByRole("button", { name: "Start a group" }).click();
    const group = fay.getByRole("dialog", { name: "Start a group" });
    await group.getByLabel("Group name").fill("Moving day");
    await group.getByLabel("Uma").check();
    await group.getByRole("button", { name: "Start group" }).click();
    await expect(group).toHaveCount(0, { timeout: 30_000 });
    // Uma learns its name from its first message she opens.
    await expect
      .poll(
        async () => {
          await fay.getByRole("textbox", { name: "Message Moving day" }).fill("welcome to your new home");
          await fay.getByRole("textbox", { name: "Message Moving day" }).press("Enter");
          return moving.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Moving day/ }).isVisible();
        },
        { timeout: 90_000, intervals: [5_000] },
      )
      .toBe(true);
    await context.close();
    await fay.context().close();
    await gus.context().close();
  } finally {
    await club.end();
    await stop(serverM);
  }
});

test("the app opens with no network from what the device kept, and a new release takes over when it can", async ({
  browser,
}) => {
  test.skip(WEBKIT, "WebKit's Playwright can't reload a page without a network");
  test.setTimeout(240_000);
  // Bea's community, on a server with its own copy of the app: a release
  // changes its files below, which no other server serves.
  const domain = "w.localhost";
  const port = PORT + 238;
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_w`;
  const web = mkdtempSync(`${tmpdir()}/moose_e2e_web_w_`);
  cpSync("dist", web, { recursive: true });
  freshDatabase(db);
  const server = await startServer(db, domain, port, { MOOSE_WEB_DIR: web });
  const contexts: BrowserContext[] = [];
  try {
    const { context: founding, page: bea } = await person(browser);
    contexts.push(founding);
    await enters(bea, setupLink(db, domain, origin), "Go club", "Bea", "battery staple horse");
    // The other tests run without the service worker, so their routes see
    // every request; this one has it.
    const context = await browser.newContext({ serviceWorkers: "allow" });
    contexts.push(context);
    // Counts workers taking over the page, each once it has answered the
    // app's question about its release and the page has drawn a frame.
    await context.addInitScript(() => {
      const counted = globalThis as unknown as { __takenOver: number };
      counted.__takenOver = 0;
      navigator.serviceWorker?.addEventListener("controllerchange", () => {
        const channel = new MessageChannel();
        channel.port1.onmessage = () => requestAnimationFrame(() => setTimeout(() => counted.__takenOver++, 0));
        navigator.serviceWorker.controller?.postMessage("assets", [channel.port2]);
      });
    });
    const takenOver = () => page.evaluate(() => (globalThis as unknown as { __takenOver: number }).__takenOver);
    const page = await context.newPage();
    await page.goto(origin);
    await expect
      .poll(() => page.evaluate(() => navigator.serviceWorker.controller !== null), { timeout: 30_000 })
      .toBe(true);
    await page.getByLabel("Your name here").fill("bea");
    await page.getByRole("textbox", { name: "Password" }).fill("battery staple horse");
    await signInCode(page, await keptCode(bea));
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    const club = page.getByRole("heading", { name: "Go club" });
    await expect(club).toBeVisible({ timeout: 30_000 });

    // The device is in the channel's encryption: it can write there.
    await send(page, "from the new device");
    await expect(log(page).locator("[data-message]", { hasText: "from the new device" })).toHaveCount(1, { timeout: 30_000 });

    // With no network, the app opens from what the device kept, and says
    // it is offline.
    await context.setOffline(true);
    await page.reload();
    await expect(club).toBeVisible({ timeout: 30_000 });
    await expect(page.getByText("You're offline. Messages go when you're back.")).toBeVisible({ timeout: 30_000 });
    // What is written meanwhile is still there after another reload, and
    // goes once: the same words twice are two messages.
    const going = log(page).locator(".message.pending", { hasText: "back on Monday" });
    for (const n of [1, 2]) {
      const before = await writtenBytes(page);
      await send(page, "back on Monday");
      await expect(going).toHaveCount(n);
      // Shown before it is stored, which a reload must wait for.
      await expect.poll(() => writtenBytes(page)).toBeGreaterThan(before);
    }
    await page.reload();
    await expect(going).toHaveCount(2, { timeout: 30_000 });
    await context.setOffline(false);
    await expect(page.getByText("You're offline. Messages go when you're back.")).toHaveCount(0, { timeout: 30_000 });
    await expect(log(page).locator("[data-message]", { hasText: "back on Monday" })).toHaveCount(2, { timeout: 30_000 });
    await expect(going).toHaveCount(0);

    // Another tab saves its own copy of the account over this one's, which
    // holds the message on its way: it waits all the same, and goes once by
    // itself.
    const other = await context.newPage();
    await other.goto(origin);
    await expect(log(other).locator("[data-message]", { hasText: "back on Monday" })).toHaveCount(2, { timeout: 30_000 });
    await context.setOffline(true);
    await page.reload(); // a connection already open stays so
    await expect(page.getByText("You're offline. Messages go when you're back.")).toBeVisible({ timeout: 30_000 });
    const before = await writtenBytes(page);
    await send(page, "the hall is booked");
    const booked = log(page).locator(".message", { hasText: "the hall is booked" });
    await expect(booked).toHaveCount(1);
    await expect.poll(() => writtenBytes(page)).toBeGreaterThan(before);
    await other.getByRole("button", { name: "Add emoji" }).click();
    await other.getByRole("button", { name: "thumbs up", exact: true }).first().click();
    await page.reload();
    await expect(booked.getByRole("img", { name: "Waiting for a connection" })).toBeVisible({ timeout: 30_000 });
    await expect(booked).toHaveCount(1);
    await context.setOffline(false);
    await expect(page.getByText("You're offline. Messages go when you're back.")).toHaveCount(0, { timeout: 30_000 });
    for (const tab of [page, other]) {
      await expect(log(tab).locator("[data-message]", { hasText: "the hall is booked" })).toHaveCount(1, { timeout: 30_000 });
    }
    await expect(booked).toHaveCount(1);
    await other.close();

    // A server that doesn't answer the page within 0.8 seconds: the kept
    // page opens instead.
    const isPage = (url: URL) => url.host === `${domain}:${port}` && url.pathname === "/";
    let stall!: () => void;
    const stalled = new Promise<void>((done) => (stall = done));
    await context.route(isPage, async (route) => {
      await stalled;
      await route.continue().catch(() => undefined);
    });
    const started = Date.now();
    await page.reload({ waitUntil: "commit", timeout: 30_000 });
    await expect(club).toBeVisible({ timeout: 30_000 });
    expect(Date.now() - started).toBeLessThan(15_000);
    stall();
    await context.unroute(isPage);

    // A server down behind its proxy, which answers 502: the kept page
    // opens.
    await context.route(isPage, (route) =>
      route.fulfill({ status: 502, contentType: "text/html", body: "<html><body>Bad gateway</body></html>" }),
    );
    await page.reload();
    await expect(club).toBeVisible({ timeout: 30_000 });
    await context.unroute(isPage);

    // From here on the test answers what the service worker asks, which only
    // Chromium lets it do.
    if (!CHROMIUM) return;
    // A page the server changes within a release (its markup or headers)
    // reaches the opens that fall back to the kept page.
    await context.route(isPage, async (route) => {
      const response = await route.fetch({ url: route.request().url().replace(domain, "127.0.0.1") });
      const html = (await response.text()).replace("<head>", '<head><meta name="moose-test-page" content="changed">');
      await route.fulfill({ response, body: html });
    });
    // A page that takes over 0.8 seconds is given up for the one kept, so it
    // is opened until the server's came.
    await expect(async () => {
      await page.reload();
      await expect(page.locator('meta[name="moose-test-page"]')).toHaveCount(1, { timeout: 2_000 });
    }).toPass({ timeout: 60_000 });
    await expect(club).toBeVisible({ timeout: 30_000 });
    await context.unroute(isPage);
    await context.setOffline(true);
    await expect
      .poll(
        async () => {
          await page.reload();
          return await page.locator('meta[name="moose-test-page"]').count();
        },
        { timeout: 15_000 },
      )
      .toBe(1);
    await expect(club).toBeVisible({ timeout: 30_000 });
    await context.setOffline(false);
    await page.reload();
    await expect(club).toBeVisible({ timeout: 30_000 });

    // A new release: a page opened while the server is up is the server's,
    // not the one kept, even before its worker is in place. The browser
    // fetches the worker's script past the test's routes, so the server's
    // files change on disk as a release changes them: a new name for the
    // page's script.
    const dist = pathToFileURL(`${web}/`);
    const workerFile = new URL("sw.js", dist);
    const builtWorker = readFileSync(workerFile);
    const released = builtWorker.toString("utf8");
    // Each change is dated a later second than the one before, as files of
    // separate releases are.
    let dated = Date.now();
    const serveWorker = (bytes: string | Buffer) => {
      writeFileSync(workerFile, bytes);
      dated = Math.max(Date.now(), dated) + 2_000;
      utimesSync(workerFile, new Date(dated), new Date(dated));
    };
    const script = (await page.evaluate(() => document.querySelector<HTMLScriptElement>("script[type=module]")!.src))
      .replace(/^.*\/assets\//, "assets/");
    const next = "assets/index-nextrelease.js";
    const renamed = new URL(next, dist);
    copyFileSync(new URL(script, dist), renamed);
    // The emoji, fetched when the picker first opens, change name with the
    // next release too, and the server has the old ones no more.
    const emoji = /"(assets\/emojiData-[^"]+\.js)"/.exec(released)![1];
    const nextEmoji = "assets/emojiData-nextrelease.js";
    const heldEmoji = new URL(`${emoji}.held`, dist);
    try {
      const nextPage = async (route: import("@playwright/test").Route) => {
        const response = await route.fetch({ url: route.request().url().replace(domain, "127.0.0.1") });
        const html = (await response.text())
          .replace(`/${script}`, `/${next}`)
          .replace("<head>", '<head><meta name="moose-test-release" content="next">');
        await route.fulfill({ response, body: html });
      };
      await context.route(isPage, nextPage);
      await page.reload();
      await expect(club).toBeVisible({ timeout: 30_000 });
      await expect(page.locator('meta[name="moose-test-release"]')).toHaveCount(1);
      // Its worker isn't in place yet, so with no network the page kept is
      // the one this release's worker installed with, whose files it keeps.
      // (The route goes first: its answers would reach the page offline.)
      await context.unroute(isPage);
      await context.setOffline(true);
      await page.reload();
      await expect(club).toBeVisible({ timeout: 30_000 });
      await expect(page.locator('meta[name="moose-test-release"]')).toHaveCount(0);
      await context.setOffline(false);
      await page.reload();
      await expect(club).toBeVisible({ timeout: 30_000 });

      // Another tab's page request hangs, as on a dead connection: it is
      // given up, or it would hold up the worker that comes next.
      const hung = await context.newPage();
      let heard = () => {};
      const asked = new Promise<void>((done) => (heard = done));
      await context.route(isPage, () => heard(), { times: 1 });
      void hung.goto(origin).catch(() => undefined);
      await asked;

      // A worker whose release only differs in bytes offers nothing; one of
      // another release, found when the tab is shown again, takes over the
      // open tab, which offers to reload.
      serveWorker(`${released}\n// the same release\n`);
      const before = await takenOver();
      await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
      await expect.poll(takenOver, { timeout: 30_000 }).toBeGreaterThan(before);
      await hung.close();
      await expect(page.getByText("A new version is ready.")).toHaveCount(0);
      // That worker settles before the next release is looked for.
      await expect
        .poll(() => page.evaluate(async () => (await navigator.serviceWorker.getRegistration())?.active?.state), {
          timeout: 30_000,
        })
        .toBe("activated");

      // A worker of the next release meeting a page that still names this
      // release's script (the server mid-release) fails to install, so the
      // kept page stays one whose files are kept.
      serveWorker(released.replace(`"${script}"`, `"${next}"`));
      const installed = await page.evaluate(async () => {
        const registration = (await navigator.serviceWorker.getRegistration())!;
        await registration.update();
        const worker = registration.installing ?? registration.waiting;
        if (!worker) return "no new worker";
        return await new Promise<string>((done) => {
          const settle = () => {
            if (worker.state !== "installing") done(worker.state);
          };
          worker.addEventListener("statechange", settle);
          settle();
        });
      });
      expect(installed).toBe("redundant");

      await context.route(isPage, nextPage);
      copyFileSync(new URL(emoji, dist), new URL(nextEmoji, dist));
      renameSync(new URL(emoji, dist), heldEmoji);
      serveWorker(
        `${released.replace(`"${script}"`, `"${next}"`).replace(`"${emoji}"`, `"${nextEmoji}"`)}\n// installed once the page is the release's\n`,
      );
      await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
      await expect(page.getByText("A new version is ready.")).toBeVisible({ timeout: 30_000 });
      // The tab not reloaded yet still opens the emoji under their old
      // name, kept from its release. The route stands for a browser whose
      // own cache no longer holds them: only the worker's cache may.
      const oldEmoji = (url: URL) => url.pathname === `/${emoji}`;
      await context.route(oldEmoji, (route) => route.fulfill({ status: 404, body: "" }));
      await page.getByRole("button", { name: "Add emoji" }).click();
      await expect(page.getByRole("button", { name: "thumbs up", exact: true }).first()).toBeVisible({ timeout: 30_000 });
      await page.keyboard.press("Escape");
      await context.unroute(oldEmoji);
    } finally {
      // The release as built, byte for byte.
      serveWorker(builtWorker);
      rmSync(renamed, { force: true });
      if (existsSync(heldEmoji)) renameSync(heldEmoji, new URL(emoji, dist));
      rmSync(new URL(nextEmoji, dist), { force: true });
      await context.unroute(isPage);
    }
    // The reloaded tab runs the server's page under the server's release
    // (restored), and offers nothing.
    await Promise.all([page.waitForEvent("load"), page.getByRole("button", { name: "Reload" }).click()]);
    await expect(club).toBeVisible({ timeout: 30_000 });
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    const runsItsRelease = () =>
      page.evaluate(
        () =>
          new Promise<boolean>((done) => {
            const worker = navigator.serviceWorker.controller;
            if (!worker) return done(false);
            const mine = new URL(document.querySelector<HTMLScriptElement>("script[type=module]")!.src).pathname.slice(1);
            const channel = new MessageChannel();
            channel.port1.onmessage = (event: MessageEvent<string[]>) => done(event.data.includes(mine));
            // One that gives way meanwhile may never answer.
            setTimeout(() => done(false), 1_000);
            worker.postMessage("assets", [channel.port2]);
          }),
      );
    await expect.poll(runsItsRelease, { timeout: 30_000 }).toBe(true);
    await expect(page.getByText("A new version is ready.")).toHaveCount(0);
  } finally {
    for (const context of contexts) await context.close();
    await stop(server);
    rmSync(web, { recursive: true, force: true });
  }
});

test("a community founded from its setup link gets its channels and invite after a reload that cut them off", async ({ browser }) => {
  // A server of its own, whose setup link is unused.
  const portF = PORT + 5;
  const domainF = "f.localhost";
  const originF = `http://${domainF}:${portF}`;
  const dbF = `${DB}_f`;
  freshDatabase(dbF);
  const server = await startServer(dbF, domainF, portF);
  try {
    const { context, page } = await person(browser);
    await cuttable(page);
    const link = setupLink(dbF, domainF, originF);
    await page.goto(link);
    await page.getByLabel("Community name").fill("Pottery club");
    await page.getByLabel("What should people call you?").fill("Pia");
    await page.getByRole("button", { name: "Use a passkey instead" }).click();
    // Once the founding entry (the frame carrying the setup link's claim
    // token) has gone out, the community's later entries never reach the
    // server: "#general", the voice channel and the invite stay unsent,
    // as when the tab closes right after the founding lands.
    await expect.poll(() => page.workers().some((w) => ENGINE_WORKER.test(w.url())), { timeout: 30_000 }).toBe(true);
    await gatewayOf(page).evaluate((token) => {
      const g = (globalThis as unknown as { __gateway: { held?: number } }).__gateway;
      g.held = 0;
      const claim = new TextEncoder().encode(token);
      const holds = (bytes: Uint8Array, part: Uint8Array) =>
        bytes.some((_, i) => part.every((b, j) => bytes[i + j] === b));
      // A ClientFrame (gateway.proto): request_id (field 1), then, for the
      // community rather than a space (field 2), its request: 0x6a starts
      // submit_entry (field 13).
      const submitsToCommunity = (bytes: Uint8Array) => {
        let i = 1;
        while (bytes[i] & 0x80) i++;
        return bytes[0] === 0x08 && bytes[i + 1] === 0x6a;
      };
      let founded = false;
      const proto = (globalThis as unknown as { WebSocket: typeof WebSocket }).WebSocket.prototype;
      const send = proto.send;
      proto.send = function (data) {
        // The app sends each frame as a Uint8Array.
        const bytes = data instanceof Uint8Array ? data : null;
        if (bytes && founded && submitsToCommunity(bytes)) {
          g.held! += 1;
          return;
        }
        if (bytes && holds(bytes, claim)) founded = true;
        send.call(this, data);
      };
    }, new URL(link).hash.slice(1));
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Pottery club" })).toBeVisible({ timeout: 30_000 });
    // The app saves its state before it sends, so once a later entry is
    // held, the founding has landed and is saved.
    await expect
      .poll(() => gatewayOf(page).evaluate(() => (globalThis as unknown as { __gateway: { held: number } }).__gateway.held), {
        timeout: 30_000,
      })
      .toBeGreaterThan(0);

    await page.reload();
    await expect(page.getByRole("heading", { name: "Pottery club" })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByRole("button", { name: "general", exact: true })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByRole("button", { name: "Join General", exact: true })).toBeVisible();
    // The invite link admits people: the server previews its community.
    await page.getByRole("button", { name: "Invite people" }).click();
    const invite = await page.getByLabel("Community invite link").inputValue();
    const code = new URL(invite).hash.slice(1).split(".")[0];
    const preview = await fetch(`http://127.0.0.1:${portF}/v1/invite`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ invite_code: code }),
    });
    expect(preview.status).toBe(200);
    expect(await preview.json()).toMatchObject({ name: "Pottery club" });
    await context.close();
  } finally {
    await stop(server);
  }
});

/// Put before the app's engine worker: once `__break` is set, the session
/// saved next breaks off inside that call. As after a Rust panic, it
/// answers no call from then on, and can't be freed.
const BREAKABLE_ENGINE = `(() => {
  const broken = new Set();
  const load = WebAssembly.instantiateStreaming;
  WebAssembly.instantiateStreaming = async (...args) => {
    const { instance, module } = await load.apply(WebAssembly, args);
    const exports = { ...instance.exports };
    for (const [name, call] of Object.entries(instance.exports)) {
      if (!/^(session_|__wbg_session_free$)/.test(name)) continue;
      exports[name] = (session, ...rest) => {
        if (self.__break && name === "session_snapshot") {
          self.__break = false;
          broken.add(session);
        }
        if (broken.has(session)) throw new Error("recursive use of an object detected");
        return call(session, ...rest);
      };
    }
    return { instance: { exports }, module };
  };
})();
`;

test("a community whose engine breaks goes on from what the device saved, and keeps what is written after", async ({ browser }) => {
  const portF = PORT + 5;
  const domainF = "f.localhost";
  const originF = `http://${domainF}:${portF}`;
  const dbF = `${DB}_broken`;
  freshDatabase(dbF);
  const server = await startServer(dbF, domainF, portF);
  try {
    const { context, page } = await person(browser);
    await page.route(ENGINE_WORKER, async (route) => {
      const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
      const headers = { ...response.headers() };
      delete headers["content-encoding"];
      delete headers["content-length"];
      headers["cache-control"] = "no-store";
      await route.fulfill({ status: response.status(), headers, body: BREAKABLE_ENGINE + (await response.text()) });
    });
    await page.goto(setupLink(dbF, domainF, originF));
    await page.getByLabel("Community name").fill("Pottery club");
    await page.getByLabel("What should people call you?").fill("Pia");
    await page.getByRole("button", { name: "Use a passkey instead" }).click();
    await page.getByRole("button", { name: "Create community" }).click();
    await page.getByRole("button", { name: "general", exact: true }).click({ timeout: 30_000 });
    await send(page, "before it breaks");
    await expect(log(page).getByText("before it breaks")).toBeVisible({ timeout: 30_000 });
    const breaks = () => gatewayOf(page).evaluate(() => (globalThis as unknown as { __break?: boolean }).__break);
    await gatewayOf(page).evaluate(() => {
      (globalThis as unknown as { __break: boolean }).__break = true;
    });
    await send(page, "as it breaks");
    await expect.poll(breaks, { timeout: 30_000 }).toBe(false);
    await send(page, "after it broke");
    const stored = () =>
      Number(
        execFileSync("psql", [databaseUrl(dbF), "-Atc", "SELECT count(*) FROM messages WHERE NOT control"], { encoding: "utf8" }),
      );
    await expect.poll(stored, { timeout: 30_000 }).toBe(3);
    await page.reload();
    for (const text of ["before it breaks", "as it breaks", "after it broke"]) {
      await expect(log(page).getByText(text)).toHaveCount(1, { timeout: 60_000 });
    }
    expect(stored()).toBe(3);
    await context.close();
  } finally {
    await stop(server);
  }
});

test("a browser with an account from before its server was started over is told so, and starts fresh from the link it was given", async ({ browser }) => {
  test.setTimeout(240_000);
  const portF = PORT + 5;
  const domainF = "f.localhost";
  const originF = `http://${domainF}:${portF}`;
  const dbF = `${DB}_anew`;
  const inF = (statement: string) => execFileSync("psql", [databaseUrl(dbF), "-qAtc", statement]);
  const card = "**/.well-known/moose/server";
  const found = async (page: Page, community: string, name: string) => {
    await page.getByLabel("Community name").fill(community);
    await page.getByLabel("What should people call you?").fill(name);
    await page.getByRole("button", { name: "Use a passkey instead" }).click();
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    await page.getByRole("button", { name: "Invite people" }).click();
    const link = await page.getByLabel("Community invite link").inputValue();
    await page.keyboard.press("Escape");
    return link;
  };
  const join = async (page: Page, community: string, name: string) => {
    await page.getByLabel("What should people call you?").fill(name);
    await page.getByRole("button", { name: "Use a passkey instead" }).click();
    await page.getByRole("button", { name: `Join ${community}` }).click();
    await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
  };
  freshDatabase(dbF);
  let server = await startServer(dbF, domainF, portF);
  const people = [await person(browser), await person(browser), await person(browser)];
  const [owner, member] = people.map(({ page }) => page);
  try {
    // The member's app never learns the server's key, as one up to 0.9.0.
    let asked = 0;
    await people[1].context.route(card, (route) => (asked++, route.abort()));
    await owner.goto(setupLink(dbF, domainF, originF));
    const read = owner.waitForResponse(card);
    const firstInvite = await found(owner, "Pottery club", "Pia");
    await member.goto(firstInvite);
    await read;
    await join(member, "Pottery club", "Ben");
    await expect.poll(() => asked).toBeGreaterThan(0);
    await send(owner, "from the old days");
    await expect(log(member).getByText("from the old days")).toBeVisible({ timeout: 30_000 });
    // Someone whose app stays open meanwhile, and who joins the new
    // community with the old account.
    const stays = people[2].page;
    const staysRead = stays.waitForResponse(card);
    await stays.goto(firstInvite);
    await join(stays, "Pottery club", "Sol");
    await staysRead;
    // The app saves its state before it sends: that it's in is kept.
    await send(stays, "in at last");
    await expect(log(owner).getByText("in at last")).toBeVisible({ timeout: 30_000 });
    await owner.goto("about:blank");
    await member.goto("about:blank");
    await stop(server);
    freshDatabase(dbF);
    server = await startServer(dbF, domainF, portF);
    await people[1].context.unrouteAll();
    await expect(stays.getByRole("heading", { name: `${domainF} was started over` })).toBeVisible({ timeout: 60_000 });

    // Within the hour, only the server's key can tell the owner's app.
    const over = `${domainF} was started over`;
    await owner.goto(originF);
    await expect(owner.getByRole("heading", { name: over })).toBeVisible({ timeout: 30_000 });
    // The setup link sets the server up, not the old account's app.
    const setup = setupLink(dbF, domainF, originF);
    await owner.goto("about:blank");
    await owner.goto(setup);
    await expect(owner.getByRole("heading", { name: over })).toBeVisible({ timeout: 30_000 });
    await screen(owner, "started-over");
    await owner.getByRole("button", { name: "Start fresh" }).click();
    await expect(owner.getByRole("heading", { name: "Set up your community" })).toBeVisible({ timeout: 30_000 });
    expect(await keptMessages(owner)).toBe(0);
    // Under the name someone else had before.
    const invite = await found(owner, "Chess club", "Ben");

    // In the new community with the old account: that one isn't offered up.
    await stays.goto("about:blank");
    await stays.goto(invite);
    await stays.getByRole("button", { name: "Look at the old one" }).click({ timeout: 30_000 });
    await stays.getByRole("button", { name: "Join Chess club" }).click({ timeout: 30_000 });
    await expect(stays.getByRole("heading", { name: "Chess club" })).toBeVisible({ timeout: 30_000 });
    await send(stays, "in again");
    await expect(log(owner).getByText("in again")).toBeVisible({ timeout: 30_000 });
    await stays.goto("about:blank");
    await stays.goto(originF);
    await expect(stays.getByRole("button", { name: "Make it again…" })).toBeVisible({ timeout: 30_000 });
    await expect(stays.getByRole("heading", { name: over })).toHaveCount(0);
    await expect(stays.getByRole("button", { name: "Start fresh…" })).toHaveCount(0);
    // Removed from it, they are told that.
    await owner.getByRole("complementary").getByRole("button", { name: /Sol/ }).click();
    await owner.getByRole("button", { name: "Remove…" }).click();
    await owner.getByRole("dialog", { name: /^Remove or ban/ }).getByRole("button", { name: "Remove", exact: true }).click();
    await expect(stays.getByText("You were removed from this community.")).toBeVisible({ timeout: 30_000 });
    await expect(stays.getByRole("heading", { name: over })).toHaveCount(0);
    await expect(stays.getByRole("button", { name: "Start fresh…" })).toBeVisible();

    // Added to the account no hour before the server's key was made, the
    // member's device can't tell this from a backup put back.
    const old = member.getByRole("heading", { name: over });
    await member.goto(originF);
    const banner = member.getByRole("region", { name: "You're signed out" });
    await expect(banner.getByRole("button", { name: "Make it again…" })).toBeVisible({ timeout: 30_000 });
    await expect(old).toHaveCount(0);
    await expect(banner.getByRole("button", { name: "Start fresh…" })).toHaveCount(0);

    await stop(server);
    inF("UPDATE server_key SET created_at = now() + interval '2 hours'");
    server = await startServer(dbF, domainF, portF);
    await member.goto(invite);
    await expect(old).toBeVisible({ timeout: 30_000 });
    // The old messages are there until the person lets them go.
    await member.getByRole("button", { name: "Look at the old one" }).click();
    await expect(banner.getByRole("button", { name: "Start fresh…" })).toBeVisible();
    expect(await keptMessages(member)).toBeGreaterThan(0);
    await member.goto("about:blank");
    await member.goto(invite);
    await expect(old).toBeVisible({ timeout: 30_000 });
    await member.getByRole("button", { name: "Start fresh" }).click();
    await join(member, "Chess club", "Mia");
    await send(owner, "a new start");
    await expect(log(member).getByText("a new start")).toBeVisible({ timeout: 30_000 });
    await member.reload();
    await expect(log(member).getByText("a new start")).toBeVisible({ timeout: 30_000 });
    await expect(old).toHaveCount(0);
  } finally {
    for (const { context } of people) await context.close();
    await stop(server);
  }
});

/// Starts a LiveKit of a test's own at `port`, posting its webhooks to the
/// server on `serverPort`, once it answers.
async function startLiveKit(port: number, serverPort: number): Promise<ChildProcess> {
  const livekit = spawn("sh", ["scripts/e2e-livekit.sh"], {
    env: { ...process.env, E2E_LIVEKIT_PORT: String(port), E2E_PORT: String(serverPort) },
    stdio: "ignore",
  });
  await expect
    .poll(() => fetch(`http://127.0.0.1:${port}/`).then((r) => r.ok, () => false), { timeout: 30_000 })
    .toBe(true);
  return livekit;
}

/// The rooms of the LiveKit at `port` and who is in each, read through its
/// room service as its owner would.
async function liveKitRooms(port: number): Promise<Record<string, number>> {
  const call = async (method: string, body: object, grant: object) => {
    const part = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
    const now = Math.floor(Date.now() / 1000);
    const unsigned = `${part({ alg: "HS256", typ: "JWT" })}.${part({ iss: "moose", nbf: now - 10, exp: now + 60, video: grant })}`;
    const signature = createHmac("sha256", "e2e-livekit-secret-of-at-least-32-characters").update(unsigned).digest("base64url");
    const reply = await fetch(`http://127.0.0.1:${port}/twirp/livekit.RoomService/${method}`, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${unsigned}.${signature}` },
      body: JSON.stringify(body),
    });
    expect(reply.status).toBe(200);
    return reply.json();
  };
  const { rooms = [] } = (await call("ListRooms", {}, { roomList: true })) as { rooms?: { name: string }[] };
  const found: Record<string, number> = {};
  for (const { name } of rooms) {
    const { participants = [] } = (await call("ListParticipants", { room: name }, { roomAdmin: true, room: name })) as {
      participants?: unknown[];
    };
    found[name] = participants.length;
  }
  return found;
}

test("a conversation's call runs on the server nearest its callers, which admits each by the host's ticket", async ({ browser }) => {
  test.skip(WEBKIT, CALLS);
  // Two servers and two LiveKits of its own, and two accounts.
  test.setTimeout(300_000);
  // Hana's home hosts their conversation; Vera's home, which also hosts a
  // community they both belong to, is the nearer of the two to Vera. Each
  // server runs its own LiveKit.
  const portH = PORT + 6;
  const portV = PORT + 7;
  const domainH = "h.localhost";
  const domainV = "v.localhost";
  const originH = `http://${domainH}:${portH}`;
  const originV = `http://${domainV}:${portV}`;
  const liveKitH = LIVEKIT_PORT + 10;
  const liveKitV = LIVEKIT_PORT + 20;
  const dbH = `${DB}_h`;
  const dbV = `${DB}_v`;
  const calls = (livekit: number) => ({
    MOOSE_FEDERATED_CALLS: "true",
    MOOSE_LIVEKIT_URL: `ws://127.0.0.1:${livekit}`,
    MOOSE_LIVEKIT_API_URL: `http://127.0.0.1:${livekit}`,
    MOOSE_LIVEKIT_API_KEY: "moose",
    MOOSE_LIVEKIT_API_SECRET: "e2e-livekit-secret-of-at-least-32-characters",
  });
  freshDatabase(dbH);
  freshDatabase(dbV);
  const servers: ChildProcess[] = [];
  const liveKits: ChildProcess[] = [];
  const contexts: BrowserContext[] = [];
  try {
    liveKits.push(await startLiveKit(liveKitH, portH), await startLiveKit(liveKitV, portV));
    servers.push(await startServer(dbH, domainH, portH, calls(liveKitH)));
    // Here Hana's home answers at a port; anywhere else, at its domain.
    servers.push(await startServer(dbV, domainV, portV, { ...calls(liveKitV), MOOSE_PEER_ORIGINS: `${domainH}=http://127.0.0.1:${portH}` }));

    // Each home would answer at its domain alone; here each has a port.
    const reach = async (context: BrowserContext) => {
      for (const [domain, origin] of [
        [domainH, originH],
        [domainV, originV],
      ]) {
        await context.route(
          (url) => url.host === domain,
          (route) => {
            const to = route.request().url().replace(`http://${domain}/`, `${origin}/`);
            return route.request().isNavigationRequest()
              ? sendOn(route, to)
              : route.continue({ url: to });
          },
        );
      }
    };
    const hana = await person(browser);
    const vera = await person(browser);
    contexts.push(hana.context, vera.context);
    await reach(hana.context);
    await reach(vera.context);

    await vera.page.goto(setupLink(dbV, domainV, originV));
    await vera.page.getByLabel("Community name").fill("Valley");
    await vera.page.getByLabel("What should people call you?").fill("Vera");
    await vera.page.getByRole("button", { name: "Use a passkey instead" }).click();
    await vera.page.getByRole("button", { name: "Create community" }).click();
    await expect(vera.page.getByRole("heading", { name: "Valley" })).toBeVisible({ timeout: 30_000 });
    await vera.page.getByRole("button", { name: "Invite people" }).click();
    const invite = await vera.page.getByLabel("Community invite link").inputValue();
    await vera.page.getByRole("button", { name: "Close" }).click();

    await hana.page.goto(setupLink(dbH, domainH, originH));
    await hana.page.getByLabel("Community name").fill("Harbour");
    await hana.page.getByLabel("What should people call you?").fill("Hana");
    await hana.page.getByRole("button", { name: "Use a passkey instead" }).click();
    await hana.page.getByRole("button", { name: "Create community" }).click();
    await expect(hana.page.getByRole("heading", { name: "Harbour" })).toBeVisible({ timeout: 30_000 });
    // Valley's server counts only identities for the calls it hosts for
    // its community's members, so Hana joins with hers, as before
    // communities away from home had member keys.
    await joinsByIdentity(hana.page, invite);
    await expect(vera.page.getByRole("complementary", { name: "Members" }).locator(`button[title="hana@${domainH}"]`)).toBeVisible({
      timeout: 30_000,
    });

    // Vera asks Hana to be friends; Hana accepts, so their conversation
    // is on Hana's home.
    const home = (page: Page) => page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ });
    await home(vera.page).click();
    await vera.page.getByLabel("Add a friend by their address").fill(`hana@${domainH}`);
    await vera.page.getByRole("button", { name: "Send request" }).click();
    await home(hana.page).click({ timeout: 30_000 });
    await hana.page.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    const veraFriends = vera.page.getByRole("region", { name: "Your friends" });
    await veraFriends.getByRole("button", { name: "Message" }).click({ timeout: 60_000 });
    await expect(vera.page.getByRole("log", { name: "Messages in Hana" }).getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    // Vera's home keeps a copy.
    const spaces = (db: string) => execFileSync("psql", [databaseUrl(db), "-tAc", "SELECT count(*) FROM spaces WHERE kind = 1 AND NOT replica"]).toString().trim();
    expect([spaces(dbH), spaces(dbV)]).toEqual(["1", "0"]);

    // From Vera, Hana's home answers 200 ms later than her own.
    await vera.context.route(
      (url) => url.hostname === domainH && url.pathname === "/v1/probe",
      async (route) => {
        await new Promise((done) => setTimeout(done, 200));
        await route.fallback();
      },
    );
    await vera.page.getByRole("button", { name: "Call", exact: true }).click();
    await expect(vera.page.getByRole("region", { name: "Call" })).toContainText("Calling…", { timeout: 30_000 });
    const ring = hana.page.getByRole("region", { name: "Incoming call" });
    await ring.getByRole("button", { name: "Answer" }).click({ timeout: 30_000 });
    await expect(hana.page.getByRole("region", { name: "Call" })).toContainText("Connected", { timeout: 30_000 });

    // Each hears the other, still only through the call's own keys.
    const people = (page: Page) => page.getByRole("list", { name: "In this call" });
    await expect(people(vera.page).locator("li.speaking", { hasText: "Hana" })).toBeVisible({ timeout: 30_000 });
    await expect(people(hana.page).locator("li.speaking", { hasText: "Vera" })).toBeVisible({ timeout: 30_000 });
    await expect(hana.page.getByRole("region", { name: "Call" })).toContainText("End-to-end encrypted");
    // Both are in Vera's home's LiveKit, in a room named by the host: its
    // domain, the conversation and the call. Hana's home's LiveKit holds
    // no one.
    const space = execFileSync("psql", [databaseUrl(dbH), "-tAc", "SELECT id FROM spaces WHERE kind = 1"]).toString().trim();
    await expect
      .poll(async () => Object.entries(await liveKitRooms(liveKitV)).map(([name, n]) => [name.replace(/\/\d+$/, "/call"), n]), {
        timeout: 30_000,
      })
      .toEqual([[`${domainH}/${space}/call`, 2]]);
    expect(await liveKitRooms(liveKitH)).toEqual({});
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
    // LiveKit drains its rooms before it stops for SIGTERM.
    for (const livekit of liveKits) await stop(livekit, "SIGKILL");
  }
});

test("a device keeps showing what it received after the server that hosted it is deleted", async ({ browser }) => {
  test.setTimeout(240_000);
  // Alice's home hosts her community and her conversation with Bob; Bob's
  // home is another server. Both are servers this test starts.
  const at = (n: number) => ({ port: PORT + n, domain: `${"xy"[n - 8]}.localhost`, db: `${DB}_${"xy"[n - 8]}` });
  const [x, y] = [at(8), at(9)];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  freshDatabase(x.db);
  freshDatabase(y.db);
  const peers = { MOOSE_PEER_ORIGINS: originsOf([x, y]) };
  const serverX = await startServer(x.db, x.domain, x.port, peers);
  const serverY = await startServer(y.db, y.domain, y.port, peers);
  try {
    // Each home answers at its domain alone; here each has a port.
    const browserFor = async (prepare?: (c: BrowserContext) => Promise<void>) => {
      const context = await browser.newContext();
      for (const s of [x, y]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`) }),
        );
      }
      await prepare?.(context);
      return { context, page: await context.newPage() };
    };
    const found = async (page: Page, s: typeof x, community: string, name: string) => {
      await page.goto(setupLink(s.db, s.domain, origin(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    };
    const toHome = (page: Page) =>
      page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    const alice = (await browserFor()).page;
    await found(alice, x, "Lantern club", "Alice");
    // Bob's worker can have its clock set off and its connections cut.
    const { context: bobContext, page: bob } = await browserFor(cuttable);
    await found(bob, y, "Harbour club", "Bob");

    // Bob joins Alice's community, and reads what she says there.
    await alice.getByRole("button", { name: "Invite people" }).click();
    const invite = await alice.getByLabel("Community invite link").inputValue();
    await alice.getByRole("button", { name: "Close" }).click();
    await bob.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Add a server" }).click();
    await bob.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(invite);
    await bob.getByRole("dialog", { name: "Add a server" }).getByRole("button", { name: "Continue" }).click();
    await bob.getByRole("dialog", { name: "Join Lantern club" }).getByRole("button", { name: "Join Lantern club" }).click();
    await expect(bob.getByRole("heading", { name: "Lantern club" })).toBeVisible({ timeout: 30_000 });
    for (const text of ["the lantern is lit", "this one is taken back", "this one is taken back later"]) {
      await send(alice, text);
      await expect(log(bob).getByText(text)).toBeVisible({ timeout: 30_000 });
    }
    // Deleted while Bob is online: it goes from his device too.
    const taken = (text: string) =>
      takeBack(alice, log(alice).locator(".message").filter({ has: alice.getByText(text, { exact: true }) }));
    await taken("this one is taken back");
    await expect(log(bob).getByText("this one is taken back", { exact: true })).toHaveCount(0, { timeout: 30_000 });

    // Bob asks Alice to be friends; she accepts, so their conversation is
    // on her server.
    await toHome(bob);
    await bob.getByLabel("Add a friend by their address").fill(`alice@${x.domain}`);
    await bob.getByRole("button", { name: "Send request" }).click();
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    await alice.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    const aliceFriends = alice.getByRole("region", { name: "Your friends" });
    await aliceFriends.getByRole("button", { name: "Message" }).click({ timeout: 60_000 });
    const aliceLog = alice.getByRole("log", { name: "Messages in Bob" });
    await expect(aliceLog.getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    await alice.getByRole("textbox", { name: "Message Bob" }).fill("meet at the harbour?");
    await alice.getByRole("textbox", { name: "Message Bob" }).press("Enter");
    const bobChats = bob.getByRole("navigation", { name: "Conversations" });
    await bobChats.getByRole("button", { name: /^Alice/ }).click({ timeout: 60_000 });
    const bobLog = bob.getByRole("log", { name: "Messages in Alice" });
    await expect(bobLog.getByText("meet at the harbour?")).toBeVisible({ timeout: 30_000 });
    await bob.getByRole("textbox", { name: "Message Alice" }).fill("on my way");
    await bob.getByRole("textbox", { name: "Message Alice" }).press("Enter");
    await expect(aliceLog.getByText("on my way")).toBeVisible({ timeout: 30_000 });

    // Bob's device goes quiet, its clock a week behind; meanwhile Alice
    // takes back another message, then her server is deleted for good.
    const gateway = gatewayOf(bob);
    await gateway.evaluate(() => {
      const g = (globalThis as unknown as { __gateway: { skew: number; cut: boolean } }).__gateway;
      g.skew = -8 * 24 * 3600 * 1000;
      g.cut = true;
    });
    await alice.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Lantern club/ }).click();
    await taken("this one is taken back later");
    await expect(log(alice).getByText("this one is taken back later")).toHaveCount(0, { timeout: 30_000 });
    await alice.context().close();
    await stop(serverX);
    execFileSync("psql", [process.env.MOOSE_TEST_DATABASE_URL!, "-qc", `DROP DATABASE ${x.db} WITH (FORCE)`]);
    await expect(bob.getByText(/^(You're offline\.|Connecting…)/)).toBeVisible({ timeout: 30_000 });
    await gateway.evaluate(() => {
      (globalThis as unknown as { __gateway: { skew: number } }).__gateway.skew = 0;
    });

    // Opened again, with Alice's server gone a week: the conversation shows
    // what Bob received, read-only.
    await bob.reload();
    await toHome(bob);
    await bobChats.getByRole("button", { name: /^Alice/ }).click({ timeout: 60_000 });
    await expect(bobLog.getByText("meet at the harbour?")).toBeVisible({ timeout: 30_000 });
    await expect(bobLog.getByText("on my way")).toBeVisible();
    const gone = bob.getByRole("region", { name: "This conversation's server is gone" });
    await expect(gone).toBeVisible({ timeout: 60_000 });
    await expect(gone.getByRole("button")).toHaveCount(0);
    const box = bob.getByRole("textbox", { name: "Message Alice" });
    await expect(box).toBeDisabled();
    await expect(box).toHaveAttribute("placeholder", "Its server is gone");
    await screen(bob, "13-conversation-gone");
    // Her community shows what he saw there: what was taken back while he
    // was online is gone, and what was taken back after is as he saw it.
    await bob.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Lantern club/ }).click();
    await expect(log(bob).getByText("the lantern is lit")).toBeVisible({ timeout: 30_000 });
    await expect(log(bob).getByText("this one is taken back later")).toBeVisible();
    await expect(log(bob).getByText("this one is taken back", { exact: true })).toHaveCount(0);
    await bobContext.close();
  } finally {
    await stop(serverX);
    await stop(serverY);
  }
});

/// Which server the conversation on show is on, in its details, opened first.
async function where(page: Page) {
  const region = page.getByRole("dialog").getByRole("region", { name: "Conversation's server" });
  if (!(await region.isVisible())) await page.getByRole("button", { name: /^(Conversation|Group) details$/ }).click();
  return region;
}
const shut = (page: Page) => page.getByRole("dialog").getByRole("button", { name: "Close" }).click();

test("a conversation moves to another member's home server, and both follow it there", async ({ browser }) => {
  test.setTimeout(240_000);
  // Alice's home hosts her conversation with Bob; Bob moves it to his.
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y] = [at(10, "m"), at(11, "n")];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  // Each reaches the other at a port here, as at its domain elsewhere.
  const peers = { MOOSE_PEER_ORIGINS: [x, y].map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(",") };
  freshDatabase(x.db);
  freshDatabase(y.db);
  const servers = [await startServer(x.db, x.domain, x.port, peers), await startServer(y.db, y.domain, y.port, peers)];
  const contexts: BrowserContext[] = [];
  try {
    const browserFor = async () => {
      const context = await browser.newContext();
      contexts.push(context);
      for (const s of [x, y]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`) }),
        );
      }
      return context.newPage();
    };
    const found = async (page: Page, s: typeof x, community: string, name: string) => {
      await page.goto(setupLink(s.db, s.domain, origin(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    };
    const toHome = (page: Page) =>
      page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    const alice = await browserFor();
    await found(alice, x, "Lantern club", "Alice");
    const bob = await browserFor();
    await found(bob, y, "Harbour club", "Bob");

    // Bob asks Alice to be friends; she accepts, so their conversation is
    // on her server.
    await toHome(bob);
    await bob.getByLabel("Add a friend by their address").fill(`alice@${x.domain}`);
    await bob.getByRole("button", { name: "Send request" }).click();
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    await alice.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    await alice.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click({ timeout: 60_000 });
    const aliceLog = alice.getByRole("log", { name: "Messages in Bob" });
    await expect(aliceLog.getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    await alice.getByRole("textbox", { name: "Message Bob" }).fill("meet at the harbour?");
    await alice.getByRole("textbox", { name: "Message Bob" }).press("Enter");
    await bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Alice/ }).click({ timeout: 60_000 });
    const bobLog = bob.getByRole("log", { name: "Messages in Alice" });
    await expect(bobLog.getByText("meet at the harbour?")).toBeVisible({ timeout: 30_000 });
    const spaces = (s: typeof x) =>
      execFileSync("psql", [databaseUrl(s.db), "-tAc", "SELECT count(*) FROM spaces WHERE kind = 1 AND landed"]).toString().trim();
    expect([spaces(x), spaces(y)]).toEqual(["1", "0"]);
    // Here each server answers at a port, which an app learns from a server
    // it already uses: Alice joins Bob's community.
    await toHome(bob);
    await bob.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Harbour club/ }).click();
    await bob.getByRole("button", { name: "Invite people" }).click();
    const invite = await bob.getByLabel("Community invite link").inputValue();
    await bob.getByRole("button", { name: "Close" }).click();
    await alice.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Add a server" }).click();
    await alice.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(invite);
    await alice.getByRole("dialog", { name: "Add a server" }).getByRole("button", { name: "Continue" }).click();
    await alice.getByRole("dialog", { name: "Join Harbour club" }).getByRole("button", { name: "Join Harbour club" }).click();
    await expect(alice.getByRole("heading", { name: "Harbour club" })).toBeVisible({ timeout: 30_000 });
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Bob/ }).click({ timeout: 30_000 });
    await toHome(bob);
    await bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Alice/ }).click({ timeout: 30_000 });

    // Bob moves it to his home; both apps follow it there.
    await expect(await where(bob)).toContainText(`This conversation is on ${x.domain}.`, { timeout: 30_000 });
    await (await where(bob)).getByRole("button", { name: "Move it…" }).click();
    await (await where(bob)).getByRole("button", { name: `Move this conversation to ${y.domain}` }).click();
    await expect(await where(bob)).toContainText(`This conversation is on ${y.domain}.`, { timeout: 60_000 });
    await expect(await where(alice)).toContainText(`This conversation is on ${y.domain}.`, { timeout: 60_000 });
    for (const page of [alice, bob]) await shut(page);
    await expect.poll(() => spaces(y), { timeout: 30_000 }).toBe("1");

    // The history stays, and the next messages go through Bob's home.
    await alice.getByRole("textbox", { name: "Message Bob" }).fill("moved, and still here");
    await alice.getByRole("textbox", { name: "Message Bob" }).press("Enter");
    await expect(bobLog.getByText("moved, and still here")).toBeVisible({ timeout: 30_000 });
    await bob.getByRole("textbox", { name: "Message Alice" }).fill("on my way");
    await bob.getByRole("textbox", { name: "Message Alice" }).press("Enter");
    await expect(aliceLog.getByText("on my way")).toBeVisible({ timeout: 30_000 });
    await expect(bobLog.getByText("meet at the harbour?")).toBeVisible();

    // Opened again, Alice's app goes straight to the new server.
    await alice.reload();
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Bob/ }).click({ timeout: 30_000 });
    await expect(await where(alice)).toContainText(`This conversation is on ${y.domain}.`, { timeout: 30_000 });
    await shut(alice);
    await expect(aliceLog.getByText("on my way")).toBeVisible({ timeout: 30_000 });
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

test("a member reads a conversation's history through their home while its server is stopped", async ({ browser }) => {
  test.setTimeout(240_000);
  // Alice's home hosts her conversation with Bob; Bob's home keeps a copy.
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y] = [at(20, "r"), at(21, "s")];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  const peers = { MOOSE_PEER_ORIGINS: [x, y].map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(",") };
  freshDatabase(x.db);
  freshDatabase(y.db);
  const servers = [await startServer(x.db, x.domain, x.port, peers), await startServer(y.db, y.domain, y.port, peers)];
  const contexts: BrowserContext[] = [];
  try {
    const browserFor = async () => {
      const context = await browser.newContext();
      contexts.push(context);
      for (const s of [x, y]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`) }),
        );
      }
      return context.newPage();
    };
    const found = async (page: Page, s: typeof x, community: string, name: string) => {
      await page.goto(setupLink(s.db, s.domain, origin(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    };
    const toHome = (page: Page) =>
      page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    const alice = await browserFor();
    await found(alice, x, "Lantern club", "Alice");
    let bob = await browserFor();
    await found(bob, y, "Harbour club", "Bob");

    await toHome(bob);
    await bob.getByLabel("Add a friend by their address").fill(`alice@${x.domain}`);
    await bob.getByRole("button", { name: "Send request" }).click();
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    await alice.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    await alice.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click({ timeout: 60_000 });
    const aliceLog = alice.getByRole("log", { name: "Messages in Bob" });
    await expect(aliceLog.getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    const say = async (text: string) => {
      await alice.getByRole("textbox", { name: "Message Bob" }).fill(text);
      await alice.getByRole("textbox", { name: "Message Bob" }).press("Enter");
      await expect(aliceLog.getByText(text)).toBeVisible({ timeout: 30_000 });
      // Shown while it is still being sent: her server holds it from here.
      await expect(aliceLog.locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });
    };
    await say("meet at the harbour?");
    const openAlice = () =>
      bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Alice/ }).click({ timeout: 60_000 });
    await openAlice();
    await expect(bob.getByRole("log", { name: "Messages in Alice" }).getByText("meet at the harbour?")).toBeVisible({
      timeout: 30_000,
    });
    await expect(await where(bob)).toContainText("Your home server keeps a copy of its history", { timeout: 60_000 });

    // Bob's page is closed while Alice writes again; his home's copy
    // follows. Then Alice's server stops.
    await bob.close();
    await say("the boat leaves at six");
    const texts = (s: typeof x, which: string) =>
      execFileSync("psql", [
        databaseUrl(s.db),
        "-tAc",
        `SELECT count(*) FROM messages m JOIN spaces s ON s.id = m.space WHERE s.kind = 1 AND ${which} AND NOT m.control`,
      ])
        .toString()
        .trim();
    await expect.poll(() => texts(y, "s.replica"), { timeout: 30_000 }).toBe(texts(x, "s.landed"));
    await stop(servers[0]);

    // Opened again, Bob's app reads it through his home, read-only.
    bob = await contexts[1].newPage();
    await bob.goto(origin(y));
    await toHome(bob);
    await openAlice();
    await expect(bob.getByRole("log", { name: "Messages in Alice" }).getByText("the boat leaves at six")).toBeVisible({
      timeout: 60_000,
    });
    await expect(bob.getByRole("status").filter({ hasText: `${x.domain} can't be reached` })).toBeVisible();
    await expect(bob.getByRole("textbox", { name: "Message Alice" })).toBeDisabled();

    // Once Alice's server is back, Bob's app returns to it.
    servers[0] = await startServer(x.db, x.domain, x.port, peers);
    await expect(bob.getByRole("textbox", { name: "Message Alice" })).toBeEnabled({ timeout: 60_000 });
    await expect(bob.getByRole("status").filter({ hasText: `${x.domain} can't be reached` })).toHaveCount(0);

    // Bob turns the copies off: every member's app says its history is on
    // Alice's server alone, and his home deletes its copy.
    await (await where(bob)).getByRole("button", { name: "Stop keeping copies" }).click();
    await expect(await where(alice)).toContainText(`Its history depends on ${x.domain} alone`, { timeout: 30_000 });
    await expect(await where(bob)).toContainText(`Its history depends on ${x.domain} alone`, { timeout: 30_000 });
    await expect
      .poll(() => execFileSync("psql", [databaseUrl(y.db), "-tAc", "SELECT count(*) FROM spaces WHERE replica"]).toString().trim(), {
        timeout: 30_000,
      })
      .toBe("0");
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

test("a member's app reaches a conversation hosted elsewhere through their home, and talks in it both ways", async ({ browser }) => {
  test.setTimeout(240_000);
  // Alice's home hosts her conversation with Bob; Bob's home keeps a copy
  // and relays it.
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y] = [at(40, "hub"), at(41, "via")];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  const peers = { MOOSE_PEER_ORIGINS: [x, y].map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(",") };
  freshDatabase(x.db);
  freshDatabase(y.db);
  const servers = [await startServer(x.db, x.domain, x.port, peers), await startServer(y.db, y.domain, y.port, peers)];
  const contexts: BrowserContext[] = [];
  try {
    const browserFor = async () => {
      const context = await browser.newContext();
      contexts.push(context);
      for (const s of [x, y]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`) }),
        );
      }
      return context.newPage();
    };
    const found = async (page: Page, s: typeof x, community: string, name: string) => {
      await page.goto(setupLink(s.db, s.domain, origin(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    };
    const toHome = (page: Page) =>
      page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    const alice = await browserFor();
    await found(alice, x, "Lantern club", "Alice");
    let bob = await browserFor();
    await found(bob, y, "Harbour club", "Bob");

    await toHome(bob);
    await bob.getByLabel("Add a friend by their address").fill(`alice@${x.domain}`);
    await bob.getByRole("button", { name: "Send request" }).click();
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    await alice.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    await alice.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click({ timeout: 60_000 });
    const aliceLog = alice.getByRole("log", { name: "Messages in Bob" });
    await expect(aliceLog.getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    const say = async (text: string) => {
      await alice.getByRole("textbox", { name: "Message Bob" }).fill(text);
      await alice.getByRole("textbox", { name: "Message Bob" }).press("Enter");
      await expect(aliceLog.getByText(text)).toBeVisible({ timeout: 30_000 });
    };
    await say("meet at the harbour?");
    const openAlice = () =>
      bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Alice/ }).click({ timeout: 60_000 });
    await openAlice();
    const bobLog = () => bob.getByRole("log", { name: "Messages in Alice" });
    await expect(bobLog().getByText("meet at the harbour?")).toBeVisible({ timeout: 30_000 });
    await expect(await where(bob)).toContainText("Your home server keeps a copy of its history", { timeout: 60_000 });

    // Opened again, Bob's app talks through his home, both ways: Alice's
    // server takes what his home relays, signed by his device.
    await bob.close();
    bob = await contexts[1].newPage();
    await bob.goto(origin(y));
    await toHome(bob);
    await openAlice();
    await expect(bobLog().getByText("meet at the harbour?")).toBeVisible({ timeout: 60_000 });
    await say("the boat leaves at six");
    await expect(bobLog().getByText("the boat leaves at six")).toBeVisible({ timeout: 30_000 });
    await expect(bob.getByRole("textbox", { name: "Message Alice" })).toBeEnabled({ timeout: 30_000 });
    await bob.getByRole("textbox", { name: "Message Alice" }).fill("see you there");
    await bob.getByRole("textbox", { name: "Message Alice" }).press("Enter");
    await expect(aliceLog.getByText("see you there")).toBeVisible({ timeout: 30_000 });
    const relayed = execFileSync("psql", [databaseUrl(x.db), "-tAc", "SELECT count(*) FROM relay_nonces"]).toString().trim();
    expect(Number(relayed)).toBeGreaterThan(0);
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

test("a conversation keeps copies on its server's network once a member turns them on", async ({ browser }) => {
  test.setTimeout(240_000);
  // Alice's home keeps a network listing Bob's home, whose operator
  // pastes its invite; their conversation is on Alice's home.
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y] = [at(50, "u"), at(51, "v")];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  const peers = { MOOSE_PEER_ORIGINS: [x, y].map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(",") };
  const keeps = { ...peers, MOOSE_NETWORK_SERVERS: y.domain };
  freshDatabase(x.db);
  freshDatabase(y.db);
  const servers = [await startServer(x.db, x.domain, x.port, keeps)];
  const contexts: BrowserContext[] = [];
  try {
    const invite = execFileSync("../target/debug/moosed", ["network-invite"], {
      env: { ...process.env, MOOSE_DATABASE_URL: databaseUrl(x.db), MOOSE_DOMAIN: x.domain, ...keeps },
    })
      .toString()
      .trim();
    expect(invite).toMatch(/^moose-network:[A-Za-z0-9_-]{43}#u\.localhost$/);
    servers.push(await startServer(y.db, y.domain, y.port, { ...peers, MOOSE_NETWORK: invite }));
    // Alice's home reads Bob's card again a minute after it found him down.
    await expect
      .poll(() => fetch(`http://127.0.0.1:${x.port}/v1/network`).then((r) => r.json()), { timeout: 90_000, intervals: [2_000] })
      .toEqual({ servers: [y.domain] });
    const browserFor = async () => {
      const context = await browser.newContext();
      contexts.push(context);
      for (const s of [x, y]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`) }),
        );
      }
      return context.newPage();
    };
    const found = async (page: Page, s: typeof x, community: string, name: string) => {
      await page.goto(setupLink(s.db, s.domain, origin(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    };
    const toHome = (page: Page) =>
      page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    const alice = await browserFor();
    await found(alice, x, "Lantern club", "Alice");
    const bob = await browserFor();
    await found(bob, y, "Harbour club", "Bob");
    await toHome(bob);
    await bob.getByLabel("Add a friend by their address").fill(`alice@${x.domain}`);
    await bob.getByRole("button", { name: "Send request" }).click();
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    await alice.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    await alice.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click({ timeout: 60_000 });
    await expect(alice.getByRole("log", { name: "Messages in Bob" }).getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    await bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Alice/ }).click({ timeout: 60_000 });

    // Alice turns copies on the network on; both apps say where they are
    // kept, and the log names Bob's home. Bob turns them off again.
    await expect(await where(alice)).toContainText(`${x.domain} is in a network with ${y.domain}`, { timeout: 60_000 });
    await (await where(alice)).getByRole("button", { name: `Keep copies on ${x.domain}'s network` }).click();
    await expect(await where(bob)).toContainText(`Copies are also kept on ${y.domain}.`, { timeout: 30_000 });
    await expect(await where(alice)).toContainText(`Copies are also kept on ${y.domain}.`);
    const named = () =>
      execFileSync("psql", [databaseUrl(x.db), "-tAc", "SELECT string_agg(domain, ',') FROM space_replicas"]).toString().trim();
    expect(named()).toBe(y.domain);
    await (await where(bob)).getByRole("button", { name: "Stop keeping copies on the network" }).click();
    await expect(await where(alice)).toContainText(`${x.domain} is in a network with ${y.domain}`, { timeout: 30_000 });
    expect(named()).toBe("");
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

test("a community moves to a server keeping its copy, its members follow it, and its old invite reaches it there", async ({
  browser,
}) => {
  test.setTimeout(300_000);
  // Alice's server keeps a network with the other one, whose operator
  // pastes its invite.
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y] = [at(70, "cx"), at(71, "cy")];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  const peers = { MOOSE_PEER_ORIGINS: [x, y].map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(",") };
  const keeps = { ...peers, MOOSE_NETWORK_SERVERS: y.domain };
  freshDatabase(x.db);
  freshDatabase(y.db);
  const servers = [await startServer(x.db, x.domain, x.port, keeps)];
  const contexts: BrowserContext[] = [];
  try {
    const invite = execFileSync("../target/debug/moosed", ["network-invite"], {
      env: { ...process.env, MOOSE_DATABASE_URL: databaseUrl(x.db), MOOSE_DOMAIN: x.domain, ...keeps },
    })
      .toString()
      .trim();
    servers.push(await startServer(y.db, y.domain, y.port, { ...peers, MOOSE_NETWORK: invite }));
    // It found the others down, and would ask for their cards again only a
    // minute later, which the test of a conversation's copies above waits for.
    await stop(servers[0]);
    servers[0] = await startServer(x.db, x.domain, x.port, keeps);
    await expect
      .poll(() => fetch(`http://127.0.0.1:${x.port}/v1/network`).then((r) => r.json()), { timeout: 90_000, intervals: [200] })
      .toEqual({ servers: [y.domain] });
    const browserFor = async () => {
      const context = await browser.newContext();
      contexts.push(context);
      for (const s of [x, y]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => {
            const to = route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`);
            // Elsewhere than in Chromium a page sent on so loses what follows its #.
            return route.request().isNavigationRequest() && !CHROMIUM ? sendOn(route, to) : route.continue({ url: to });
          },
        );
      }
      // A server the device knows only by its domain (as the log names
      // it) is reached at its port, as the routes above do for requests.
      await context.route(ENGINE_WORKER, async (route) => {
        const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
        const headers = { ...response.headers() };
        delete headers["content-encoding"];
        delete headers["content-length"];
        headers["cache-control"] = "no-store";
        const body = socketsAtPorts({ [x.domain]: x.port, [y.domain]: y.port }) + (await response.text());
        await route.fulfill({ status: response.status(), headers, body });
      });
      return context.newPage();
    };
    const byPassword = async (page: Page) => {
      const instead = page.getByRole("button", { name: "Use a password instead" });
      if (await instead.isVisible()) await instead.click();
      await page.getByLabel("Choose a password").fill("correct horse battery");
    };
    const joinByInvite = async (page: Page, link: string, name: string) => {
      await page.goto(link);
      await expect(page.getByRole("heading", { name: "Lantern club" })).toBeVisible({ timeout: 30_000 });
      await page.getByLabel("What should people call you?").fill(name);
      await byPassword(page);
      await page.getByRole("button", { name: "Join Lantern club" }).click();
    };
    const atY = (query: string) => {
      try {
        return execFileSync("psql", [databaseUrl(y.db), "-tAc", query], { stdio: ["ignore", "pipe", "ignore"] })
          .toString()
          .trim();
      } catch {
        // PostgreSQL busy: asked again.
        return "";
      }
    };
    const copies = (page: Page) => page.getByRole("region", { name: "Copies on other servers" });
    const settings = async (page: Page) => {
      await page.getByRole("button", { name: "Community settings" }).click();
      return copies(page);
    };
    const newInvite = async (page: Page, at: string) => {
      await page.getByRole("button", { name: "Invite people" }).click();
      await page.getByRole("button", { name: "Options" }).click();
      await page.getByRole("button", { name: "Create link" }).click();
      const link = page.getByLabel("Invite link", { exact: true });
      await expect(link).toHaveValue(new RegExp(`^${at}/invite#`), { timeout: 30_000 });
      const value = await link.inputValue();
      await page.getByRole("button", { name: "Close" }).click();
      return value;
    };

    const alice = await browserFor();
    await alice.goto(setupLink(x.db, x.domain, origin(x)));
    await alice.getByLabel("Community name").fill("Lantern club");
    await alice.getByLabel("What should people call you?").fill("Alice");
    await byPassword(alice);
    await alice.getByRole("button", { name: "Create community" }).click();
    await expect(alice.getByRole("heading", { name: "Lantern club" })).toBeVisible({ timeout: 30_000 });

    // Copies on the network: the invite made at founding shows them no
    // code, so none is in the way. Then a new one, which a join proves.
    await expect(await settings(alice)).toContainText(`${x.domain} is in a network with ${y.domain}`, { timeout: 60_000 });
    // What that brings about is said before; until then nothing is copied.
    await expect(copies(alice)).toContainText("the community moves to one of them");
    expect(atY("SELECT count(*) FROM spaces WHERE replica")).toBe("0");
    await copies(alice).getByRole("button", { name: `Keep copies on ${x.domain}'s network` }).click();
    await expect(copies(alice)).toContainText(`Asked to keep its history: ${y.domain}`, { timeout: 30_000 });
    // Not there at once, and shown once it is.
    await expect(copies(alice)).toContainText(`${y.domain} has its copy.`, { timeout: 120_000 });
    await alice.keyboard.press("Escape");
    const oldInvite = await newInvite(alice, origin(x));
    expect(oldInvite).toMatch(new RegExp(`^${origin(x)}/invite#[\\w-]+\\.[\\w-]{43}\\.[\\w-]{43}$`));

    const bob = await browserFor();
    await joinByInvite(bob, oldInvite, "Bob");
    // The channel's name shows once a message brings the names key.
    await expect(bob.getByRole("log", { name: /^Messages in / }).getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    await send(alice, "before the move");
    await expect(log(bob).getByText("before the move")).toBeVisible({ timeout: 30_000 });

    // Once its copy is complete, Alice moves it there; both apps follow.
    await expect.poll(() => atY("SELECT count(*) FROM spaces WHERE replica AND copied_at IS NOT NULL"), { timeout: 120_000 }).toBe("1");
    await settings(alice);
    await copies(alice).getByRole("button", { name: `Move this community to ${y.domain}` }).click({ timeout: 90_000 });
    await expect.poll(() => atY("SELECT count(*) FROM spaces WHERE moved_from IS NOT NULL AND landed AND NOT replica"), { timeout: 60_000 }).toBe("1");
    await alice.keyboard.press("Escape");
    await send(alice, "after the move");
    await expect(log(bob).getByText("after the move")).toBeVisible({ timeout: 60_000 });
    await send(bob, "bob at the new server");
    await expect(log(alice).getByText("bob at the new server")).toBeVisible({ timeout: 60_000 });

    // Its former server may keep a copy, as it must before the community can
    // go back there.
    await settings(alice);
    await expect(copies(alice)).toContainText(`${y.domain} is in a network with ${x.domain}`, { timeout: 90_000 });
    await copies(alice).getByRole("button", { name: `Keep copies on ${y.domain}'s network` }).click();
    await expect(copies(alice)).toContainText(`Asked to keep its history: ${x.domain}.`, { timeout: 30_000 });
    await expect(copies(alice).getByRole("button", { name: `Move this community to ${x.domain}` })).toBeVisible({ timeout: 90_000 });
    await expect
      .poll(() => execFileSync("psql", [databaseUrl(x.db), "-tAc", "SELECT count(*) FROM spaces WHERE replica AND copied_at IS NOT NULL"]).toString().trim(), {
        timeout: 120_000,
        intervals: [2_000],
      })
      .toBe("1");
    await alice.keyboard.press("Escape");

    // A new invite names the new server, by the domain the log names;
    // someone without an account who opens the old one is sent there,
    // makes an account there by it, and reads what was said before the
    // move.
    const hubOrigin = `http://${y.domain}`;
    expect(await newInvite(alice, hubOrigin)).toMatch(new RegExp(`^${hubOrigin}/invite#[\\w-]+\\.[\\w-]{43}\\.\\d+\\.[\\w-]{43}$`));
    const carol = await browserFor();
    await carol.goto(oldInvite);
    await expect(carol).toHaveURL(new RegExp(`^${hubOrigin}(:\\d+)?/invite#[\\w-]+\\.[\\w-]{43}\\.\\d+\\.[\\w-]{43}$`), { timeout: 30_000 });
    // Opened again at its port, which a page here can't do without (the
    // routes above carry requests, not a page's own origin).
    await joinByInvite(carol, carol.url().replace(new RegExp(`^${hubOrigin}(:\\d+)?`), origin(y)), "Carol");
    await expect(log(carol).getByText("before the move")).toBeVisible({ timeout: 60_000 });
    await send(carol, "carol joined at the new server");
    await expect(log(alice).getByText("carol joined at the new server")).toBeVisible({ timeout: 60_000 });
    // And after a reload, everyone's app finds it at the new server.
    for (const page of [alice, bob, carol]) {
      await page.reload();
      // Carol's home, the new server, opens first.
      if (page === carol) await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Lantern club" }).click();
      await expect(log(page).getByText("carol joined at the new server")).toBeVisible({ timeout: 60_000 });
    }

    // A week later it goes back to the server it began on.
    atY("UPDATE governance_log SET appended_at = appended_at - interval '8 days'");
    await settings(alice);
    await copies(alice).getByRole("button", { name: `Move this community to ${x.domain}` }).click({ timeout: 90_000 });
    await expect
      .poll(() => execFileSync("psql", [databaseUrl(x.db), "-tAc", "SELECT count(*) FROM spaces WHERE moved_from IS NOT NULL AND landed AND NOT replica"]).toString().trim(), {
        timeout: 60_000,
      })
      .toBe("1");
    await alice.keyboard.press("Escape");
    await send(alice, "back where it began");
    for (const page of [bob, carol]) await expect(log(page).getByText("back where it began")).toBeVisible({ timeout: 60_000 });
    await alice.getByRole("button", { name: "Community settings" }).click();
    await alice.getByRole("button", { name: "Webhooks" }).click();
    await expect(alice.getByText("Its webhooks stayed behind and don't work any more.")).toBeVisible();
    await alice.keyboard.press("Escape");
    await send(carol, "carol came along");
    await expect(log(alice).getByText("carol came along")).toBeVisible({ timeout: 60_000 });
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

test("a member reads a community from its network's copy while its server is stopped, one who joins it after it moved by its old link finds it on another device, and its founding server's refused sign-in is shown", async ({
  browser,
}) => {
  test.setTimeout(360_000);
  // Alice's server x keeps a network with y; Dave and Erin's home z is
  // outside it.
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y, z] = [at(80, "rx"), at(81, "ry"), at(82, "rz")];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  const peers = { MOOSE_PEER_ORIGINS: [x, y, z].map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(",") };
  const keeps = { ...peers, MOOSE_NETWORK_SERVERS: y.domain };
  for (const s of [x, y, z]) freshDatabase(s.db);
  const servers = [await startServer(x.db, x.domain, x.port, keeps)];
  const contexts: BrowserContext[] = [];
  try {
    const invite = execFileSync("../target/debug/moosed", ["network-invite"], {
      env: { ...process.env, MOOSE_DATABASE_URL: databaseUrl(x.db), MOOSE_DOMAIN: x.domain, ...keeps },
    })
      .toString()
      .trim();
    servers.push(await startServer(y.db, y.domain, y.port, { ...peers, MOOSE_NETWORK: invite }));
    servers.push(await startServer(z.db, z.domain, z.port, peers));
    // It found the others down, and would ask for their cards again only a
    // minute later, which the test of a conversation's copies above waits for.
    await stop(servers[0]);
    servers[0] = await startServer(x.db, x.domain, x.port, keeps);
    await expect
      .poll(() => fetch(`http://127.0.0.1:${x.port}/v1/network`).then((r) => r.json()), { timeout: 90_000, intervals: [200] })
      .toEqual({ servers: [y.domain] });
    const newContext = async () => {
      const context = await browser.newContext();
      contexts.push(context);
      for (const s of [x, y, z]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`) }),
        );
      }
      // A server the device knows only by its domain (as the log names
      // it) is reached at its port, as the routes above do for requests.
      await context.route(ENGINE_WORKER, async (route) => {
        const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
        const headers = { ...response.headers() };
        delete headers["content-encoding"];
        delete headers["content-length"];
        headers["cache-control"] = "no-store";
        const body = socketsAtPorts({ [x.domain]: x.port, [y.domain]: y.port, [z.domain]: z.port }) + (await response.text());
        await route.fulfill({ status: response.status(), headers, body });
      });
      return context;
    };
    const browserFor = async () => (await newContext()).newPage();
    const byPassword = async (page: Page) => {
      const instead = page.getByRole("button", { name: "Use a password instead" });
      if (await instead.isVisible()) await instead.click();
      await page.getByLabel("Choose a password").fill("correct horse battery");
    };
    const found = async (page: Page, s: typeof x, community: string, name: string) => {
      await page.goto(setupLink(s.db, s.domain, origin(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await byPassword(page);
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    };
    const rail = (page: Page) => page.getByRole("navigation", { name: "Servers" });
    /// Joins the community `link` invites to with the account `page` is
    /// signed in to, as a link pasted in the app is.
    const addServer = async (page: Page, link: string, community: string) => {
      await rail(page).getByRole("button", { name: "Add a server" }).click();
      await page.getByLabel("Invite link").fill(link);
      await page.getByRole("button", { name: "Continue" }).click();
      const join = page.getByRole("dialog", { name: `Join ${community}` });
      await join.getByRole("button", { name: `Join ${community}` }).click({ timeout: 30_000 });
      await expect(join).toHaveCount(0, { timeout: 60_000 });
    };
    const copies = (page: Page) => page.getByRole("region", { name: "Copies on other servers" });
    const settings = async (page: Page) => {
      await page.getByRole("button", { name: "Community settings" }).click();
      return copies(page);
    };
    const count = (s: typeof x, query: string) => {
      try {
        return execFileSync("psql", [databaseUrl(s.db), "-tAc", query], { stdio: ["ignore", "pipe", "ignore"] })
          .toString()
          .trim();
      } catch {
        // PostgreSQL busy: asked again.
        return "";
      }
    };

    const alice = await browserFor();
    await found(alice, x, "Lantern club", "Alice");
    await expect(await settings(alice)).toContainText(`${x.domain} is in a network with ${y.domain}`, { timeout: 60_000 });
    await copies(alice).getByRole("button", { name: `Keep copies on ${x.domain}'s network` }).click();
    await expect(copies(alice)).toContainText(`Asked to keep its history: ${y.domain}`, { timeout: 30_000 });
    await alice.keyboard.press("Escape");
    await alice.getByRole("button", { name: "Invite people" }).click();
    await alice.getByRole("button", { name: "Options" }).click();
    await alice.getByRole("button", { name: "Create link" }).click();
    const link = alice.getByLabel("Invite link", { exact: true });
    await expect(link).toHaveValue(new RegExp(`^${origin(x)}/invite#`), { timeout: 30_000 });
    const lantern = await link.inputValue();
    await alice.getByRole("button", { name: "Close" }).click();

    // Dave, at home on z, joins it there.
    const daveContext = await newContext();
    let dave = await daveContext.newPage();
    await found(dave, z, "Harbour club", "Dave");
    await dave.getByRole("button", { name: "Invite people" }).click();
    const harbour = await dave.getByLabel("Community invite link").inputValue();
    await dave.getByRole("button", { name: "Close" }).click();
    await addServer(dave, lantern, "Lantern club");
    await send(alice, "before the stop");
    await expect(log(dave).getByText("before the stop")).toBeVisible({ timeout: 60_000 });

    // Said while Dave's page is closed, and kept on y; then x stops.
    await dave.close();
    const atX = () => count(x, "SELECT count(*) FROM messages WHERE space = 0 AND NOT control");
    // A busy database reads as "": each count is kept from a read that
    // answered.
    let before = "";
    await expect.poll(() => (before = atX())).not.toBe("");
    await send(alice, "said while dave was away");
    // Stored at x first (a sealed send waits for its tokens), then copied.
    let stored = "";
    await expect
      .poll(
        () => {
          stored = atX();
          return stored !== "" && Number(stored) > Number(before);
        },
        { timeout: 60_000 },
      )
      .toBe(true);
    const texts = "SELECT count(*) FROM messages m JOIN spaces s ON s.id = m.space WHERE s.replica AND NOT m.control";
    await expect.poll(() => count(y, texts), { timeout: 90_000, intervals: [2_000] }).toBe(stored);
    await stop(servers[0]);

    // Opened again, Dave's app reads it from y's copy.
    dave = await daveContext.newPage();
    await dave.goto(origin(z));
    await rail(dave).getByRole("button", { name: "Lantern club" }).click({ timeout: 30_000 });
    await expect(log(dave).getByText("said while dave was away")).toBeVisible({ timeout: 60_000 });

    // Once x is back, Dave's app returns there and his message lands.
    servers[0] = await startServer(x.db, x.domain, x.port, keeps);
    // Sent again until it lands: one sent while the app still reads the
    // copy is refused there.
    let tries = 0;
    await expect(async () => {
      tries += 1;
      await send(dave, `dave is back (${tries})`);
      await expect(log(alice).getByText(/^dave is back/).first()).toBeVisible({ timeout: 10_000 });
    }).toPass({ timeout: 90_000 });

    // Alice moves it to y.
    await settings(alice);
    await copies(alice).getByRole("button", { name: `Move this community to ${y.domain}` }).click({ timeout: 90_000 });
    await expect
      .poll(() => count(y, "SELECT count(*) FROM spaces WHERE moved_from IS NOT NULL AND landed AND NOT replica"), { timeout: 60_000 })
      .toBe("1");
    await alice.keyboard.press("Escape");
    await send(alice, "after the move");
    await expect(log(dave).getByText("after the move")).toBeVisible({ timeout: 60_000 });

    // Erin makes her account on z by Dave's invite, then joins Lantern
    // club by its old link, which sends the join on to y.
    const erin = await browserFor();
    await erin.goto(harbour.replace(`http://${z.domain}/`, `${origin(z)}/`));
    await expect(erin.getByRole("heading", { name: "Harbour club" })).toBeVisible({ timeout: 30_000 });
    await erin.getByLabel("What should people call you?").fill("Erin");
    await byPassword(erin);
    await erin.getByRole("button", { name: "Join Harbour club" }).click();
    await expect(erin.getByRole("log", { name: /^Messages in / }).getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    await addServer(erin, lantern, "Lantern club");
    await expect(log(erin).getByText("after the move")).toBeVisible({ timeout: 60_000 });

    // Her other device, signed in afresh, finds it at y from the list
    // her account shares.
    const tablet = await browserFor();
    await tablet.goto(origin(z));
    const switcher = tablet.getByRole("button", { name: "Use your password instead" });
    await expect(switcher.or(tablet.getByLabel("Your name here"))).toBeVisible({ timeout: 30_000 });
    if (await switcher.isVisible()) await switcher.click();
    await tablet.getByLabel("Your name here").fill("erin");
    await tablet.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(tablet, await keptCode(erin));
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await rail(tablet).getByRole("button", { name: "Lantern club" }).click({ timeout: 60_000 });
    await expect(log(tablet).getByText("after the move")).toBeVisible({ timeout: 60_000 });
    // Dave and Erin, at home on z, take part in Lantern club under member
    // keys: neither y, which they read it from and followed it to, nor x
    // ever saw their accounts.
    for (const s of [x, y]) {
      expect(count(s, "SELECT count(*) FROM identities WHERE address LIKE 'dave@%' OR address LIKE 'erin@%'")).toBe("0");
    }
    expect(Number(count(y, "SELECT count(*) FROM identities WHERE address LIKE 'm-%@member.invalid'"))).toBeGreaterThanOrEqual(2);

    // Alice's app still signs in at x, her home, for what it hosts there
    // besides the community; refused that sign-in, it says so. Her page
    // takes the engine that can hold its sign-in only now, at the reload:
    // with it from the start, the move above never landed.
    await cuttable(alice);
    await whileSignInsAreRefused(alice, x.port, async () => {
      await alice.reload();
      await expect(alice.getByRole("alert").filter({ hasText: `${x.domain} refused this device's sign-in` })).toContainText(
        "Slow down",
        { timeout: 30_000 },
      );
    });
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

test("an admin's app fails a community over to its network's copy while its server is stopped, a member follows it there, and both return to the founding server that refuses it", async ({
  browser,
}) => {
  test.setTimeout(420_000);
  // Alice's server x keeps a network with y; Dave's home z is outside it.
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y, z] = [at(85, "fx"), at(86, "fy"), at(87, "fz")];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  const peers = {
    MOOSE_PEER_ORIGINS: [x, y, z].map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(","),
  };
  const keeps = { ...peers, MOOSE_NETWORK_SERVERS: y.domain };
  for (const s of [x, y, z]) freshDatabase(s.db);
  const servers = [await startServer(x.db, x.domain, x.port, keeps)];
  const contexts: BrowserContext[] = [];
  try {
    const invite = execFileSync("../target/debug/moosed", ["network-invite"], {
      env: { ...process.env, MOOSE_DATABASE_URL: databaseUrl(x.db), MOOSE_DOMAIN: x.domain, ...keeps },
    })
      .toString()
      .trim();
    servers.push(await startServer(y.db, y.domain, y.port, { ...peers, MOOSE_NETWORK: invite }));
    servers.push(await startServer(z.db, z.domain, z.port, peers));
    // It found the others down, and would ask for their cards again only a
    // minute later, which the test of a conversation's copies above waits for.
    await stop(servers[0]);
    servers[0] = await startServer(x.db, x.domain, x.port, keeps);
    await expect
      .poll(() => fetch(`http://127.0.0.1:${x.port}/v1/network`).then((r) => r.json()), { timeout: 90_000, intervals: [200] })
      .toEqual({ servers: [y.domain] });
    const browserFor = async () => {
      const context = await browser.newContext();
      contexts.push(context);
      for (const s of [x, y, z]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`) }),
        );
      }
      // Servers known by domain alone are reached at their ports, and the
      // engine's clock can be set back.
      await context.route(ENGINE_WORKER, async (route) => {
        const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
        const headers = { ...response.headers() };
        delete headers["content-encoding"];
        delete headers["content-length"];
        headers["cache-control"] = "no-store";
        const ports = socketsAtPorts({ [x.domain]: x.port, [y.domain]: y.port, [z.domain]: z.port });
        await route.fulfill({ status: response.status(), headers, body: SHIFTED_CLOCK + ports + (await response.text()) });
      });
      return context.newPage();
    };
    const byPassword = async (page: Page) => {
      const instead = page.getByRole("button", { name: "Use a password instead" });
      if (await instead.isVisible()) await instead.click();
      await page.getByLabel("Choose a password").fill("correct horse battery");
    };
    const found = async (page: Page, s: typeof x, community: string, name: string) => {
      await page.goto(setupLink(s.db, s.domain, origin(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await byPassword(page);
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    };
    const rail = (page: Page) => page.getByRole("navigation", { name: "Servers" });
    const copies = (page: Page) => page.getByRole("region", { name: "Copies on other servers" });
    const count = (s: typeof x, query: string) => {
      try {
        return execFileSync("psql", [databaseUrl(s.db), "-tAc", query], { stdio: ["ignore", "pipe", "ignore"] })
          .toString()
          .trim();
      } catch {
        // Stopped, or PostgreSQL busy: asked again.
        return "";
      }
    };
    const clockOf = (page: Page) => {
      const worker = page.workers().find((w) => ENGINE_WORKER.test(w.url()));
      if (!worker) throw new Error("The page's engine worker isn't running.");
      return worker;
    };

    const alice = await browserFor();
    await found(alice, x, "Lantern club", "Alice");
    await alice.getByRole("button", { name: "Community settings" }).click();
    await expect(copies(alice)).toContainText(`${x.domain} is in a network with ${y.domain}`, { timeout: 60_000 });
    await copies(alice).getByRole("button", { name: `Keep copies on ${x.domain}'s network` }).click();
    await expect(copies(alice)).toContainText(`Asked to keep its history: ${y.domain}`, { timeout: 30_000 });
    await alice.keyboard.press("Escape");
    await alice.getByRole("button", { name: "Invite people" }).click();
    await alice.getByRole("button", { name: "Options" }).click();
    await alice.getByRole("button", { name: "Create link" }).click();
    const link = alice.getByLabel("Invite link", { exact: true });
    await expect(link).toHaveValue(new RegExp(`^${origin(x)}/invite#`), { timeout: 30_000 });
    const lantern = await link.inputValue();
    await alice.getByRole("button", { name: "Close" }).click();

    // Dave, at home on z, joins it.
    const dave = await browserFor();
    await found(dave, z, "Harbour club", "Dave");
    await rail(dave).getByRole("button", { name: "Add a server" }).click();
    await dave.getByLabel("Invite link").fill(lantern);
    await dave.getByRole("button", { name: "Continue" }).click();
    const join = dave.getByRole("dialog", { name: "Join Lantern club" });
    await join.getByRole("button", { name: "Join Lantern club" }).click({ timeout: 30_000 });
    await expect(join).toHaveCount(0, { timeout: 60_000 });
    await send(alice, "before the stop");
    await expect(log(dave).getByText("before the stop")).toBeVisible({ timeout: 60_000 });
    const texts = "SELECT count(*) FROM messages m JOIN spaces s ON s.id = m.space WHERE s.replica AND NOT m.control";
    await expect.poll(() => count(y, texts), { timeout: 90_000, intervals: [2_000] }).toBe(
      count(x, "SELECT count(*) FROM messages WHERE space = 0 AND NOT control"),
    );

    // While y is stopped, Alice writes at x what y's copy then lacks.
    await stop(servers[1]);
    await send(alice, "only at x");
    await expect.poll(() => count(x, "SELECT count(*) FROM messages WHERE space = 0 AND NOT control")).toBe("2");

    // x stops while Alice's engine reads its clock 16 minutes back, so it
    // finds x out of reach since then, as if the app had waited for its
    // failover; its clock is right again before it reads y's copy. y,
    // back, can't reach x, and its record of when it last did is set back
    // as far. y's stopped process may still hold its copy's lease, which
    // a new process takes only once it lapsed, 90 seconds on: it lapses
    // now.
    await clockOf(alice).evaluate(() => ((self as unknown as { __shift: number }).__shift = -16 * 60_000));
    await stop(servers[0]);
    count(y, "UPDATE spaces SET progress_at = NULL WHERE replica");
    servers[1] = await startServer(y.db, y.domain, y.port, { ...peers, MOOSE_NETWORK: invite });
    const unreached = "SELECT count(*) FROM spaces WHERE replica AND hub_unreachable_since IS NOT NULL";
    await expect.poll(() => count(y, unreached), { timeout: 10_000, intervals: [200] }).toBe("1");
    count(y, "UPDATE spaces SET hub_unreachable_since = now() - interval '16 minutes' WHERE replica");
    await clockOf(alice).evaluate(() => ((self as unknown as { __shift: number }).__shift = 0));

    // Alice's app fails the community over to y, where it lands as hub.
    const landed = "SELECT count(*) FROM spaces WHERE kind = 0 AND landed AND NOT replica";
    await expect.poll(() => count(y, landed), { timeout: 120_000, intervals: [2_000] }).toBe("1");
    // Both apps follow it there and write.
    let tries = 0;
    await expect(async () => {
      tries += 1;
      await send(alice, `after the failover (${tries})`);
      await expect(log(dave).getByText(/^after the failover/).first()).toBeVisible({ timeout: 10_000 });
    }).toPass({ timeout: 120_000 });
    tries = 0;
    await expect(async () => {
      tries += 1;
      await send(dave, `dave after the failover (${tries})`);
      await expect(log(alice).getByText(/^dave after the failover/).first()).toBeVisible({ timeout: 10_000 });
    }).toPass({ timeout: 90_000 });

    // x is back: Alice wrote there after her report's start, which the
    // failover doesn't hold, so x refuses it; y gives way, and both apps
    // return to x's space 0.
    servers[0] = await startServer(x.db, x.domain, x.port, keeps);
    await expect
      .poll(() => count(y, "SELECT count(*) FROM spaces WHERE superseded IS NOT NULL"), { timeout: 120_000, intervals: [2_000] })
      .toBe("1");
    tries = 0;
    await expect(async () => {
      tries += 1;
      await send(alice, `back at x (${tries})`);
      await expect(log(dave).getByText(/^back at x/).first()).toBeVisible({ timeout: 10_000 });
    }).toPass({ timeout: 180_000 });
    expect(Number(count(x, "SELECT count(*) FROM messages WHERE space = 0 AND NOT control"))).toBeGreaterThan(2);
    // Dave, at home on z, takes part under a member key: neither x nor y,
    // which he followed the community to and back from, saw his account.
    for (const s of [x, y]) expect(count(s, "SELECT count(*) FROM identities WHERE address LIKE 'dave@%'")).toBe("0");
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

test("a member whose home keeps no copy reads a conversation from its server's network while its server is stopped", async ({
  browser,
}) => {
  test.setTimeout(360_000);
  // Alice's home hosts her conversation with Bob and keeps a network
  // listing two more servers, which join it; Bob's home keeps no copy.
  // The first of them (w, first in the log) is stopped with Alice's
  // server, so Bob's app must look past it to z.
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y, z, w] = [at(60, "nx"), at(61, "ny"), at(62, "nz"), at(63, "nw")];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  const peers = { MOOSE_PEER_ORIGINS: [x, y, z, w].map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(",") };
  const keeps = { ...peers, MOOSE_NETWORK_SERVERS: `${w.domain},${z.domain}` };
  for (const s of [x, y, z, w]) freshDatabase(s.db);
  const servers = [await startServer(x.db, x.domain, x.port, keeps), await startServer(y.db, y.domain, y.port, peers)];
  const contexts: BrowserContext[] = [];
  try {
    const invite = execFileSync("../target/debug/moosed", ["network-invite"], {
      env: { ...process.env, MOOSE_DATABASE_URL: databaseUrl(x.db), MOOSE_DOMAIN: x.domain, ...keeps },
    })
      .toString()
      .trim();
    servers.push(await startServer(z.db, z.domain, z.port, { ...peers, MOOSE_NETWORK: invite }));
    servers.push(await startServer(w.db, w.domain, w.port, { ...peers, MOOSE_NETWORK: invite }));
    // It found the others down, and would ask for their cards again only a
    // minute later, which the test of a conversation's copies above waits for.
    await stop(servers[0]);
    servers[0] = await startServer(x.db, x.domain, x.port, keeps);
    await expect
      .poll(() => fetch(`http://127.0.0.1:${x.port}/v1/network`).then((r) => r.json()), { timeout: 90_000, intervals: [200] })
      .toEqual({ servers: [w.domain, z.domain] });
    const browserFor = async () => {
      const context = await browser.newContext();
      contexts.push(context);
      for (const s of [x, y, z, w]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`) }),
        );
      }
      // A server the device knows only by its domain (w and z, named in
      // the log) is reached at its port, as the routes above do for
      // requests.
      await context.route(ENGINE_WORKER, async (route) => {
        const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
        const headers = { ...response.headers() };
        delete headers["content-encoding"];
        delete headers["content-length"];
        headers["cache-control"] = "no-store";
        const body = socketsAtPorts({ [z.domain]: z.port, [w.domain]: w.port }) + (await response.text());
        await route.fulfill({ status: response.status(), headers, body });
      });
      return context.newPage();
    };
    const found = async (page: Page, s: typeof x, community: string, name: string) => {
      await page.goto(setupLink(s.db, s.domain, origin(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      const instead = page.getByRole("button", { name: "Use a password instead" });
      if (await instead.isVisible()) await instead.click();
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    };
    const toHome = (page: Page) =>
      page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    const alice = await browserFor();
    await found(alice, x, "Lantern club", "Alice");
    let bob = await browserFor();
    await found(bob, y, "Harbour club", "Bob");
    await toHome(bob);
    await bob.getByLabel("Add a friend by their address").fill(`alice@${x.domain}`);
    await bob.getByRole("button", { name: "Send request" }).click();
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    await alice.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    await alice.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click({ timeout: 60_000 });
    const aliceLog = alice.getByRole("log", { name: "Messages in Bob" });
    await expect(aliceLog.getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    const openAlice = () =>
      bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Alice/ }).click({ timeout: 60_000 });
    await openAlice();
    await expect(bob.getByRole("log", { name: "Messages in Alice" }).getByText("Say hello!")).toBeVisible({ timeout: 60_000 });

    // Copies on members' homes off, on the network on.
    await expect(await where(alice)).toContainText(`${x.domain} is in a network with ${w.domain}, ${z.domain}`, { timeout: 60_000 });
    await (await where(alice)).getByRole("button", { name: "Stop keeping copies", exact: true }).click();
    await expect(await where(bob)).toContainText(`Its history depends on ${x.domain} alone`, { timeout: 30_000 });
    await (await where(alice)).getByRole("button", { name: `Keep copies on ${x.domain}'s network` }).click();
    await expect(await where(bob)).toContainText(`Copies are also kept on ${w.domain}, ${z.domain}.`, { timeout: 30_000 });
    for (const page of [alice, bob]) await shut(page);
    // Bob's page is closed while Alice writes again, so only a copy holds
    // that for him, and only what his device kept of the log names z. It
    // saves in order: once a text he sends next, in Harbour club, is
    // stored, the log his page shows is kept too.
    await bob.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Harbour club/ }).click();
    await send(bob, "bob was here");
    await expect(log(bob).getByText("bob was here")).toBeVisible({ timeout: 30_000 });
    await expect(log(bob).locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });
    await bob.close();
    await alice.getByRole("textbox", { name: "Message Bob" }).fill("the boat leaves at six");
    await alice.getByRole("textbox", { name: "Message Bob" }).press("Enter");
    await expect(aliceLog.getByText("the boat leaves at six")).toBeVisible({ timeout: 30_000 });
    // Shown while it is still being sent: her server holds it from here.
    await expect(aliceLog.locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });
    const texts = (s: typeof x, which: string) =>
      execFileSync("psql", [
        databaseUrl(s.db),
        "-tAc",
        `SELECT count(*) FROM messages m JOIN spaces s ON s.id = m.space WHERE s.kind = 1 AND ${which} AND NOT m.control`,
      ])
        .toString()
        .trim();
    await expect
      .poll(() => texts(z, "s.replica AND s.copied_at IS NOT NULL"), { timeout: 90_000, intervals: [2_000] })
      .toBe(texts(x, "s.landed"));
    expect(texts(y, "s.replica")).toBe("0");
    await stop(servers[0]);
    await stop(servers[3]);

    // Opened again, Bob's app reads it from the network's copy.
    bob = await contexts[1].newPage();
    await bob.goto(origin(y));
    await toHome(bob);
    await openAlice();
    await expect(bob.getByRole("log", { name: "Messages in Alice" }).getByText("the boat leaves at six")).toBeVisible({
      timeout: 60_000,
    });
    await expect(
      bob.getByRole("status").filter({ hasText: `${x.domain} can't be reached, so this is the history ${z.domain} keeps` }),
    ).toBeVisible();
    await expect(bob.getByRole("textbox", { name: "Message Alice" })).toBeDisabled();

    // Once Alice's server is back, Bob's app returns to it.
    servers[0] = await startServer(x.db, x.domain, x.port, keeps);
    await expect(bob.getByRole("textbox", { name: "Message Alice" })).toBeEnabled({ timeout: 60_000 });
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

/// Prepended to the engine worker's script: its WebSockets to each of
/// `ports`' domains, named without a port, go to that domain's port.
function socketsAtPorts(ports: Record<string, number>): string {
  return `(() => {
  const ports = ${JSON.stringify(ports)};
  const Real = self.WebSocket;
  self.WebSocket = class extends Real {
    constructor(url, protocols) {
      const u = new URL(url);
      if (!u.port && ports[u.hostname]) u.port = String(ports[u.hostname]);
      super(u.toString(), protocols);
    }
  };
})();
`;
}

/// Prepended to the engine worker's script: its clock reads
/// `self.__shift` milliseconds from the real one, so a test can let the
/// app measure at other hours of the day.
const SHIFTED_CLOCK = `(() => {
  const real = Date.now.bind(Date);
  self.__shift = 0;
  Date.now = () => real() + self.__shift;
})();
`;

test("a conversation moves by itself to the server its members have reached far sooner for a day", async ({ browser }) => {
  test.setTimeout(300_000);
  // Alice's home hosts her conversation with Bob; from both their devices
  // Bob's home answers 200 ms sooner. Neither asks for a move.
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y] = [at(30, "p"), at(31, "q")];
  const origin = (s: typeof x) => `http://${s.domain}:${s.port}`;
  const peers = { MOOSE_PEER_ORIGINS: [x, y].map((s) => `${s.domain}=http://127.0.0.1:${s.port}`).join(",") };
  freshDatabase(x.db);
  freshDatabase(y.db);
  const servers = [await startServer(x.db, x.domain, x.port, peers), await startServer(y.db, y.domain, y.port, peers)];
  const contexts: BrowserContext[] = [];
  try {
    const browserFor = async () => {
      const context = await browser.newContext();
      contexts.push(context);
      for (const s of [x, y]) {
        await context.route(
          (url) => url.host === s.domain,
          (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin(s)}/`) }),
        );
      }
      await context.route(
        (url) => url.hostname === x.domain && url.pathname === "/v1/probe",
        async (route) => {
          await new Promise((done) => setTimeout(done, 200));
          await route.fallback();
        },
      );
      await context.route(ENGINE_WORKER, async (route) => {
        const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
        const headers = { ...response.headers() };
        delete headers["content-encoding"];
        delete headers["content-length"];
        headers["cache-control"] = "no-store";
        await route.fulfill({ status: response.status(), headers, body: SHIFTED_CLOCK + (await response.text()) });
      });
      return context.newPage();
    };
    const found = async (page: Page, s: typeof x, community: string, name: string) => {
      await page.goto(setupLink(s.db, s.domain, origin(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
    };
    const toHome = (page: Page) =>
      page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    const alice = await browserFor();
    await found(alice, x, "Lantern club", "Alice");
    const bob = await browserFor();
    await found(bob, y, "Harbour club", "Bob");

    // Bob asks Alice to be friends; she accepts, so their conversation is
    // on her server.
    await toHome(bob);
    await bob.getByLabel("Add a friend by their address").fill(`alice@${x.domain}`);
    await bob.getByRole("button", { name: "Send request" }).click();
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    await alice.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    await alice.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click({ timeout: 60_000 });
    const aliceLog = alice.getByRole("log", { name: "Messages in Bob" });
    await expect(aliceLog.getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    // Here each server answers at a port, which an app learns from a
    // server it already uses: Alice joins Bob's community.
    await toHome(bob);
    await bob.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Harbour club/ }).click();
    await bob.getByRole("button", { name: "Invite people" }).click();
    const invite = await bob.getByLabel("Community invite link").inputValue();
    await bob.getByRole("button", { name: "Close" }).click();
    await alice.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Add a server" }).click();
    await alice.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(invite);
    await alice.getByRole("dialog", { name: "Add a server" }).getByRole("button", { name: "Continue" }).click();
    await alice.getByRole("dialog", { name: "Join Harbour club" }).getByRole("button", { name: "Join Harbour club" }).click();
    await expect(alice.getByRole("heading", { name: "Harbour club" })).toBeVisible({ timeout: 30_000 });
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Bob/ }).click({ timeout: 30_000 });
    await toHome(bob);
    await bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Alice/ }).click({ timeout: 30_000 });
    await expect(await where(bob)).toContainText(`This conversation is on ${x.domain}.`, { timeout: 30_000 });

    await shut(bob);
    // Each app measures the servers once the conversation has a message,
    // and shares what it found with the other as a control message.
    const measured = () =>
      Number(execFileSync("psql", [databaseUrl(x.db), "-tAc", "SELECT count(*) FROM messages WHERE control"]).toString().trim());
    let before = measured();
    await alice.getByRole("textbox", { name: "Message Bob" }).fill("meet at the harbour?");
    await alice.getByRole("textbox", { name: "Message Bob" }).press("Enter");
    const bobLog = bob.getByRole("log", { name: "Messages in Alice" });
    await expect(bobLog.getByText("meet at the harbour?")).toBeVisible({ timeout: 30_000 });
    await expect.poll(measured, { timeout: 60_000 }).toBeGreaterThanOrEqual(before + 2);
    // Both apps again 30, 20 and 10 hours ago, by their clocks.
    const clockOf = (page: Page) => {
      const worker = page.workers().find((w) => ENGINE_WORKER.test(w.url()));
      if (!worker) throw new Error("The page's engine worker isn't running.");
      return worker;
    };
    for (const hours of [-30, -20, -10]) {
      before = measured();
      for (const page of [alice, bob]) {
        await clockOf(page).evaluate((ms) => ((self as unknown as { __shift: number }).__shift = ms), hours * 3_600_000);
      }
      await expect.poll(measured, { timeout: 60_000 }).toBeGreaterThanOrEqual(before + 2);
    }
    // Back to now: Bob's home has been far nearer them both for a day, so
    // the app whose turn it is moves the conversation there, and both
    // follow it.
    for (const page of [alice, bob]) {
      await clockOf(page).evaluate(() => ((self as unknown as { __shift: number }).__shift = 0));
    }
    await expect(await where(bob)).toContainText(`This conversation is on ${y.domain}.`, { timeout: 90_000 });
    await expect(await where(alice)).toContainText(`This conversation is on ${y.domain}.`, { timeout: 60_000 });
    for (const page of [alice, bob]) await shut(page);
    const moved = (s: typeof x) =>
      execFileSync("psql", [databaseUrl(s.db), "-tAc", "SELECT count(*) FROM spaces WHERE kind = 1 AND landed"]).toString().trim();
    await expect.poll(() => moved(y), { timeout: 30_000 }).toBe("1");

    // The next messages go through Bob's home.
    await bob.getByRole("textbox", { name: "Message Alice" }).fill("on my way");
    await bob.getByRole("textbox", { name: "Message Alice" }).press("Enter");
    await expect(aliceLog.getByText("on my way")).toBeVisible({ timeout: 30_000 });
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

test("someone makes an account by open sign-up with a password, a friend sees their profile, and they replace their recovery key", async ({
  browser,
}) => {
  test.setTimeout(240_000);
  const s = { port: PORT + 60, domain: "o.localhost", db: `${DB}_o` };
  const origin = `http://${s.domain}:${s.port}`;
  freshDatabase(s.db);
  const server = await startServer(s.db, s.domain, s.port, { MOOSE_OPEN_SIGNUP: "true" });
  const contexts: BrowserContext[] = [];
  try {
    const browserFor = async () => {
      const { context, page } = await person(browser);
      contexts.push(context);
      await context.route(
        (url) => url.host === s.domain,
        (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `${origin}/`) }),
      );
      return page;
    };
    const sql = (statement: string) => execFileSync("psql", [databaseUrl(s.db), "-tAc", statement]).toString().trim();
    const toHome = (page: Page) =>
      page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ }).click({ timeout: 30_000 });
    const recoveryShown = async (page: Page) => {
      const dialog = page.getByRole("dialog", { name: "Save your recovery key" });
      return (await dialog.locator("code.recovery-key").textContent({ timeout: 30_000 }))!;
    };

    // Before its owner claims it, the server offers no sign-up.
    const early = await browserFor();
    await early.goto(origin);
    await expect(early.getByRole("heading", { name: "Already have an account here?" })).toBeVisible();
    await expect(early.getByRole("button", { name: "Create an account" })).toHaveCount(0);

    // A password is offered first; a passkey is the other choice.
    const alice = await browserFor();
    await alice.goto(setupLink(s.db, s.domain, origin));
    await alice.getByLabel("Community name").fill("Lighthouse");
    await alice.getByLabel("What should people call you?").fill("Alice");
    await expect(alice.getByRole("button", { name: "Use a passkey instead" })).toBeVisible();
    await alice.getByLabel("Choose a password").fill("correct horse battery");
    await alice.getByRole("button", { name: "Create community" }).click();
    await expect(alice.getByRole("heading", { name: "Lighthouse" })).toBeVisible({ timeout: 30_000 });
    expect(sql("SELECT count(*) FROM passkeys")).toBe("0");

    // Bob makes an account with no invite; it joins no community.
    const bob = await browserFor();
    await bob.goto(origin);
    await bob.getByRole("button", { name: "Create an account" }).click();
    await bob.getByLabel("What should people call you?").fill("Bob");
    await bob.getByLabel("Choose a password").fill("battery staple horse");
    await bob.getByRole("button", { name: "Create account" }).click();
    await expect(bob.getByRole("region", { name: "Your friends" })).toBeVisible({ timeout: 30_000 });
    await screen(bob, "20-open-signup-home");
    expect(sql("SELECT count(*) FROM home_accounts")).toBe("2");
    await expect(bob.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Lighthouse/ })).toHaveCount(0);
    const firstRecovery = await readsKey(bob);

    // Friends, then a direct conversation.
    await bob.getByLabel("Add a friend by their address").fill(`alice@${s.domain}`);
    await bob.getByRole("button", { name: "Send request" }).click();
    await toHome(alice);
    await alice.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    await alice.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    await alice.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click({ timeout: 60_000 });

    // Alice fills in her profile: a picture, a description and a new
    // display name.
    const profile = await settingsOf(alice, "Profile");
    // A 2x2 PNG.
    const png = Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGM4YaMBRAwQCgAjXgSxbgN+HAAAAABJRU5ErkJggg==",
      "base64",
    );
    await profile.locator('input[type="file"]').setInputFiles({ name: "me.png", mimeType: "image/png", buffer: png });
    await expect(profile.locator("img.avatar")).toBeVisible();
    await profile.getByLabel("Display name").fill("Alice Lamp");
    await profile.getByLabel("About you").fill("Keeps the light on.");
    await screen(alice, "21-edit-profile");
    await alice.getByRole("button", { name: "Save", exact: true }).click();
    // It says "Saving…" until the server has it.
    await expect(alice.getByRole("button", { name: /^(Save|Saving…)$/ })).toHaveCount(0, { timeout: 30_000 });
    // And her status message, which clears by itself, with her state.
    await profile.getByRole("button", { name: "Set…" }).click();
    const said = alice.getByRole("dialog", { name: "Status message" });
    await said.getByLabel("What's going on?").fill("Out sailing");
    await said.getByRole("button", { name: "Save" }).click();
    await expect(said).toHaveCount(0);
    await closeSettings(alice);
    await alice.getByRole("button", { name: /^Alice Lamp\b.*, Online$/ }).click();
    await alice.getByRole("dialog", { name: "Your status" }).getByRole("radio", { name: /^Do not disturb/ }).check();
    await alice.keyboard.press("Escape");
    await expect.poll(() => sql("SELECT count(*) FROM home_accounts WHERE quiet_until IS NOT NULL")).toBe("1");
    // The server holds the profile only sealed, at one padded size.
    const stored = sql("SELECT encode(sealed, 'escape') FROM profiles");
    expect(stored).not.toContain("Keeps the light on.");
    expect(sql("SELECT length(sealed) FROM profiles")).toBe(String(48 * 1024 + 40));

    const aliceLog = alice.getByRole("log", { name: "Messages in Bob" });
    await expect(aliceLog.getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
    await alice.getByRole("textbox", { name: "Message Bob" }).fill("ahoy");
    await alice.getByRole("textbox", { name: "Message Bob" }).press("Enter");
    await expect(aliceLog.getByText("ahoy")).toBeVisible({ timeout: 30_000 });

    // Bob reads her message, which carries the key to her profile.
    await bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Alice/ }).click({ timeout: 60_000 });
    const bobLog = bob.getByRole("log", { name: /^Messages in Alice/ });
    await expect(bobLog.getByText("ahoy")).toBeVisible({ timeout: 30_000 });
    await expect(bobLog.locator("img.avatar").first()).toBeVisible({ timeout: 30_000 });
    await bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Friends/ }).click();
    const friends = bob.getByRole("region", { name: "Your friends" });
    await expect(friends.getByText("Out sailing")).toBeVisible({ timeout: 30_000 });
    await expect(friends.locator(".status-mark.dnd")).toBeVisible({ timeout: 30_000 });
    // Gone at once for Bob as she clears it, and offline as she chooses.
    await alice.getByRole("button", { name: /^Alice Lamp\b.*, Do not disturb$/ }).click();
    const own = alice.getByRole("dialog", { name: "Your status" });
    await own.getByRole("button", { name: "Clear your status message" }).click();
    await expect(friends.getByText("Out sailing")).toHaveCount(0, { timeout: 30_000 });
    await own.getByRole("radio", { name: /^Appear offline/ }).check();
    await expect(friends.locator(".status-mark.offline")).toBeVisible({ timeout: 30_000 });
    await own.getByRole("radio", { name: "Online" }).check();
    await expect(friends.locator(".status-mark.online")).toBeVisible({ timeout: 30_000 });
    await alice.keyboard.press("Escape");
    // Away by herself, as her only device goes unused, and back with it.
    await alice.clock.setSystemTime(Date.now() + 11 * 60_000);
    await expect(friends.locator(".status-mark.away")).toBeVisible({ timeout: 45_000 });
    await alice.mouse.move(300, 300);
    await expect(friends.locator(".status-mark.online")).toBeVisible({ timeout: 30_000 });
    await expect(friends.locator("img.avatar")).toBeVisible();
    await screen(bob, "22-friend-profile");

    // Bob replaces his recovery key: this device still has the first, so
    // it isn't asked for. The new one shows for saving.
    const recoveryOf = () => sql(`SELECT encode(i.recovery_key, 'hex') FROM identities i JOIN home_accounts a USING (identity_key) WHERE a.name = 'bob'`);
    const pinned = recoveryOf();
    let bobSettings = await settingsOf(bob, "Recovery");
    await bobSettings.getByRole("button", { name: "Replace recovery key…" }).click();
    let replace = bob.getByRole("dialog", { name: "New recovery key" });
    await expect(replace.getByText("This device still has your current recovery key")).toBeVisible();
    await replace.getByRole("button", { name: "Make a new key" }).click();
    await expect(replace).toHaveCount(0, { timeout: 30_000 });
    const secondRecovery = await recoveryShown(bob);
    expect(secondRecovery).not.toBe(firstRecovery);
    expect(recoveryOf()).not.toBe(pinned);
    await savesKey(bob);
    await closeSettings(bob);
    // Only what this browser may delete is left of it.
    if (!WEBKIT) await bob.getByRole("region", { name: "Finish setting up" }).getByRole("button", { name: "Hide" }).click();
    await expect(bob.getByRole("region", { name: "Finish setting up" })).toHaveCount(0);

    // Now it asks for the current key, and the replaced one opens nothing.
    bobSettings = await settingsOf(bob, "Recovery");
    await bobSettings.getByRole("button", { name: "Replace recovery key…" }).click();
    replace = bob.getByRole("dialog", { name: "New recovery key" });
    await replace.getByLabel("Your current recovery key").fill(firstRecovery);
    await replace.getByRole("button", { name: "Make a new key" }).click();
    await expect(replace.getByRole("alert")).toHaveText("That isn't your recovery key.");
    await replace.getByLabel("Your current recovery key").fill(secondRecovery);
    await replace.getByRole("button", { name: "Make a new key" }).click();
    await expect(replace).toHaveCount(0, { timeout: 30_000 });
    expect(await recoveryShown(bob)).not.toBe(secondRecovery);
    await savesKey(bob);
    await closeSettings(bob);

    // The conversation goes on: its log follows Bob's new recovery key.
    await bob.getByRole("navigation", { name: "Conversations" }).getByRole("button", { name: /^Alice/ }).click();
    await bob.getByRole("textbox", { name: /^Message Alice/ }).fill("still me");
    await bob.getByRole("textbox", { name: /^Message Alice/ }).press("Enter");
    await expect(aliceLog.getByText("still me")).toBeVisible({ timeout: 30_000 });
  } finally {
    for (const context of contexts) await context.close();
    await stop(server);
  }
});

test("a replaced recovery key opens the account's vault, and still changes keys in a community at another server", async ({
  browser,
}) => {
  test.setTimeout(180_000);
  const at = (n: number, name: string) => ({ port: PORT + n, domain: `${name}.localhost`, db: `${DB}_${name}` });
  const [x, y] = [at(62, "r"), at(63, "v")];
  freshDatabase(x.db);
  freshDatabase(y.db);
  const peers = { MOOSE_PEER_ORIGINS: originsOf([x, y]) };
  const servers = [await startServer(x.db, x.domain, x.port, peers), await startServer(y.db, y.domain, y.port, peers)];
  const contexts: BrowserContext[] = [];
  try {
    const found = async (s: typeof x, community: string, name: string) => {
      const { context, page } = await person(browser);
      contexts.push(context);
      await page.goto(setupLink(s.db, s.domain, `http://${s.domain}:${s.port}`));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
      return page;
    };
    const rosa = await found(x, "Rowing", "Rosa");
    const vera = await found(y, "Velo", "Vera");
    await vera.getByRole("button", { name: "Invite people" }).click();
    const invite = await vera.getByLabel("Community invite link").inputValue();
    await vera.getByRole("button", { name: "Close" }).click();

    // Away from her home, Rosa takes part under a key of its own, whose
    // recovery key is sealed to her first one.
    await rosa.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Add a server" }).click();
    const add = rosa.getByRole("dialog", { name: "Add a server" });
    await add.getByLabel("Invite link").fill(invite);
    await add.getByRole("button", { name: "Continue" }).click();
    await rosa.getByRole("dialog", { name: "Join Velo" }).getByRole("button", { name: "Join Velo" }).click();
    await expect(rosa.getByRole("heading", { name: "Velo" })).toBeVisible({ timeout: 30_000 });

    await (await settingsOf(rosa, "Recovery")).getByRole("button", { name: "Replace recovery key…" }).click();
    const replace = rosa.getByRole("dialog", { name: "New recovery key" });
    await replace.getByRole("button", { name: "Make a new key" }).click();
    // The new one shows next, for saving.
    const save = rosa.getByRole("dialog", { name: "Save your recovery key" });
    const recovery = (await save.locator("code.recovery-key").textContent({ timeout: 30_000 }))!;
    await savesKey(rosa);
    await closeSettings(rosa);
    const opensVault = async () => {
      await expect((await settingsOf(rosa, "Recovery")).getByText("opens what your server keeps for you")).toBeVisible({ timeout: 30_000 });
      await closeSettings(rosa);
    };
    await opensVault();

    await (await settingsOf(rosa, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    const change = rosa.getByRole("dialog", { name: "Change keys" });
    await change.getByLabel("Recovery key").fill(recovery);
    await change.getByLabel("New password").fill("staple horse battery");
    // Who takes part at the other server, by key: Vera and Rosa.
    const known = () => execFileSync("psql", [databaseUrl(y.db), "-tAc", "SELECT count(*) FROM identities"]).toString().trim();
    expect(known()).toBe("2");
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(change).toHaveCount(0, { timeout: 60_000 });
    await closeSettings(rosa);
    await opensVault();
    await rosa.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Velo/ }).click();
    // The community's names come back with the first message.
    await send(vera, "still here?");
    await expect(log(rosa).getByText("still here?")).toBeVisible({ timeout: 60_000 });
    await send(rosa, "under new keys");
    await expect(log(vera).getByText("under new keys")).toBeVisible({ timeout: 60_000 });
    expect(known()).toBe("3");

    // The key as someone saved it, tried on what the home holds.
    await (await settingsOf(rosa, "Recovery")).getByRole("button", { name: "Check recovery key…" }).click();
    const check = rosa.getByRole("dialog", { name: "Check your recovery key" });
    await check.getByLabel("Recovery key").fill("not my recovery key");
    await check.getByRole("button", { name: "Check", exact: true }).click();
    await expect(check.getByRole("alert")).toHaveText("That isn't your recovery key.");
    await check.getByLabel("Recovery key").fill(recovery);
    await check.getByRole("button", { name: "Check", exact: true }).click();
    await expect(check.getByRole("status")).toContainText("it opens what your server keeps for you", { timeout: 30_000 });
  } finally {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  }
});

const LONG_NAME = "Quinn-Alexandrina Featherstonehaugh";

/// Quinn, at home on one server with two browsers signed in, starts to move
/// their home to another whose community they are in: `page` and `laptop`
/// are the browsers, `moving` the new home's window, open on its form.
/// With `ended`, the browsers' sign-ins at the first server end before.
/// With `long`, the browsers are phones, and Quinn goes by a long name.
/// `founder` is who the other community is of: with the same name, Quinn's
/// account gets another there. `phone` runs in every page of Quinn's first
/// browser before all else, and `before` with that page before the move.
async function startedMove(
  browser: Browser,
  ports: number,
  names: [string, string],
  {
    ended = false,
    long = false,
    founder = long ? LONG_NAME : "Yves",
    phone,
    before,
  }: { ended?: boolean; long?: boolean; founder?: string; phone?: () => void; before?: (page: Page, invite: string) => Promise<void> } = {},
) {
  const [x, y] = names.map((name, i) => ({ port: PORT + ports + i, domain: `${name}.localhost`, db: `${DB}_move${ports + i}` }));
  const who = long ? LONG_NAME : "Quinn";
  const servers: Awaited<ReturnType<typeof startServer>>[] = [];
  const contexts: BrowserContext[] = [];
  const end = async () => {
    for (const context of contexts) await context.close();
    for (const server of servers) await stop(server);
  };
  const originOf = (s: typeof x) => `http://${s.domain}:${s.port}`;
  try {
    for (const s of [x, y]) {
      freshDatabase(s.db);
      servers.push(await startServer(s.db, s.domain, s.port, { MOOSE_PEER_ORIGINS: originsOf([x, y]) }));
    }
    const found = async (s: typeof x, community: string, name: string) => {
      const { context, page } = await person(browser, true, long);
      contexts.push(context);
      if (phone && s === x) await context.addInitScript(phone);
      await page.goto(setupLink(s.db, s.domain, originOf(s)));
      await page.getByLabel("Community name").fill(community);
      await page.getByLabel("What should people call you?").fill(name);
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await page.getByRole("button", { name: "Create community" }).click();
      await expect(page.getByRole("heading", { name: community })).toBeVisible({ timeout: 30_000 });
      return page;
    };
    const page = await found(x, "Quilting", who);
    const name = execFileSync("psql", [databaseUrl(x.db), "-tAc", "SELECT name FROM home_accounts"]).toString().trim();
    const other = await found(y, "Yarn", founder);
    await other.getByRole("button", { name: "Invite people" }).click();
    const invite = await other.getByLabel("Community invite link").inputValue();
    await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Add a server" }).click();
    const add = page.getByRole("dialog", { name: "Add a server" });
    await add.getByLabel("Invite link").fill(invite);
    await add.getByRole("button", { name: "Continue" }).click();
    await page.getByRole("dialog", { name: "Join Yarn" }).getByRole("button", { name: "Join Yarn" }).click();
    await expect(page.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });

    const { context, page: laptop } = await person(browser, true, long);
    contexts.push(context);
    await laptop.goto(originOf(x));
    await expect(laptop.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    await laptop.getByLabel("Your name here").fill(name);
    await laptop.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(laptop, await keptCode(page));
    await laptop.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(laptop.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });

    await expect(devicesIn(await settingsOf(page, "Devices"))).toHaveCount(2, { timeout: 30_000 });
    await closeSettings(page);
    if (ended) execFileSync("psql", [databaseUrl(x.db), "-qc", "UPDATE account_sessions SET expires_at = now() - interval '1 minute', proved_device = NULL"]);
    await before?.(page, invite);
    await (await settingsOf(page, "Account")).getByRole("button", { name: "Move home…" }).click();
    await expect(page.getByRole("dialog", { name: "Move home" }).getByRole("status")).toHaveCount(ended ? 1 : 0, { timeout: 30_000 });
    if (ended && !long) await screen(page, "48-move-untold");
    if (long) await phones(page, page.getByRole("dialog", { name: "Move home" }), "50-phone-move-home");
    const moving = await moveHome(page.getByRole("dialog", { name: "Move home" }));
    await expect(moving.getByRole("heading", { name: `Make ${y.domain} your home` })).toBeVisible({ timeout: 30_000 });
    await moving.getByLabel("Choose a password").fill("correct horse battery staple");
    /// The address the first server serves for Quinn, who may have got a name
    /// with a number at the second.
    const serves = async () =>
      new RegExp(`${name}\\d*@[a-z.-]+localhost`).exec(
        Buffer.from(await servedDocument(`http://127.0.0.1:${x.port}`, name), "base64").toString("latin1"),
      )?.[0];
    // The first server goes down, and comes back.
    const stopFirst = () => stop(servers[0]);
    const startFirst = async () => {
      servers[0] = await startServer(x.db, x.domain, x.port, { MOOSE_PEER_ORIGINS: originsOf([x, y]) });
    };
    return { page, laptop, moving, serves, here: `${name}@${x.domain}`, there: `${name}@${y.domain}`, stopFirst, startFirst, end };
  } catch (error) {
    await end();
    throw error;
  }
}

test("in the Android app a move tells the old home before the app goes on, and notifications go along", async ({ browser }) => {
  test.setTimeout(240_000);
  // The app's side (MoveWindow.java, PushBridge.java, KeyBridge.java), stood in for.
  const phone = () => {
    type Bridge = { onmessage: ((event: { data: string }) => void) | null; postMessage(said: string): void };
    const said: string[] = [];
    const bridge = (answer: (said: string) => string | null): Bridge => {
      const its: Bridge = {
        onmessage: null,
        postMessage(text) {
          const data = answer(text);
          if (data !== null) setTimeout(() => its.onmessage?.({ data }));
        },
      };
      return its;
    };
    const answered = (fields: object) => (text: string) => {
      const [id, call] = text.split(" ");
      if (call === "off") said.push("off");
      return JSON.stringify({ id, ...fields });
    };
    Object.assign(globalThis, { appHeard: said, mooseKeys: bridge(answered({ kind: "none", run: "1" })) });
    // The window for the move has only this besides.
    if (opener) return void Object.assign(globalThis, { mooseMoving: bridge((text) => (text === "used" || said.push(text), null)) });
    Object.assign(globalThis, {
      moosePush: bridge(answered({ allowed: "yes", by: null, endpoint: null, error: "none" })),
      mooseMove: bridge((text) => (said.push(text), text.startsWith("open ") ? "ready" : null)),
    });
  };
  const notifies = async (page: Page) => (await settingsOf(page, "Notifications")).getByRole("checkbox", { name: "Show notifications" });
  const before = async (page: Page) => {
    await (await notifies(page)).check();
    // Its state comes back from the worker.
    const text = page.getByRole("checkbox", { name: "Show message text" });
    await text.click();
    await expect(text).not.toBeChecked();
    await closeSettings(page);
  };
  const { page, moving, serves, there, end } = await startedMove(browser, 76, ["qk", "ql"], { phone, before });
  const heard = (at = page) => at.evaluate(() => (globalThis as unknown as { appHeard: string[] }).appHeard);
  try {
    expect((await heard()).at(-1)).toBe(`open ${new URL(moving.url()).origin}/move`);
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    expect(await heard(moving)).toEqual(["failed", "making"]);
    // What the app goes by, to take the window for the new home's.
    expect(new URL(moving.url()).pathname).toBe("/");
    await expect.poll(async () => (await heard()).at(-1), { timeout: 30_000 }).toBe("done");
    expect(await serves()).toBe(there);
    expect((await heard()).slice(-2, -1)).toEqual(["off"]);
    await page.getByRole("dialog", { name: "Move home" }).getByRole("button", { name: "Done" }).click();
    await closeSettings(page);
    await expect(await notifies(page)).not.toBeChecked();
    // The app then ends both pages, and opens the new home's.
    const url = moving.url();
    await page.close();
    await moving.close();
    const app = await moving.context().newPage();
    await app.goto(url);
    await expect(app.locator("footer.me")).toContainText(there, { timeout: 30_000 });
    await expect(await notifies(app)).toBeChecked();
    await expect(app.getByRole("checkbox", { name: "Show message text" })).not.toBeChecked();
  } finally {
    await end();
  }
});

// A browser sends a request again by itself where the connection went before the answer came.
for (const again of [false, true]) {
  test(`a move whose last answer is lost${again ? ", so that the browser asks again," : ""} says that the account may be there, and signing in there finds it`, async ({ browser }) => {
    test.setTimeout(240_000);
    // Their name is taken at the new home: only the page says which one they got.
    const { page, moving: first, serves, here, end } = await startedMove(browser, 76, ["qm", "qn"], { founder: "Quinn" });
    let moving = first;
    try {
      let lost = 0;
      await moving.context().route("**/v1/account/password/register/finish", async (route) => {
        const url = new URL(route.request().url());
        url.hostname = "127.0.0.1";
        const answer = await route.fetch({ url: url.href });
        expect(answer.ok()).toBe(true);
        lost++;
        if (!again) return route.abort();
        const second = await route.fetch({ url: url.href });
        expect(second.status()).toBe(400);
        await route.fulfill({ response: second });
      });
      await moving.getByRole("button", { name: "Move here" }).click();
      await expect(moving.getByRole("alert")).toContainText("Your account may have been made here all the same.", { timeout: 30_000 });
      expect(lost).toBe(1);
      expect((await moving.getByRole("alert").innerText()).match(/try again/gi)).toHaveLength(1);
      if (again) {
        // Somebody else's try in this browser is none of theirs.
        await moving.evaluate(
          () =>
            new Promise<void>((done, failed) => {
              const opening = indexedDB.open("moose-move-tries");
              opening.onerror = () => failed(opening.error);
              opening.onsuccess = () => {
                const tx = opening.result.transaction("tries", "readwrite");
                tx.objectStore("tries").put({ id: "x", of: "someone else", name: "mallory", by: "password", at: Date.now() });
                tx.oncomplete = () => (opening.result.close(), done());
              };
            }),
        );
        // Another window for the same move knows of it before anything is tried.
        await moving.close();
        await page.getByRole("dialog", { name: "Move home" }).getByRole("button", { name: "Done" }).click();
        await closeSettings(page);
        await (await settingsOf(page, "Account")).getByRole("button", { name: "Move home…" }).click();
        moving = await moveHome(page.getByRole("dialog", { name: "Move home" }));
        await expect(moving.getByText(/your account may have been made here already\..* as quinn\d{4}, with the password you chose when no answer came/)).toBeVisible({ timeout: 30_000 });
        await expect(moving.getByLabel("You'll sign in as")).toHaveValue(/^quinn\d{4}$/);
        await expect(moving.getByText("mallory")).toHaveCount(0);
      }
      // Tried again with another password, which isn't the one it was made with.
      await moving.getByLabel("Choose a password").fill("another horse battery staple");
      await moving.getByRole("button", { name: "Move here" }).click();
      await expect(moving.getByRole("alert")).toContainText("Your account was made here, though no answer came.", { timeout: 30_000 });
      await expect(moving.getByRole("alert")).toContainText("the password you chose when no answer came");
      expect(lost).toBe(1);
      expect(await serves()).toBe(here);
      const name = /sign in at \S+ as (\S+), with/.exec(await moving.getByRole("alert").innerText())![1];
      expect(name).toMatch(/^quinn\d{4}$/);
      await expect(moving.getByLabel("You'll sign in as")).toHaveValue(name);

      // As the page says to do.
      const url = new URL(moving.url());
      const there = `${name}@${url.hostname}`;
      // Loaded anew, the page has no keys any more, and still says it.
      await moving.reload();
      await expect(moving.getByRole("heading", { name: "This move can't go on" })).toBeVisible({ timeout: 30_000 });
      await expect(moving.getByText(`as ${name}, with the password you chose when no answer came`)).toBeVisible();
      await moving.close();
      const home = await page.context().newPage();
      await home.goto(url.origin);
      // Nobody saw the code of that password: it is said with the rest.
      const [, code] = /and account code ([0-9A-Z-]{19})/.exec(await home.getByRole("status").filter({ hasText: "when no answer came" }).innerText())!;
      await expect(home.getByText(`as ${name}, with the password you chose when no answer came`)).toBeVisible({ timeout: 30_000 });
      await home.getByLabel("Your name here").fill(name);
      await home.getByRole("textbox", { name: "Password" }).fill("correct horse battery staple");
      await signInCode(home, code);
      await home.getByRole("button", { name: "Sign in", exact: true }).click();
      await expect(home.locator("footer.me")).toContainText(there, { timeout: 30_000 });
      const kept = () => home.evaluate(async () => (await indexedDB.databases()).some((d) => d.name === "moose-move-tries"));
      expect(await kept()).toBe(again);
      // The page at the old home hears of it, and follows once told so.
      const asked = page.getByRole("region", { name: "Did you move your account?" });
      await page.getByRole("dialog", { name: "Move home" }).getByRole("button", { name: "Done" }).click();
      await closeSettings(page);
      await expect(asked).toContainText(there, { timeout: 60_000 });
      await asked.getByRole("button", { name: "I moved it" }).click();
      await expect(page.getByRole("region", { name: "Your account moved" })).toBeVisible({ timeout: 30_000 });
      await expect.poll(serves, { timeout: 30_000 }).toBe(there);
    } finally {
      await end();
    }
  });
}

test("a moved account's page, closed over and over as it starts its conversations again, loses and doubles none", async ({ browser }) => {
  test.setTimeout(420_000);
  // As the Android app closes the window of a move once the old home knows.
  const names = ["Fay", "Gus", "Hal"];
  const friends: Page[] = [];
  const contexts: BrowserContext[] = [];
  const origins = [`http://qr.localhost:${PORT + 76}`, `http://qs.localhost:${PORT + 77}`];
  const before = async (page: Page, invite: string) => {
    for (const origin of origins) await atItsDomain(page.context(), origin);
    for (const name of names) {
      const { context, page: friend } = await person(browser);
      contexts.push(context);
      for (const origin of origins) await atItsDomain(context, origin);
      await friend.goto(invite);
      await friend.getByLabel("What should people call you?").fill(name);
      await friend.getByLabel("Choose a password").fill("correct horse battery");
      await friend.getByRole("button", { name: "Join Yarn" }).click();
      await expect(friend.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
      await goesTo(friend, /^Home/);
      await friend.getByLabel("Add a friend by their address").fill("quinn@qr.localhost");
      await friend.getByRole("button", { name: "Send request" }).click();
      await goesTo(page, /^Home/);
      await chatsOn(page).getByRole("button", { name: /^Friends/ }).click();
      await page.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
      await chatsOn(page).getByRole("button", { name: new RegExp(`^${name}`) }).click({ timeout: 60_000 });
      await expect(page.getByRole("log", { name: `Messages in ${name}` }).getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
      await expect(chatsOn(friend).getByRole("button", { name: /^Quinn/ })).toBeVisible({ timeout: 60_000 });
      friends.push(friend);
    }
  };
  const { page, moving, serves, there, end } = await startedMove(browser, 76, ["qr", "qs"], { before });
  const sql = (port: number, query: string) => Number(execFileSync("psql", [databaseUrl(`${DB}_move${port}`), "-tAc", query]).toString().trim());
  const started = () => sql(77, "SELECT count(*) FROM spaces WHERE kind = 1 AND NOT replica");
  try {
    expect(sql(76, "SELECT count(*) FROM spaces WHERE kind = 1 AND NOT replica")).toBe(names.length);
    await moving.getByRole("button", { name: "Move here" }).click();
    let open = moving;
    let cuts = 0;
    // Closed right as the server made one, and somewhat later, as it is founded.
    for (const wait of [0, 0, 40, 150]) {
      const had = started();
      await expect.poll(started, { timeout: 60_000, intervals: [10] }).toBeGreaterThan(had).then(() => cuts++, () => undefined);
      if (wait) await open.waitForTimeout(wait);
      await open.close();
      open = await page.context().newPage();
      await open.goto(origins[1]);
    }
    // Else nothing was cut off.
    expect(cuts).toBeGreaterThan(CHROMIUM ? 1 : 0);
    await expect.poll(serves, { timeout: 60_000 }).toBe(there);
    await goesTo(open, /^Home/);
    const listed = (on: Page, name: string, replaced: boolean) =>
      chatsOn(on).getByRole("button", { name: new RegExp(replaced ? `^${name}(, [A-Z][a-z ]+)?, replaced` : `^${name}(, [A-Z][a-z ]+)?(, \\d+ unread messages?)?$`) });
    for (const [i, name] of names.entries()) {
      await expect(listed(open, name, false)).toHaveCount(1, { timeout: 60_000 });
      await expect(listed(open, name, true)).toHaveCount(1, { timeout: 60_000 });
      // Theirs is replaced too, and each hears the other in the new one.
      await expect(listed(friends[i], "Quinn", true)).toHaveCount(1, { timeout: 90_000 });
      await expect(listed(friends[i], "Quinn", false)).toHaveCount(1);
      await listed(friends[i], "Quinn", false).click();
      await friends[i].getByRole("textbox", { name: "Message Quinn" }).fill(`${name} found you`);
      await friends[i].getByRole("textbox", { name: "Message Quinn" }).press("Enter");
      await listed(open, name, false).click();
      await expect(open.getByRole("log", { name: `Messages in ${name}` }).getByText(`${name} found you`)).toBeVisible({ timeout: 60_000 });
    }
    await expect(chatsOn(open).getByRole("button", { name: /^(Fay|Gus|Hal|chat|Conversation)/ })).toHaveCount(2 * names.length);
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("a move no signed-in device made changes nothing at home, is asked about, and is refused for good", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, laptop, moving, serves, here, there, end } = await startedMove(browser, 72, ["qa", "qb"]);
  try {
    // The window holds the account's keys, and the page that could tell
    // its home is gone: as with keys someone copied.
    await page.close();
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });

    const asked = laptop.getByRole("region", { name: "Did you move your account?" });
    await expect(asked).toContainText(`Did you move your account to ${there}?`, { timeout: 60_000 });
    await screen(laptop, "46-did-you-move");
    expect(await serves()).toBe(here);
    await expect(laptop.locator("footer.me")).toContainText(here);
    // The account goes on meanwhile.
    await send(laptop, "still at home");
    await expect(log(laptop).getByText("still at home")).toBeVisible({ timeout: 30_000 });
    // As if the home had it from the log: that it serves the move is no
    // answer either.
    const sql = (db: string, query: string) => execFileSync("psql", [databaseUrl(`${DB}_move${db}`), "-tAc", query]).toString().trim();
    const row = sql("73", `SELECT version || ',' || encode(document, 'hex') FROM identities WHERE address = '${there}'`);
    const [version, document] = row.split(",");
    sql("72", `UPDATE identities SET address = '${there}', version = ${version}, document = decode('${document}', 'hex') WHERE address = '${here}'`);
    expect(await serves()).toBe(there);
    await laptop.reload();
    await expect(asked).toBeVisible({ timeout: 30_000 });
    await expect(laptop.locator("footer.me")).toContainText(here);

    await asked.getByRole("button", { name: "I didn't move it" }).click();
    await laptop.getByRole("button", { name: "Keep it here" }).click();
    const stays = laptop.getByRole("dialog", { name: "Your account stays" });
    await expect(stays).toBeVisible({ timeout: 30_000 });
    await screen(laptop, "47-account-stays");
    await expect(asked).toHaveCount(0);
    // The device that came with the move is off the account, and deletes
    // what it kept once its person says so.
    const off = moving.getByRole("region", { name: "Did you remove this device?" });
    await expect(off).toContainText(`move the account to ${here}`, { timeout: 60_000 });
    await off.getByRole("button", { name: "I removed it" }).click();
    await agree(moving);
    await expect(moving.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible({
      timeout: 60_000,
    });
    await stays.getByRole("button", { name: "Change keys…" }).click();
    await laptop.getByRole("dialog", { name: "Change keys" }).getByRole("button", { name: "Cancel" }).click();
    expect(await serves()).toBe(here);
    await dialogGone(laptop);
    await laptop.reload();
    await expect(await settingsOf(laptop, "Account")).toContainText(here);
    await closeSettings(laptop);
    await laptop.waitForTimeout(15_000);
    await expect(asked).toHaveCount(0);
  } finally {
    await end();
  }
});

test("a move from a device whose sign-in ended says that the old home doesn't know", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, moving, serves, here, there, end } = await startedMove(browser, 76, ["qe", "qf"], { ended: true });
  try {
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    await page.getByRole("dialog", { name: "Move home" }).getByRole("button", { name: "Done" }).click({ timeout: 30_000 });
    await closeSettings(page);
    const moved = page.getByRole("region", { name: "Your account moved" });
    await expect(moved).toContainText(`Your account moved to ${there}.`);
    await expect(moved).toContainText("That server doesn't know", { timeout: 30_000 });
    await screen(page, "49-moved-untold");
    expect(await serves()).toBe(here);
    // It tries again each time the app starts.
    await dialogGone(page);
    await page.reload();
    await expect(moved).toContainText("That server doesn't know", { timeout: 60_000 });

    // Once the account's session holds, the old home hears it from someone
    // with a way into the account.
    const signIns = (hold: string) =>
      execFileSync("psql", [databaseUrl(`${DB}_move76`), "-qc", `UPDATE account_sessions SET expires_at = now() ${hold} interval '1 hour', proved_device = NULL`]);
    signIns("+");
    await moving.close();
    await cuttable(page, ["//qe.localhost:"]);
    await page.reload();
    await moved.getByRole("button", { name: "Tell it…" }).click({ timeout: 60_000 });
    const telling = page.getByRole("dialog", { name: "Tell qe.localhost that you moved" });
    await telling.getByLabel("Your password").fill("not her password");
    await telling.getByRole("button", { name: "Tell it", exact: true }).click();
    await expect(telling.getByRole("alert")).toContainText("That isn't your account password.", { timeout: 30_000 });
    expect(await serves()).toBe(here);
    await telling.getByLabel("Your password").fill("correct horse battery");
    await telling.getByRole("button", { name: "Tell it", exact: true }).click();
    await expect.poll(serves, { timeout: 30_000 }).toBe(there);
    await expect(moved).toBeVisible({ timeout: 30_000 });
    await expect(moved).not.toContainText("doesn't know");

    // Told, the old home gives the account back only to a device signed in.
    signIns("-");
    await moved.getByRole("button", { name: "I didn't move it" }).click();
    await page.getByRole("button", { name: "Keep it here" }).click();
    await expect(page.getByRole("dialog", { name: "Keep your account here" }).getByRole("alert")).toHaveText(
      "This device's sign-in at qe.localhost has ended. Sign in there in another browser: that brings your account back to it.",
    );
    expect(await serves()).toBe(there);
  } finally {
    await end();
  }
});

test("a device whose sign-in ended refuses a move its old home wasn't told of, and the mover is asked", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, laptop, moving, serves, here, there, end } = await startedMove(browser, 88, ["qp", "qq"], { ended: true });
  try {
    const version = () => execFileSync("psql", [databaseUrl(`${DB}_move88`), "-tAc", "SELECT version FROM identities"]).toString().trim();
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    await page.getByRole("dialog", { name: "Move home" }).getByRole("button", { name: "Done" }).click({ timeout: 30_000 });
    await closeSettings(page);
    await expect(page.getByRole("region", { name: "Your account moved" })).toContainText("That server doesn't know", { timeout: 30_000 });
    expect(await serves()).toBe(here);
    const before = version();

    // The laptop, whose sign-in there ended too, holds the keys and stays:
    // it refuses, which brings the old home a later version with the
    // address it has, as anyone with the keys can. The page stays where it
    // moved, and asks.
    const asked = laptop.getByRole("region", { name: "Did you move your account?" });
    await asked.getByRole("button", { name: "I didn't move it" }).click({ timeout: 60_000 });
    await laptop.getByRole("button", { name: "Keep it here" }).click();
    await laptop.getByRole("dialog", { name: "Your account stays" }).getByRole("button", { name: "Later" }).click({ timeout: 30_000 });
    await expect.poll(version, { timeout: 30_000 }).not.toBe(before);
    expect(await serves()).toBe(here);
    await dialogGone(page);
    await page.reload();
    await expect(page.getByRole("region", { name: "Did you move your account?" })).toContainText(`Did you move your account to ${here}?`, { timeout: 60_000 });
    // One at a time stands over the app; the other waits in Settings.
    await expect((await settingsOf(page, "Privacy and security")).getByRole("region", { name: "How you're protected" })).toContainText(`Your account moved to ${there}.`);
  } finally {
    await end();
  }
});

test("a refused move stays refused when this device changed the account meanwhile", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, laptop, moving, serves, here, there, end } = await startedMove(browser, 64, ["qg", "qh"]);
  try {
    await page.close();
    // Out of reach of the other server, the laptop hears of no move and
    // makes the same next version of the account's document.
    await cuttable(laptop, ["//qh.localhost:"]);
    await laptop.reload();
    await expect(laptop.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    const devices = await settingsOf(laptop, "Devices");
    await devices.getByRole("button", { name: /^Remove/ }).click();
    await signOutEarlier(laptop);
    // The one it signed out was on the account before it.
    await expect(devicesIn(devices).filter({ hasText: "Signed out." })).toHaveCount(1, { timeout: 30_000 });
    await closeSettings(laptop);

    await laptop.unroute(ENGINE_WORKER);
    await dialogGone(laptop);
    await laptop.reload();
    const asked = laptop.getByRole("region", { name: "Did you move your account?" });
    await expect(asked).toContainText(`Did you move your account to ${there}?`, { timeout: 60_000 });
    await asked.getByRole("button", { name: "I didn't move it" }).click();
    await laptop.getByRole("button", { name: "Keep it here" }).click();
    await laptop.getByRole("dialog", { name: "Your account stays" }).getByRole("button", { name: "Later" }).click({ timeout: 30_000 });
    expect(await serves()).toBe(here);
    await dialogGone(laptop);
    await laptop.reload();
    await expect(laptop.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await laptop.waitForTimeout(15_000);
    await expect(asked).toHaveCount(0);
  } finally {
    await end();
  }
});

test("what is said of a move fits a phone, with long names and addresses", async ({ browser }) => {
  test.setTimeout(300_000);
  const { page, laptop, moving, here, end } = await startedMove(
    browser,
    78,
    ["reading-circle.old-harbour-and-lighthouse-quarter", "gardeners.the-long-meadow-allotment-society"],
    { ended: true, long: true },
  );
  const banner = (p: Page, name: string) => p.getByRole("region", { name, exact: true });
  try {
    await moving.getByRole("button", { name: "Move here" }).click();
    await phones(moving, banner(moving, "Your new name"), "51-phone-renamed");
    const done = page.getByRole("dialog", { name: "Move home" });
    await expect(done.getByRole("status")).toContainText("Your account moved.", { timeout: 30_000 });
    await done.getByRole("button", { name: "Done" }).click();
    await closeSettings(page);
    await expect(banner(page, "Your account moved")).toContainText("doesn't know", { timeout: 30_000 });
    await phones(page, banner(page, "Your account moved"), "52-phone-moved-untold");

    const asked = banner(laptop, "Did you move your account?");
    await expect(asked).toBeVisible({ timeout: 60_000 });
    await phones(laptop, asked, "53-phone-did-you-move");
    // Out of reach of its home, it can't take the account back yet.
    const lookup = (url: URL) => url.pathname.startsWith("/.well-known/moose/id/");
    await laptop.context().route(lookup, (route) => route.abort());
    await asked.getByRole("button", { name: "I didn't move it" }).click();
    const keep = laptop.getByRole("dialog", { name: "Keep your account here" });
    await keep.getByRole("button", { name: "Keep it here" }).click();
    await expect(keep.getByRole("alert")).toContainText("has ended.");
    await phones(laptop, keep, "54-phone-keep-refused");
    await laptop.context().unroute(lookup);
    await keep.getByRole("button", { name: "Keep it here" }).click();
    const stays = laptop.getByRole("dialog", { name: "Your account stays" });
    await expect(stays).toBeVisible({ timeout: 30_000 });
    await phones(laptop, stays, "55-phone-account-stays");
    await stays.getByRole("button", { name: "Later" }).click();
    await expect(await settingsOf(laptop, "Account")).toContainText(here);
    const off = banner(moving, "Did you remove this device?");
    await expect(off).toContainText(here, { timeout: 60_000 });
    await phones(moving, off, "56-phone-did-you-remove");
  } finally {
    await end();
  }
});

test("a removal no signed-in device made deletes nothing, and refusing it brings every device back", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, laptop, moving, serves, here, end } = await startedMove(browser, 80, ["qg", "qh"], { founder: "Quinn" });
  const db = databaseUrl(`${DB}_move80`);
  const asked = laptop.getByRole("region", { name: "Did you remove this device?" });
  const refuse = async () => {
    await asked.getByRole("button", { name: "I didn't remove it" }).click();
    await laptop.getByRole("button", { name: "Keep it here" }).click();
    await laptop.getByRole("dialog", { name: "Your account stays" }).getByRole("button", { name: "Later" }).click({ timeout: 30_000 });
    await expect(asked).toHaveCount(0);
    await expect(devicesIn(await settingsOf(laptop, "Devices"))).toHaveCount(2, { timeout: 30_000 });
    await closeSettings(laptop);
    await expect(laptop.locator("footer.me")).toContainText("Quinn");
    await expect(laptop.locator("footer.me")).toContainText(here);
  };
  try {
    const address = laptop.url();
    // Closed as soon as it is in the group, which starts anew without it.
    await says(laptop, "from the laptop");
    // With a move, under another name, whose maker leaves out every device
    // the account had, while the laptop is away: its home refuses it then.
    await laptop.goto("about:blank");
    await page.reload();
    await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Quilting/ }).click();
    await arrived(page, "from the laptop");
    await says(page, "while it was away");
    await page.close();
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    const theirs = devicesIn(await settingsOf(moving, "Devices"));
    for (let left = await theirs.count(); left > 1; left--) {
      await theirs.filter({ hasNotText: "This device" }).first().getByRole("button", { name: /^Remove/ }).click();
      await removeLater(moving);
      await expect(theirs).toHaveCount(left - 1, { timeout: 30_000 });
    }
    await laptop.goto(address);
    await expect(asked).toContainText(/move the account to quinn\d{4}@qh\.localhost/, { timeout: 60_000 });
    await refuse();
    await laptop.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Quilting/ }).click();
    await says(laptop, "still at home");
    await arrived(laptop, "while it was away");
    expect(await serves()).toBe(here);

    // At the home itself, as after a sign-in with the identity key alone:
    // the home serves the removal, the laptop's sign-in goes on, and no
    // signed-in device gave its word.
    await laptop.goto("about:blank");
    execFileSync("psql", [db, "-qc", "CREATE TABLE signed_in AS SELECT * FROM account_sessions"]);
    const home = await page.context().newPage();
    await home.goto(address);
    const devices = devicesIn(await settingsOf(home, "Devices"));
    // Its app hears only afterwards who removed the laptop, and shows it as
    // signed out until it is back.
    let removed = false;
    let told = () => {};
    const word = new Promise<void>((done) => (told = done));
    await home.context().route("**/v1/account/remove-device", (route) => {
      removed = true;
      return route.continue();
    });
    await home.context().route("**/v1/account/devices", async (route) => {
      if (removed) await word;
      await route.continue();
    });
    await devices.getByRole("button", { name: /^Remove/ }).click();
    await removeLater(home);
    await expect(devices).toHaveCount(1, { timeout: 30_000 });
    execFileSync("psql", [db, "-qc", "CREATE TABLE gone AS SELECT * FROM removed_devices; DELETE FROM removed_devices; INSERT INTO account_sessions SELECT * FROM signed_in ON CONFLICT DO NOTHING"]);
    told();
    await expect(devices.filter({ hasText: "Signed out." })).toHaveCount(1, { timeout: 30_000 });
    await laptop.goto(address);
    await expect(asked).toBeVisible({ timeout: 60_000 });
    await screen(laptop, "50-did-you-remove");
    await refuse();
    await expect(devices.filter({ hasText: "Signed out." })).toHaveCount(0, { timeout: 30_000 });
    await expect(devices).toHaveCount(2, { timeout: 30_000 });

    // A signed-in device's word holds whatever the documents say.
    execFileSync("psql", [db, "-qc", "INSERT INTO removed_devices SELECT * FROM gone"]);
    await laptop.reload();
    await expect(laptop.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible({ timeout: 30_000 });
  } finally {
    await end();
  }
});

/// The account code as `page`, signed in, keeps it: taken without touching
/// what the page shows, and for one whose settings aren't to be opened.
async function keptCode(page: Page): Promise<string> {
  await expect.poll(async () => (await keptAccount(page)).accountCode, { timeout: 30_000 }).toBeTruthy();
  return (await keptAccount(page)).accountCode as string;
}

/// What `page`'s device keeps of its account, before `patch` changes it:
/// its fields `set` to new values, and those in `drop` deleted. With a
/// patch, the app must not be running, since every start of it writes
/// what it keeps.
function keptAccount(page: Page, patch?: { set?: Record<string, unknown>; drop?: string[] }): Promise<Record<string, unknown>> {
  return page.evaluate(async (patch) => {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      const opening = indexedDB.open("moose");
      opening.onsuccess = () => resolve(opening.result);
      opening.onerror = () => reject(opening.error);
    });
    const done = <T,>(r: IDBRequest<T>) =>
      new Promise<T>((resolve, reject) => {
        r.onsuccess = () => resolve(r.result);
        r.onerror = () => reject(r.error);
      });
    const store = () => db.transaction("kv", "readwrite").objectStore("kv");
    const key = (await done(store().get("key"))) as CryptoKey;
    const sealed = (await done(store().get("account"))) as { iv: Uint8Array<ArrayBuffer>; data: ArrayBuffer };
    const plain = await crypto.subtle.decrypt({ name: "AES-GCM", iv: sealed.iv }, key, sealed.data);
    const account = JSON.parse(new TextDecoder().decode(plain)) as Record<string, unknown>;
    if (patch) {
      const changed: Record<string, unknown> = { ...account, ...patch.set };
      for (const field of patch.drop ?? []) delete changed[field];
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const data = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new TextEncoder().encode(JSON.stringify(changed)));
      await done(store().put({ iv, data }, "account"));
    }
    db.close();
    return account;
  }, patch);
}

/// Changes what `page`'s device keeps, while its app isn't running.
async function changeKept(page: Page, patch: { set?: Record<string, unknown>; drop?: string[] }) {
  const address = page.url();
  await page.route("**/*.js", (route) => route.abort());
  // May be called off, as a reload is (see person).
  await page.goto(address).catch((error: Error) => {
    if (!error.message.includes("net::ERR_ABORTED")) throw error;
    return page.goto(address);
  });
  await keptAccount(page, patch);
  await page.unroute("**/*.js");
  await page.reload();
}

/// The account's keys as the app makes them, run here, for documents
/// signed with the identity key alone.
interface Core {
  initSync(input: { module: Buffer }): unknown;
  document_info(document: string): string;
  public_key_of(seed: string): string;
  merge_fork(seed: string, winner: string, loser: string): string;
  with_address(seed: string, document: string, address: string): string;
  without_device(seed: string, document: string, device: string): string;
  new_recovery_key(): string;
  new_identity(displayName: string, name: string, host: string, label: string, now: number): string;
  with_recovery(seed: string, document: string, recovery: string, next: string, now: number): string;
  vault_key(): string;
  wrap_for_recovery(key: string, document: string): string;
  recovery_public(recovery: string): string;
  helper_set(seed: string, address: string, friends: string, recovery: string): string;
  helper_tie(typed: string, address: string, id: string, key: string, asked: number): string | undefined;
  helper_pass(seed: string, owner: string, address: string, set: string, slot: number, sealed: string, tie: string, key: string): string;
  vault_open(key: string, item: string, sealed: string): Uint8Array;
  vault_seal(key: string, item: string, text: Uint8Array): string;
}
let loaded: Core | null = null;
async function core(): Promise<Core> {
  if (!loaded) {
    const wasm = (await import(pathToFileURL(`${process.cwd()}/src/wasm/moose_wasm.js`).href)) as Core;
    wasm.initSync({ module: readFileSync(`${process.cwd()}/src/wasm/moose_wasm_bg.wasm`) });
    loaded = wasm;
  }
  return loaded;
}

/// Quinn's home alone, with the community Quilting, and Quinn's first
/// browser there: `signIn` adds another, `sql` asks the home's database,
/// and `document` and `store` read and write the document the home serves,
/// as one brought at its gateway is. `prepare` is given each browser first, and
/// the server `env`; `restart` does something while it is stopped.
async function oneHome(browser: Browser, port: number, name: string, prepare = async (_: BrowserContext) => {}, env: Record<string, string> = {}) {
  const s = { port: PORT + port, domain: `${name}.localhost`, db: `${DB}_${name}` };
  const origin = `http://${s.domain}:${s.port}`;
  const contexts: BrowserContext[] = [];
  freshDatabase(s.db);
  let server = await startServer(s.db, s.domain, s.port, env);
  const restart = async (meanwhile: () => void | Promise<void>) => {
    await stop(server);
    await meanwhile();
    server = await startServer(s.db, s.domain, s.port, env);
  };
  const end = async () => {
    for (const context of contexts) await context.close();
    await stop(server);
  };
  try {
    const { context, page } = await person(browser);
    contexts.push(context);
    await prepare(context);
    await page.goto(setupLink(s.db, s.domain, origin));
    await page.getByLabel("Community name").fill("Quilting");
    await page.getByLabel("What should people call you?").fill("Quinn");
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    const code = await keptCode(page);
    const signIn = async (typed = code) => {
      const { context, page } = await person(browser);
      contexts.push(context);
      await prepare(context);
      await page.goto(origin);
      await expect(page.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
      await page.getByLabel("Your name here").fill("quinn");
      await page.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
      await signInCode(page, typed);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
      return page;
    };
    const sql = (query: string) => execFileSync("psql", [databaseUrl(s.db), "-tAc", query]).toString().trim();
    const here = `quinn@${s.domain}`;
    const document = () => Buffer.from(sql(`SELECT encode(document, 'hex') FROM identities WHERE address = '${here}'`), "hex").toString("base64url");
    const store = (document: string, version: number) =>
      sql(
        `UPDATE identities SET document = decode('${Buffer.from(document, "base64url").toString("hex")}', 'hex'), version = ${version} WHERE address = '${here}'`,
      );
    // The page's devices, in its settings, opened anew.
    const devices = async (p: Page) => {
      if (await p.getByRole("dialog", { name: "Settings", exact: true }).isVisible()) await closeSettings(p);
      return devicesIn(await settingsOf(p, "Devices"));
    };
    const keys = async (p: Page) => JSON.parse((await keptAccount(p)).identity as string) as { identitySeed: string; deviceSeed: string };
    return { page, origin, here, code, signIn, sql, document, store, devices, keys, restart, end };
  } catch (error) {
    await end();
    throw error;
  }
}

/// Gives `context` the web app in the folder `app`, an older one, at `origin`.
function servesApp(context: BrowserContext, origin: string, app: string) {
  const types: Record<string, string> = { html: "text/html", js: "text/javascript", css: "text/css", wasm: "application/wasm", svg: "image/svg+xml" };
  return context.route(
    (url) => url.origin === origin && !/^\/(v1|healthz|\.well-known)/.test(url.pathname),
    (route) => {
      const asked = new URL(route.request().url()).pathname;
      const file = /\.\w+$/.test(asked) ? asked : "/index.html";
      return route.fulfill({ body: readFileSync(`${app}${file}`), contentType: types[file.split(".").at(-1)!] ?? "application/octet-stream" });
    },
  );
}

/// Someone new in the community of `owner`, by an invite link; with `app`,
/// the folder of an older web app, in that one.
async function joinsQuilting(browser: Browser, owner: Page, name: string, app?: string): Promise<{ context: BrowserContext; page: Page }> {
  const invite = await inviteFrom(owner);
  const joined = await person(browser);
  const { context, page } = joined;
  if (app) await servesApp(context, new URL(invite).origin, app);
  await page.goto(invite);
  await page.getByLabel("What should people call you?").fill(name);
  await page.getByRole("button", { name: "Use a passkey instead" }).click();
  if (!app) {
    await expect(page.getByText("In the desktop app, choose “Use your passkey in the browser” to sign in")).toBeVisible();
    await screen(page, "89-with-a-passkey");
  }
  await page.getByRole("button", { name: "Join Quilting" }).click();
  await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
  return joined;
}

/// A link that invites to `owner`'s community.
async function inviteFrom(owner: Page): Promise<string> {
  await owner.getByRole("button", { name: "Invite people" }).click();
  const invite = await owner.getByLabel("Community invite link").inputValue();
  await owner.getByRole("button", { name: "Close" }).click();
  return invite;
}

/// `text` shows in the page's channel as a message that was sent.
async function arrived(page: Page, text: string) {
  await expect(log(page).locator(".message:not(.pending)", { hasText: text })).toBeVisible({ timeout: 60_000 });
}

/// Sends `text`, and waits until it was sent.
async function says(page: Page, text: string) {
  await send(page, text);
  await arrived(page, text);
}

/// Chooses how long messages stay in the community, in its settings.
async function setCommunityTimer(page: Page, choice: string) {
  await page.getByRole("button", { name: "Community settings" }).click();
  const settings = page.getByRole("dialog", { name: "Community settings" });
  await settings.getByLabel("Disappearing messages").selectOption(choice);
  await settings.getByRole("button", { name: "Save" }).click();
  await expect(settings.getByRole("button", { name: "Save" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(settings).toHaveCount(0);
}

test("a new device says that earlier messages come once another one is open, and shows them then", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, origin, signIn, end } = await oneHome(browser, 116, "lk");
  try {
    await says(page, "said before");
    await page.goto("about:blank");
    const laptop = await signIn();
    const empty = laptop.locator(".messages .empty");
    await expect(empty).toHaveText("Some messages can't be opened here yet. They show once another device that has them is online.", { timeout: 90_000 });
    await screen(laptop, "90-earlier-messages");
    await page.goto(origin);
    await arrived(laptop, "said before");
    await expect(empty).toHaveCount(0);
  } finally {
    await end();
  }
});

test("a device closed as soon as it has signed in writes when it is back, and reads all that was said once someone else is", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, signIn, end } = await oneHome(browser, 140, "sq");
  const contexts: BrowserContext[] = [];
  try {
    const ruth = await joinsQuilting(browser, page, "Ruth");
    contexts.push(ruth.context);
    await says(ruth.page, "before");
    const laptop = await signIn();
    const address = laptop.url();
    await laptop.goto("about:blank");
    // The group goes on without it, and nobody who was in it is there after.
    const rosa = await joinsQuilting(browser, page, "Rosa");
    contexts.push(rosa.context);
    await says(rosa.page, "from someone new");
    await says(ruth.page, "during");
    for (const p of [page, ruth.page, rosa.page]) await p.goto("about:blank");

    await laptop.goto(address);
    await goesTo(laptop, /^Quilting/);
    await says(laptop, "from the laptop");
    await ruth.page.goto(address);
    await goesTo(ruth.page, /^Quilting/);
    await arrived(ruth.page, "from the laptop");
    await says(ruth.page, "after");
    await arrived(laptop, "after");
    // Where it was closed before it was let in, the keys to what was said
    // come from the first device back.
    for (const text of ["before", "from someone new", "during"]) await arrived(laptop, text);
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("messages disappear where someone who may turns it on, all there see it, and it can be changed and turned off", async ({ browser }) => {
  test.setTimeout(240_000);
  // Its address names no port.
  const named = async (context: BrowserContext) => {
    await context.route(
      (url) => url.host === "dm.localhost",
      (route) => route.continue({ url: route.request().url().replace("http://dm.localhost/", `http://dm.localhost:${PORT + 74}/`) }),
    );
  };
  // What the server says goes here, for a run that fails.
  mkdirSync(test.info().outputDir, { recursive: true });
  const says = test.info().outputPath("server.log");
  const { page: quinn, sql, end } = await oneHome(browser, 74, "dm", named, { MOOSE_TEST_OUTPUT: says });
  const said: string[] = [];
  const contexts: BrowserContext[] = [];
  try {
    const made = await joinsQuilting(browser, quinn, "Rita");
    contexts.push(made.context);
    await named(made.context);
    const rita = made.page;
    for (const [name, page] of [["Quinn", quinn], ["Rita", rita]] as const) {
      page.on("console", (m) => said.push(`${new Date().toISOString()} ${name}: ${m.text()}`));
    }
    // Not the line beside it while a new group's first keys are on their way.
    const line = (page: Page) => page.locator(".timer-line").filter({ hasText: /^Messages disappear/ });
    const row = (page: Page, text: string) => page.getByRole("article").filter({ hasText: text });

    // In the community, by who manages it.
    await send(quinn, "from before");
    await expect(row(rita, "from before")).toBeVisible({ timeout: 30_000 });
    await expect(line(rita)).toHaveCount(0);
    await setCommunityTimer(quinn, "7 days");
    for (const page of [quinn, rita]) await expect(line(page)).toHaveText("Messages disappear 7 days after they are sent.", { timeout: 30_000 });
    await send(rita, "for a week");
    for (const page of [quinn, rita]) {
      await expect(row(page, "for a week").getByRole("img", { name: /^Disappears / })).toBeVisible({ timeout: 30_000 });
      await expect(row(page, "from before").getByRole("img", { name: /^Disappears / })).toHaveCount(0);
    }
    await rita.getByRole("button", { name: "Community settings" }).click();
    const seen = rita.getByRole("dialog", { name: "Community settings" });
    await expect(seen.getByLabel("Disappearing messages")).toBeDisabled();
    await expect(seen.getByText("Only people who may manage this community can change this.")).toBeVisible();
    await rita.keyboard.press("Escape");
    await setCommunityTimer(quinn, "1 day");
    await expect(line(rita)).toHaveText("Messages disappear 1 day after they are sent.", { timeout: 30_000 });
    await setCommunityTimer(quinn, "Off");
    await expect(line(rita)).toHaveCount(0, { timeout: 30_000 });
    await send(quinn, "for good");
    await expect(row(rita, "for good")).toBeVisible({ timeout: 30_000 });
    await expect(row(rita, "for good").getByRole("img", { name: /^Disappears / })).toHaveCount(0);

    // In a direct conversation, by either of the two.
    const home = (page: Page) => page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Home/ });
    const chats = (page: Page) => page.getByRole("navigation", { name: "Conversations" });
    await home(quinn).click();
    await quinn.getByLabel("Add a friend by their address").fill("rita@dm.localhost");
    await quinn.getByRole("button", { name: "Send request" }).click();
    await home(rita).click();
    await rita.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
    await chats(quinn).getByRole("button", { name: /^Rita/ }).click({ timeout: 60_000 });
    await chats(rita).getByRole("button", { name: /^Quinn/ }).click({ timeout: 60_000 });
    const choose = async (page: Page, open: string, choice: string) => {
      await page.getByRole("button", { name: open, exact: true }).click();
      const dialog = page.getByRole("dialog");
      await expect(dialog.getByLabel("Disappearing messages")).toBeEnabled({ timeout: 60_000 });
      await dialog.getByLabel("Disappearing messages").selectOption(choice);
      await dialog.locator("form", { has: page.getByLabel("Disappearing messages") }).getByRole("button", { name: "Save" }).click();
      await expect(dialog.getByText(/^You last changed this today at /)).toBeVisible({ timeout: 30_000 });
      await page.keyboard.press("Escape");
      await expect(dialog).toHaveCount(0);
    };
    await choose(quinn, "Conversation details", "30 days");
    for (const page of [quinn, rita]) await expect(line(page)).toHaveText("Messages disappear 30 days after they are sent.", { timeout: 30_000 });
    await choose(rita, "Conversation details", "Off");
    for (const page of [quinn, rita]) await expect(line(page)).toHaveCount(0, { timeout: 30_000 });
    await quinn.getByRole("button", { name: "Conversation details", exact: true }).click();
    await expect(quinn.getByRole("dialog").getByText(/^Rita last changed this today at /)).toBeVisible();
    await quinn.keyboard.press("Escape");

    // In a group, by its owner alone.
    await quinn.getByRole("button", { name: "Start a group" }).click();
    const group = quinn.getByRole("dialog", { name: "Start a group" });
    await group.getByLabel("Group name").fill("Patches");
    await group.getByLabel("Rita").check();
    await group.getByRole("button", { name: "Start group" }).click();
    await expect(group).toHaveCount(0, { timeout: 30_000 });
    await choose(quinn, "Group details", "90 days");
    await expect(line(quinn)).toHaveText("Messages disappear 90 days after they are sent.");
    await expect(quinn.getByRole("textbox", { name: "Message Patches" })).toBeEnabled({ timeout: 30_000 });
    await expect
      .poll(
        async () => {
          await quinn.getByRole("textbox", { name: "Message Patches" }).fill("hello, group");
          await quinn.getByRole("textbox", { name: "Message Patches" }).press("Enter");
          return chats(rita).getByRole("button", { name: /^Patches/ }).isVisible();
        },
        { timeout: 90_000, intervals: [5_000] },
      )
      .toBe(true);
    await chats(rita).getByRole("button", { name: /^Patches/ }).click();
    await expect(line(rita)).toHaveText("Messages disappear 90 days after they are sent.", { timeout: 30_000 });
    await rita.getByRole("button", { name: "Group details" }).click();
    await expect(rita.getByRole("dialog").getByLabel("Disappearing messages")).toBeDisabled();
    await expect(rita.getByRole("dialog").getByText("Only the group's owner can change this.")).toBeVisible();
  } catch (error) {
    // Once in many runs the keys of a group's first messages came late: the
    // rows tell whether they were asked for, taken on and answered.
    console.log(`The pages said:\n${said.join("\n")}`);
    console.log(`The server said:\n${readFileSync(says, "utf8")}`);
    console.log(
      `Messages (space|id|channel|epoch|control|at|bytes|taken on at), now ${new Date().toISOString()}:\n` +
        sql(
          `SELECT m.space, m.id, m.channel, m.epoch, m.control, to_timestamp(m.server_time), length(m.envelope), k.claimed_at
           FROM messages m LEFT JOIN keyring_answers k ON k.message_id = m.id AND k.space = m.space ORDER BY m.space, m.id`,
        ),
    );
    throw error;
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

/// Someone with a copy of the account's keys leaves the phone out of the
/// home's document, without revoking it, and puts a move that lists the
/// phone again where the laptop hears of it; the person refuses the move on
/// the laptop, while the phone is away. With `lapsed`, the phone's sign-in
/// has ended by then.
async function refusedWhileAway(browser: Browser, port: number, name: string, lapsed: boolean) {
  const home = await oneHome(browser, port, name);
  const { page: laptop, signIn, document, store, keys } = home;
  const wasm = await core();
  const version = (d: string) => (JSON.parse(wasm.document_info(d)) as { version: number }).version;
  const next = (seed: string, d: string) => wasm.merge_fork(seed, d, d);
  try {
    const alone = document();
    const phone = await signIn();
    await send(phone, "from the phone");
    await expect(log(phone).locator(".message:not(.pending)", { hasText: "from the phone" })).toBeVisible({ timeout: 60_000 });
    const { identitySeed: seed, deviceSeed } = await keys(phone);
    await phone.goto("about:blank");
    if (lapsed) home.sql(`UPDATE account_sessions SET expires_at = now() - interval '1 minute', proved_device = NULL WHERE device_key = decode('${Buffer.from(wasm.public_key_of(deviceSeed), "base64url").toString("hex")}', 'hex')`);
    const both = document();
    let left = alone;
    while (version(left) <= version(both)) left = next(seed, left);
    const away = wasm.with_address(seed, next(seed, both), "quinn@elsewhere.localhost");
    store(left, version(left));
    await changeKept(laptop, { set: { heardMove: away } });
    const asked = laptop.getByRole("region", { name: "Did you move your account?" });
    await asked.getByRole("button", { name: "I didn't move it" }).click({ timeout: 60_000 });
    await laptop.getByRole("button", { name: "Keep it here" }).click();
    await laptop.getByRole("dialog", { name: "Your account stays" }).getByRole("button", { name: "Later" }).click({ timeout: 30_000 });
    await phone.goto(home.origin);
    return { ...home, phone };
  } catch (error) {
    await home.end();
    throw error;
  }
}

test("refusing a move keeps every device signed in to the account, though the home's document left one out", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, phone, devices, end } = await refusedWhileAway(browser, 84, "ql", false);
  try {
    await expect(log(phone).getByText("from the phone")).toBeVisible({ timeout: 60_000 });
    await expect(await devices(laptop)).toHaveCount(2, { timeout: 30_000 });
    await phone.waitForTimeout(15_000);
    await expect(phone.getByRole("heading", { name: "This device was removed from your account." })).toHaveCount(0);
    await expect(phone.getByRole("region", { name: "Did you remove this device?" })).toHaveCount(0);
  } finally {
    await end();
  }
});

test("a device of the person's that a refusal signed out keeps its messages, asks, and comes back", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, phone, devices, end } = await refusedWhileAway(browser, 85, "qm", true);
  try {
    const asked = phone.getByRole("region", { name: "Did you remove this device?" });
    await expect(asked).toBeVisible({ timeout: 60_000 });
    await expect(log(phone).getByText("from the phone")).toBeVisible({ timeout: 30_000 });
    await expect(await devices(laptop)).toHaveCount(1, { timeout: 30_000 });
    await asked.getByRole("button", { name: "I didn't remove it" }).click();
    await phone.getByRole("button", { name: "Keep it here" }).click();
    await phone.getByRole("dialog", { name: "Your account stays" }).getByRole("button", { name: "Later" }).click({ timeout: 30_000 });
    await expect(asked).toHaveCount(0);
    await laptop.reload();
    await expect(await devices(laptop)).toHaveCount(2, { timeout: 30_000 });
    await dialogGone(phone);
    await phone.reload();
    await expect(log(phone).getByText("from the phone")).toBeVisible({ timeout: 60_000 });
  } finally {
    await end();
  }
});

test("the browser is asked to keep what the app stores once an account is here, and the settings say where it didn't agree", async ({ browser }) => {
  test.skip(WEBKIT, "WebKit isn't asked: the app says what it deletes, as the tests of Safari's pages show");
  test.setTimeout(120_000);
  const { origin, end, code } = await oneHome(browser, 81, "kp");
  const others: BrowserContext[] = [];
  try {
    // How often the browser was asked, over every page load of the tab.
    const counted = (context: BrowserContext, firefox: boolean) =>
      context.addInitScript((firefox) => {
        if (firefox) {
          const agent = "Mozilla/5.0 (X11; Linux x86_64; rv:155.0) Gecko/20100101 Firefox/155.0";
          Object.defineProperty(Navigator.prototype, "userAgent", { get: () => agent });
        }
        // The browser the tests run in never agrees; this one does once
        // the test says so.
        if (typeof StorageManager === "undefined") return;
        StorageManager.prototype.persisted = async () => sessionStorage.getItem("kept") === "1";
        StorageManager.prototype.persist = async () => {
          sessionStorage.setItem("asked", String(Number(sessionStorage.getItem("asked")) + 1));
          if (sessionStorage.getItem("agrees")) sessionStorage.setItem("kept", "1");
          return sessionStorage.getItem("kept") === "1";
        };
      }, firefox);
    const asked = (p: Page) => p.evaluate(() => Number(sessionStorage.getItem("asked")));
    const risk = (p: Page) => p.getByText("your browser may delete everything Moose stored here", { exact: false });
    const ask = (p: Page) => p.getByRole("button", { name: "Ask my browser to keep this device's data" });
    for (const firefox of FIREFOX ? [true] : [false, true]) {
      const { context, page: other } = await person(browser);
      others.push(context);
      await counted(context, firefox);
      await other.goto(origin);
      await expect(other.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
      expect(await asked(other)).toBe(0);
      await other.getByLabel("Your name here").fill("quinn");
      await other.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
      await signInCode(other, code);
      await other.getByRole("button", { name: "Sign in", exact: true }).click();
      await expect(other.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
      // Firefox asks the person, so not by itself there.
      await expect.poll(() => asked(other)).toBe(firefox ? 0 : 1);
      await other.reload();
      await expect(other.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
      await expect.poll(() => asked(other)).toBe(firefox ? 0 : 2);
      await settingsOf(other, "Devices");
      await expect(risk(other)).toBeVisible();
      await ask(other).scrollIntoViewIfNeeded();
      if (!firefox) await screen(other, "90-may-be-deleted");
      await ask(other).click();
      const why = firefox ? "Choose Allow when Firefox asks. If you blocked it, change it in the site's permissions." : "Your browser didn't agree.";
      await expect(other.getByText(why, { exact: false })).toBeVisible();
      expect(await asked(other)).toBe(firefox ? 1 : 3);
      // Agreed to: nothing is said any more, nor asked.
      await other.evaluate(() => sessionStorage.setItem("agrees", "1"));
      await ask(other).click();
      await expect(risk(other)).toHaveCount(0);
      await other.reload();
      const devices = await settingsOf(other, "Devices");
      await expect(devices.getByRole("heading", { name: "Lock this device" })).toBeVisible();
      await expect(risk(other)).toHaveCount(0);
      expect(await asked(other)).toBe(firefox ? 2 : 4);
    }
  } finally {
    for (const context of others) await context.close();
    await end();
  }
});

test("once the device is locked and message text is off, no name is kept for a push, not of a place out of reach either", async ({ browser }) => {
  test.setTimeout(120_000);
  const { page, origin, end } = await oneHome(browser, 137, "pn", async (context) => {
    // The Android app's side (PushBridge.java), which keeps what it is given.
    await context.addInitScript(() => {
      const kept: string[] = [];
      const bridge = {
        onmessage: null as ((event: { data: string }) => void) | null,
        postMessage(text: string) {
          const [id, call, ...rest] = text.split(" ");
          if (call === "names") kept.splice(0, Infinity, ...rest.map((v) => new TextDecoder().decode(Uint8Array.from(atob(v), (c) => c.charCodeAt(0)))));
          // The keys of RFC 8291's example.
          const keys = { p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4", auth: "BTBZMqHH6r4Tts7J_aSIgg" };
          const endpoint = (globalThis as { pushAt?: string }).pushAt ?? "https://push.example/up";
          const answer = call === "register" ? { endpoint, ...keys, by: "ntfy" } : { allowed: "yes", by: "ntfy", endpoint };
          setTimeout(() => bridge.onmessage?.({ data: JSON.stringify({ id, ...answer }) }));
        },
      };
      Object.assign(globalThis, { moosePush: bridge, namesKept: kept });
    });
  });
  const table = (add?: object) =>
    page.evaluate(
      (add) =>
        new Promise<string>((done) => {
          const opening = indexedDB.open("moose-push");
          opening.onsuccess = () => {
            const names = opening.result.transaction("names", "readwrite").objectStore("names");
            if (add) names.put(add);
            const read = names.getAll();
            read.onsuccess = () => {
              opening.result.close();
              done(JSON.stringify(read.result));
            };
          };
        }),
      add,
    );
  const inApp = () => page.evaluate(() => (globalThis as unknown as { namesKept: string[] }).namesKept.join(" "));
  try {
    const settings = await settingsOf(page, "Notifications");
    // An ntfy only the home network has, then a home that is busy.
    let status = 403;
    let slow = 0;
    const did: string[] = [];
    await page.context().route("**/v1/push/subscription", async (route) => {
      const method = route.request().method();
      if (method === "PUT" && slow) await new Promise((done) => setTimeout(done, slow));
      did.push(method);
      if (status < 0) return route.abort();
      if (status) return route.fulfill({ status, json: {} });
      // The server itself would refuse it: nobody has the name push.example.
      return method === "PUT" ? route.fulfill({ status: 204 }) : route.fallback();
    });
    let key = 0;
    await page.context().route("**/v1/push/key", (route) => (key < 0 ? route.abort() : key ? route.fulfill({ status: key, json: {} }) : route.fallback()));
    const shown = settings.getByRole("checkbox", { name: /Show notifications/ });
    // The box may change only once the choice is kept, later than check() allows.
    const turned = async (on: boolean) => {
      await shown.click();
      await expect(shown).toBeChecked({ checked: on, timeout: 30_000 });
    };
    await turned(true);
    await expect(settings.getByText("Your server finds no public address for ntfy's server, so it can't send there.")).toBeVisible({ timeout: 30_000 });
    const back = () => page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    status = 503;
    await back();
    await expect(settings.getByText("Your server couldn't take this device's push address just now.")).toBeVisible({ timeout: 30_000 });
    status = 0;
    await back();
    await expect(settings.getByText("closed too, through ntfy.")).toBeVisible({ timeout: 30_000 });
    // Busy later on, it still has the address it took: nothing is taken away.
    status = 503;
    await page.evaluate(() => {
      Object.assign(globalThis, { pushAt: "https://push.example/up2" });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await expect(settings.getByText("Your server couldn't take this device's push address just now. Moose tries again.")).toBeVisible({ timeout: 30_000 });
    status = 0;
    await back();
    await expect(settings.getByText("closed too, through ntfy.")).toBeVisible({ timeout: 30_000 });
    // Nor where it doesn't answer, or fails before it is given the address.
    let at = 3;
    for (const [putFails, keyFails] of [[-1, 0], [0, -1], [0, 503]]) {
      status = putFails;
      key = keyFails;
      await page.evaluate((at) => {
        Object.assign(globalThis, { pushAt: `https://push.example/up${at}` });
        document.dispatchEvent(new Event("visibilitychange"));
      }, at++);
      await expect(settings.getByText("Your server couldn't take this device's push address just now. Moose tries again."), `${putFails} ${keyFails}`).toBeVisible({ timeout: 30_000 });
      status = key = 0;
      await back();
      await expect(settings.getByText("closed too, through ntfy.")).toBeVisible({ timeout: 30_000 });
    }
    // Turned off while the home still takes it, nothing stays there.
    await turned(false);
    slow = 1_500;
    await turned(true);
    await page.waitForTimeout(700);
    await turned(false);
    did.length = 0;
    await expect.poll(() => did.join(" "), { timeout: 10_000 }).toMatch(/PUT DELETE$/);
    slow = 0;
    await turned(true);
    await expect(settings.getByText("closed too, through ntfy.")).toBeVisible({ timeout: 30_000 });
    await expect.poll(inApp, { timeout: 30_000 }).toContain("Quilting");
    await table({ id: "AAAAAAAAAAA", name: "Knitting", place: "away.example", conversation: false, until: null });
    const text = settings.getByRole("checkbox", { name: /Show message text/ });
    if (await text.isChecked()) await text.click();
    await expect(text).not.toBeChecked();
    // Without a lock the names stay.
    expect(await table()).toContain("Quilting");
    await closeSettings(page);
    const lock = await settingsOf(page, "Devices");
    await lock.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await lock.getByLabel("PIN or password").fill("a longer passphrase");
    await lock.getByLabel("Again").fill("a longer passphrase");
    await lock.getByRole("button", { name: "Lock", exact: true }).click();
    await expect.poll(table, { timeout: 30_000 }).not.toMatch(/Quilting|Knitting/);
    await expect.poll(inApp, { timeout: 30_000 }).not.toMatch(/Quilting|Knitting/);
    // The place itself stays known: a push still says that something came.
    expect(await table()).toContain(new URL(origin).hostname);
  } finally {
    await end();
  }
});

test("a device left out while away keeps the one added meanwhile, and only Remove, or Erase it, deletes one", async ({ browser }) => {
  test.setTimeout(300_000);
  const { page: laptop, origin, signIn, document, store, devices, keys, end } = await oneHome(browser, 86, "qn");
  const wasm = await core();
  try {
    const phone = await signIn();
    await send(phone, "from the phone");
    await expect(log(phone).locator(".message:not(.pending)", { hasText: "from the phone" })).toBeVisible({ timeout: 60_000 });
    const { identitySeed: seed, deviceSeed } = await keys(phone);
    await phone.goto("about:blank");
    const tablet = await signIn();
    await expect(await devices(laptop)).toHaveCount(3, { timeout: 30_000 });
    const dropped = wasm.without_device(seed, document(), wasm.public_key_of(deviceSeed));
    store(dropped, (JSON.parse(wasm.document_info(dropped)) as { version: number }).version);
    // A document only brought to the home left the phone out: the laptop
    // takes it, but offers nothing to erase.
    await laptop.reload();
    const left = await devices(laptop);
    await expect(left.filter({ has: laptop.getByRole("button", { name: /^Remove/ }) })).toHaveCount(1, { timeout: 30_000 });
    await expect(left).toHaveCount(2);

    await phone.goto(origin);
    const asked = phone.getByRole("region", { name: "Did you remove this device?" });
    await asked.getByRole("button", { name: "I didn't remove it" }).click({ timeout: 60_000 });
    await phone.getByRole("button", { name: "Keep it here" }).click();
    await phone.getByRole("dialog", { name: "Your account stays" }).getByRole("button", { name: "Later" }).click({ timeout: 30_000 });
    await expect(log(phone).getByText("from the phone")).toBeVisible({ timeout: 30_000 });
    await laptop.reload();
    const listed = await devices(laptop);
    await expect(listed).toHaveCount(3, { timeout: 30_000 });
    await tablet.reload();
    await expect(tablet.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await expect(tablet.getByRole("heading", { name: "This device was removed from your account." })).toHaveCount(0);

    // Removed as one is that was on the account before the laptop: the tablet
    // is signed out, and the laptop says it may still hold messages until it
    // is erased.
    const word = (url: URL) => url.pathname === "/v1/account/remove-device";
    await laptop.route(word, (route) => route.fulfill({ json: { erases: false } }));
    await laptop.reload();
    const { deviceSeed: tabletSeed } = await keys(tablet);
    const tabletKey = wasm.public_key_of(tabletSeed);
    const theTablet = (await devices(laptop)).filter({ has: laptop.getByRole("button", { name: /^Remove/ }) }).last();
    await theTablet.getByRole("button", { name: /^Remove/ }).click();
    await removeLater(laptop);
    const out = (await devices(laptop)).filter({ hasText: "Signed out. It may still hold messages." });
    await expect(out).toHaveCount(1, { timeout: 30_000 });
    expect(JSON.parse(wasm.document_info(document())).revoked).toContain(tabletKey);
    await tablet.reload();
    await expect(tablet.getByRole("region", { name: "Did you remove this device?" })).toBeVisible({ timeout: 60_000 });
    await laptop.unroute(word);
    // Erase asks first, and says how it left; cancelled, it says nothing.
    await out.getByRole("button", { name: /^Erase/ }).click();
    const sure = laptop.getByRole("alertdialog");
    await expect(sure).toContainText("This device was signed out but not told to delete its messages.");
    await phones(laptop, sure, "57-phone-erase-it");
    await sure.getByRole("button", { name: "Cancel" }).click();
    await tablet.reload();
    await expect(tablet.getByRole("region", { name: "Did you remove this device?" })).toBeVisible({ timeout: 60_000 });
    await expect(out).toHaveCount(1);
    await phones(laptop, out, "58-phone-signed-out-device");
    await out.getByRole("button", { name: /^Erase/ }).click();
    await agree(laptop);
    await expect(out).toHaveCount(0, { timeout: 30_000 });
    await expect(tablet.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible({ timeout: 60_000 });
    await expect(log(phone).getByText("from the phone")).toBeVisible();
  } finally {
    await end();
  }
});

test("a server only named as the account's next home makes no device delete what it kept", async ({ browser }) => {
  const { page, origin, sql, end } = await oneHome(browser, 89, "qw");
  try {
    await send(page, "kept here");
    await expect(log(page).locator(".message:not(.pending)", { hasText: "kept here" })).toBeVisible({ timeout: 60_000 });
    // The home says that the account went on to another server, which this
    // device never followed, and that one says the device was removed.
    sql(`INSERT INTO announced_moves SELECT identity_key, 'quinn@elsewhere.localhost', 99 FROM home_accounts
         ON CONFLICT (identity_key) DO UPDATE SET address = excluded.address, version = excluded.version`);
    await page.route(
      (url) => url.hostname === "elsewhere.localhost",
      (route) =>
        route.request().url().includes("/word/")
          ? route.fulfill({ json: { removed: true, moved_to: null, version: null }, headers: { "access-control-allow-origin": "*" } })
          : route.fulfill({ status: 404, body: "" }),
    );
    const removed = page.getByRole("heading", { name: "This device was removed from your account." });
    const asked = page.waitForResponse((r) => r.url().includes("/.well-known/moose/word/") && r.url().startsWith(origin), { timeout: 30_000 });
    await page.reload();
    expect(await (await asked).json()).toMatchObject({ removed: false, moved_to: "quinn@elsewhere.localhost" });
    // Time for the other's word, were it asked.
    await page.waitForTimeout(5_000);
    await expect(removed).toHaveCount(0);
    await expect(log(page).getByText("kept here")).toBeVisible({ timeout: 30_000 });
  } finally {
    await end();
  }
});

test("a device whose storage the browser deleted says so at the start and leads back in, and one signed out doesn't", async ({ browser }) => {
  test.skip(WEBKIT, "WebKit takes no Secure cookie from a page without TLS, not even at localhost");
  test.setTimeout(180_000);
  const { page, origin, end, code } = await oneHome(browser, 82, "gn");
  try {
    const gone = page.getByRole("heading", { name: "What Moose stored on this device was deleted" });
    const first = page.getByRole("heading", { name: "Welcome to Moose" });
    const quilting = page.getByRole("heading", { name: "Quilting" });
    const erase = async () => {
      await page.goto("about:blank");
      await deleteStorage(page, origin, true);
    };
    const signIn = async () => {
      await page.getByLabel("Your name here").fill("quinn");
      await page.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
      await signInCode(page, code);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      await expect(quilting).toBeVisible({ timeout: 30_000 });
    };
    // Nothing about who it was, and twice: a browser may leave only one.
    expect(await page.evaluate(() => localStorage.getItem("moose.hadAccount"))).toBe("1");
    const cookie = async () => (await page.context().cookies(origin)).find((c) => c.name === "moose.hadAccount");
    const noted = await cookie();
    expect(noted).toMatchObject({ value: "1", path: "/", secure: true, sameSite: "Strict" });
    expect(noted!.expires - Date.now() / 1000).toBeGreaterThan(364 * 24 * 60 * 60);

    await erase();
    await page.goto(origin);
    await expect(gone).toBeVisible({ timeout: 30_000 });
    await expect(first).toHaveCount(0);
    await expect(page.getByText("Your browser may have deleted it", { exact: false })).toBeVisible();
    await expect(page.getByRole("button", { name: "Use a signed-in device" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Forgot your password?" })).toBeVisible();
    await screen(page, "91-storage-deleted");
    await phones(page, page.locator("main, body").first(), "91-phone-storage-deleted");
    // Until one is signed in, also at a link of someone else's.
    await page.reload();
    await expect(gone).toBeVisible({ timeout: 30_000 });
    await page.goto(`${origin}/invite#AAAA`);
    await page.reload();
    await expect(gone).toBeVisible({ timeout: 30_000 });
    await page.goto(origin);
    await expect(gone).toBeVisible({ timeout: 30_000 });
    await signIn();
    await page.reload();
    await expect(quilting).toBeVisible({ timeout: 30_000 });

    // Its localStorage deleted too, as Firefox does; then only the cookie.
    for (const left of ["cookie", "localStorage"]) {
      if (left === "cookie") await page.evaluate(() => localStorage.clear());
      else await page.context().clearCookies();
      await erase();
      await page.goto(origin);
      await expect(gone, `only the ${left} is left`).toBeVisible({ timeout: 30_000 });
      await signIn();
    }

    // Gone on without: the first page, from then on.
    await erase();
    await page.goto(origin);
    await page.getByRole("button", { name: "Go on without that account" }).click({ timeout: 30_000 });
    await expect(first).toBeVisible();
    await page.reload();
    await expect(first).toBeVisible({ timeout: 30_000 });

    // Signed out by the person: nothing was lost.
    await signIn();
    const account = await settingsOf(page, "Devices");
    await account.getByRole("button", { name: /^Sign out/ }).first().click();
    const asks = page.getByRole("dialog", { name: "Sign out of this device?" });
    await asks.getByRole("button", { name: /^Sign out/ }).click();
    await expect(first).toBeVisible({ timeout: 30_000 });
    expect(await cookie()).toBeUndefined();
    await page.reload();
    await expect(first).toBeVisible({ timeout: 30_000 });
    await expect(gone).toHaveCount(0);

    // Ended before the note was gone, as a sign-out cut short would: the
    // storage is the one that had the account.
    await page.evaluate(() => localStorage.setItem("moose.hadAccount", "1"));
    await page.reload();
    await expect(first).toBeVisible({ timeout: 30_000 });
    await expect(gone).toHaveCount(0);

    // And the note goes before anything else does.
    await signIn();
    await page.evaluate(() => {
      const { postMessage } = Worker.prototype;
      Worker.prototype.postMessage = function (message: any, ...rest: any[]) {
        if (JSON.stringify(message).includes('"signOutHere"')) sessionStorage.setItem("left", `${document.cookie}|${localStorage.getItem("moose.hadAccount")}`);
        return (postMessage as any).call(this, message, ...rest);
      };
    });
    await (await settingsOf(page, "Devices")).getByRole("button", { name: /^Sign out/ }).first().click();
    await asks.getByRole("button", { name: /^Sign out/ }).click();
    await expect(first).toBeVisible({ timeout: 30_000 });
    expect(await page.evaluate(() => sessionStorage.getItem("left"))).toBe("|null");
  } finally {
    await end();
  }
});

test("a page open while the browser deletes what it stored says so, and what is typed stays to be copied", async ({ browser }) => {
  test.skip(!CHROMIUM, "only Chromium's own tools delete under an open page as the browser does");
  test.setTimeout(180_000);
  const { page, origin, end } = await oneHome(browser, 104, "rg");
  try {
    await send(page, "from before");
    await expect(log(page).locator(".message:not(.pending)", { hasText: "from before" })).toBeVisible({ timeout: 60_000 });
    await box(page).fill("half a thought");
    await page.waitForTimeout(1_000);
    await deleteStorage(page, origin);
    await expect(page.getByText("What the app stored on this device was deleted, so nothing is sent or received.", { exact: false })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByText("You're offline.", { exact: false })).toHaveCount(0);
    await expect(box(page)).toHaveValue("half a thought");
    await box(page).press("Enter");
    await expect(log(page).locator(".message.failed", { hasText: "half a thought" })).toContainText("Not sent", { timeout: 30_000 });
    await screen(page, "93-storage-deleted-open");
    await expect(page.getByText("You're offline.", { exact: false })).toHaveCount(0);
    // Nor made anew behind the person.
    expect(await page.evaluate(async () => (await indexedDB.databases()).map((d) => d.name))).toEqual([]);
    await page.reload();
    await expect(page.getByRole("heading", { name: "What Moose stored on this device was deleted" })).toBeVisible({ timeout: 30_000 });
  } finally {
    await end();
  }
});

test("Safari's step comes before an account does, and outlives another card's “Later”", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, end } = await oneHome(browser, 133, "sf");
  const safari = await browser.newContext({ userAgent: SAFARI });
  try {
    // The invite says it first, with the link the app from the Dock needs.
    const invite = await inviteFrom(page);
    const joining = await safari.newPage();
    await joining.goto(invite);
    const first = joining.getByText("First add Moose to your Home Screen or Dock", { exact: false });
    await expect(first).toBeVisible({ timeout: 30_000 });
    await expect(joining.getByRole("button", { name: "Copy this link" })).toBeVisible();
    const name = joining.getByLabel("What should people call you?");
    expect((await first.boundingBox())!.y).toBeLessThan((await name.boundingBox())!.y);
    await screen(joining, "94-safari-invite");
    await phones(joining, first, "94-phone-safari-invite");
    await joining.setViewportSize({ width: 1280, height: 720 });
    // So does asking friends, which takes longer than that.
    const asking = await safari.newPage();
    await asking.goto(new URL(invite).origin);
    await asking.getByRole("button", { name: "Forgot your password?" }).click({ timeout: 30_000 });
    await asking.getByRole("button", { name: "Ask your friends" }).click();
    await expect(asking.getByText("your request is deleted after 7 days without a visit")).toBeVisible();
    await screen(asking, "94-safari-ask-friends");
    await asking.close();
    // Whoever goes on here all the same is told until they put it off, and
    // nothing else put off hides it.
    await name.fill("Rey");
    await joining.getByLabel("Choose a password").fill("a seventh horse battery");
    await joining.getByRole("button", { name: /^Join/ }).click();
    await expect(joining.getByRole("heading", { name: "Quilting", exact: true })).toBeVisible({ timeout: 60_000 });
    const step = joining.getByRole("region", { name: "This device's data" });
    await expect(step).toContainText("after 7 days without a visit");
    await joining.evaluate(() => localStorage.setItem("moose.setup", JSON.stringify({ until: Date.now() + 6 * 86_400_000, last: 0, steps: ["recovery"] })));
    await send(joining, "here from Safari");
    // Sent, so also kept: a reload before that may lose it.
    await expect(log(joining).locator(".message:not(.pending)", { hasText: "here from Safari" })).toHaveCount(1, { timeout: 30_000 });
    await joining.reload();
    // The recovery key first: it is what gets them back in after a loss.
    await expect(keyNotice(joining)).toBeVisible({ timeout: 30_000 });
    await expect(step).toHaveCount(0);
    await keyNotice(joining).getByRole("button", { name: "Later" }).click();
    await expect(step).toBeVisible();
    await screen(joining, "94-safari-step");
    await step.getByRole("button", { name: "Later" }).click();
    await expect(step).toHaveCount(0);
  } finally {
    await safari.close();
    await end();
  }
});

test("the app from a Home Screen takes the invite someone was sent", async ({ browser }) => {
  test.setTimeout(120_000);
  const { page, origin, end } = await oneHome(browser, 134, "hs");
  const app = await browser.newContext();
  // As in an app from the Home Screen: no address bar.
  await app.addInitScript(() => {
    const real = window.matchMedia.bind(window);
    window.matchMedia = (query) => (query === "(display-mode: standalone)" ? ({ ...real(query), matches: true } as MediaQueryList) : real(query));
  });
  try {
    const invite = await inviteFrom(page);
    const own = await app.newPage();
    await own.goto(origin);
    const paste = own.getByLabel("Invite link");
    await paste.fill("https://elsewhere.example/invite#abc", { timeout: 30_000 });
    await own.getByRole("button", { name: "Continue" }).click();
    await expect(own.getByRole("alert")).toContainText("That invite is for elsewhere.example.");
    await paste.fill("javascript:alert(1)//invite#abc");
    await own.getByRole("button", { name: "Continue" }).click();
    await expect(own.getByRole("alert")).toContainText("That isn't an invite link.");
    await screen(own, "95-home-screen-invite");
    await paste.fill(invite);
    await own.getByRole("button", { name: "Continue" }).click();
    await expect(own.getByLabel("What should people call you?")).toBeVisible({ timeout: 30_000 });
  } finally {
    await app.close();
    await end();
  }
});

test("a browser that deletes what isn't visited says so, and whoever isn't asked is told once", async ({ browser }) => {
  test.skip(WEBKIT, "the other browser in it is one that isn't WebKit");
  test.setTimeout(180_000);
  const { page, origin, end, code } = await oneHome(browser, 105, "rh");
  const safari = await browser.newContext({ userAgent: SAFARI });
  try {
    const days = (p: Page | Locator) => p.getByText("after 7 days without a visit", { exact: false });
    const other = await safari.newPage();
    await other.goto(origin);
    await expect(other.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    await expect(days(other)).toBeVisible();
    await screen(other, "94-safari-first");
    await other.getByLabel("Your name here").fill("quinn");
    await other.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(other, code);
    await other.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(other.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await expect(days((await settingsOf(other, "Devices"))).last()).toContainText("add Moose to your Home Screen or Dock");
    await expect(other.getByRole("button", { name: "Ask my browser to keep this device's data" })).toHaveCount(0);

    // Nobody is told of 7 days elsewhere. Once the rest is done, a step says
    // where to look, and never again.
    const setup = page.getByRole("region", { name: "Finish setting up" });
    await savesKey(page);
    await setup.getByRole("button", { name: "Test a call" }).click();
    await page.getByRole("button", { name: "Test a call" }).last().click();
    await page.getByRole("button", { name: /^(Done|Skip)$/ }).click({ timeout: 60_000 });
    await expect(setup).toContainText("Your browser may delete the messages kept on this device.");
    await screen(page, "95-setup-data");
    await setup.getByRole("button", { name: "See how" }).click();
    await expect(page.getByRole("heading", { name: "This device's data" })).toBeVisible();
    await expect(days(page)).toHaveCount(0);
    await closeSettings(page);
    await expect(setup).toContainText("Nobody else is here yet.");
    await dialogGone(page);
    await page.reload();
    await expect(setup).toContainText("Nobody else is here yet.", { timeout: 30_000 });
    await page.evaluate(() => localStorage.removeItem("moose.dataSeen"));
    await page.reload();
    await setup.getByRole("button", { name: "Hide" }).click({ timeout: 30_000 });
    await page.reload();
    await expect(setup).toContainText("Nobody else is here yet.", { timeout: 30_000 });
  } finally {
    await safari.close();
    await end();
  }
});

/// Keeps a tab from hearing what the others tell it.
const DEAF = `
{
  const Channel = self.BroadcastChannel;
  self.BroadcastChannel = class extends Channel {
    set onmessage(_) {}
  };
}
`;

test("a tab with no network, back after its device was removed and signed in again, deletes nothing", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, origin, signIn, devices, keys, says, code, end } = await homeToChangeKeys(browser, 106, "ri", DEAF);
  try {
    await says(page, "of the first sign-in");
    const other = await page.context().newPage();
    await other.goto(origin);
    await expect(log(other).getByText("of the first sign-in")).toBeVisible({ timeout: 60_000 });
    await gatewayOf(other).evaluate(() => {
      const at = globalThis as any;
      at.__gateway.offline = true;
      at.__gateway.release();
      const { fetch } = at;
      at.fetch = (...args: unknown[]) => (at.__gateway.offline ? Promise.reject(new TypeError("no network")) : fetch(...args));
    });
    const phone = await signIn();
    await (await devices(phone)).getByRole("button", { name: /^Remove/ }).click();
    await signOutEarlier(phone);
    await page.getByRole("button", { name: "I removed it" }).click({ timeout: 60_000 });
    await agree(page);
    await expect(page.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible({ timeout: 60_000 });
    await page.getByRole("button", { name: "Sign in" }).click();
    await page.getByLabel("Your name here").fill("quinn");
    await page.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(page, code);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await says(page, "of the second sign-in");
    await box(page).fill("half a thought");
    await page.waitForTimeout(2_000);
    const own = (await keys(page)).deviceSeed;

    // It wrote nothing of its own meanwhile, and hears of the removal now.
    await box(other).fill("typed in the old one");
    await other.waitForTimeout(2_000);
    await gatewayOf(other).evaluate(() => void ((globalThis as any).__gateway.offline = false)).catch(() => {});
    await expect(log(other).getByText("of the second sign-in")).toBeVisible({ timeout: 60_000 });
    expect((await keys(page)).deviceSeed).toBe(own);
    expect(await page.evaluate(() => localStorage.getItem("moose.hadAccount"))).toBe("1");
    await page.reload();
    await expect(log(page).getByText("of the second sign-in")).toBeVisible({ timeout: 60_000 });
    await expect(box(page)).toHaveValue("half a thought");
    for (const on of [page, other]) await says(on, "and on");
  } finally {
    await end();
  }
});

test("a tab still open as another signs out writes no account back", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, origin, says, end } = await homeToChangeKeys(browser, 107, "rj", DEAF);
  try {
    await says(page, "kept here");
    const other = await page.context().newPage();
    await other.goto(origin);
    await expect(log(other).getByText("kept here")).toBeVisible({ timeout: 60_000 });
    await (await settingsOf(page, "Devices")).getByRole("button", { name: /^Sign out/ }).first().click();
    await page.getByRole("dialog", { name: "Sign out of this device?" }).getByRole("button", { name: /^Sign out/ }).click();
    const first = (on: Page) => expect(on.getByRole("heading", { name: "Welcome to Moose" })).toBeVisible({ timeout: 60_000 });
    await first(page);
    await box(other).fill("typed after", { timeout: 5_000 }).catch(() => {});
    await box(other).press("Enter", { timeout: 5_000 }).catch(() => {});
    await first(other);
    await page.reload();
    await first(page);
  } finally {
    await end();
  }
});

test("a device added later signs an earlier one out, and erases it with the recovery key", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page: laptop, origin, signIn, devices, end } = await oneHome(browser, 90, "qx");
  try {
    await send(laptop, "from the laptop");
    await expect(log(laptop).locator(".message:not(.pending)", { hasText: "from the laptop" })).toBeVisible({ timeout: 60_000 });
    const phone = await signIn();
    await (await devices(phone)).getByRole("button", { name: /^Remove/ }).click();
    const removing = phone.getByRole("dialog", { name: /^Remove .* from your account\?$/ });
    await removing.getByRole("button", { name: "Yes, remove it" }).click();
    await expect(removing).toContainText("so it keeps the messages it has");
    await removing.getByRole("button", { name: "Remove", exact: true }).click();
    const out = (await devices(phone)).filter({ hasText: "Signed out. It may still hold messages." });
    await expect(out).toHaveCount(1, { timeout: 30_000 });
    await out.getByRole("button", { name: /^Erase/ }).click();
    await agree(phone);
    const erasing = phone.getByRole("dialog", { name: /^Erase / });
    await expect(erasing.getByRole("button", { name: "Erase" })).toBeDisabled();
    await laptop.reload();
    await expect(laptop.getByRole("region", { name: "Did you remove this device?" })).toBeVisible({ timeout: 60_000 });
    await expect(log(laptop).getByText("from the laptop")).toBeVisible();
    const recovery = (await keptAccount(laptop)).recovery as string;
    // Closed: open, it may hear of it before it is looked at here.
    await laptop.goto("about:blank");
    await erasing.getByLabel("Recovery key").fill("not my recovery key");
    await erasing.getByRole("button", { name: "Erase" }).click();
    await expect(erasing.getByRole("alert")).toContainText("That isn't your recovery key.", { timeout: 30_000 });
    await erasing.getByLabel("Recovery key").fill(recovery);
    await erasing.getByRole("button", { name: "Erase" }).click();
    await expect(out).toHaveCount(0, { timeout: 30_000 });
    await laptop.goto(origin);
    await expect(laptop.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible({ timeout: 60_000 });
  } finally {
    await end();
  }
});

test("a sign-in is told on the account's other devices, and one of no known device is ended there", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page: laptop, signIn, sql, end } = await oneHome(browser, 93, "qs");
  try {
    const phone = await signIn();
    const told = laptop.getByRole("region", { name: "New sign-in" });
    await expect(told).toContainText("signed in to on another device today", { timeout: 30_000 });
    await expect(phone.getByRole("region", { name: "New sign-in" })).toHaveCount(0);
    // As of someone who only knows the password, with an app of their own
    // that names no device.
    await expect.poll(() => sql("SELECT count(*) FROM account_sessions WHERE proved_device IS NOT NULL")).toBe("2");
    sql(
      "UPDATE account_sessions SET device_key = NULL, proved_device = NULL WHERE id = (SELECT max(id) FROM account_sessions)",
    );
    await settingsOf(laptop, "Devices");
    const others = laptop.getByRole("list", { name: "Other sign-ins" });
    await expect(others.getByRole("listitem")).toHaveCount(1, { timeout: 30_000 });
    await expect(others).toContainText("Unknown device");
    await others.getByRole("button", { name: /^End the sign-in/ }).click();
    await expect(others).toHaveCount(0, { timeout: 30_000 });
    expect(sql("SELECT count(*) FROM account_sessions")).toBe("1");
    await closeSettings(laptop);
    await told.getByRole("button", { name: "Yes", exact: true }).click();
    await expect(told).toHaveCount(0);
  } finally {
    await end();
  }
});

test("a sign-in that the person says wasn't theirs is signed out, and new keys end what it copied", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, signIn, sql, end } = await oneHome(browser, 221, "wa");
  try {
    const stranger = await signIn();
    const told = laptop.getByRole("region", { name: "New sign-in" });
    await expect(told).toContainText("Was this you?", { timeout: 30_000 });
    await expect.poll(() => sql("SELECT count(*) FROM account_sessions WHERE proved_device IS NOT NULL")).toBe("2");
    const recovery = (await keptAccount(laptop)).recovery as string;
    const old = sql("SELECT encode(identity_key, 'hex') FROM home_accounts");
    await told.getByRole("button", { name: "No", exact: true }).click();
    const next = laptop.getByRole("dialog", { name: "It's signed out. Do you have your recovery key?" });
    await expect(next).toBeVisible({ timeout: 30_000 });
    expect(sql("SELECT count(*) FROM account_sessions")).toBe("1");
    await screen(laptop, "90-not-me");
    await phones(laptop, laptop.getByRole("dialog"), "90-phone-not-me");
    await next.getByRole("button", { name: "Make new keys…" }).click();
    const keys = laptop.getByRole("dialog", { name: "Change keys" });
    await keys.getByLabel("Recovery key").fill(recovery);
    await keys.getByLabel("New password").fill("a battery of horses");
    await keys.getByRole("button", { name: "Change keys" }).click();
    await expect(keys).toHaveCount(0, { timeout: 60_000 });
    await expect(told).toHaveCount(0, { timeout: 30_000 });
    expect(sql("SELECT encode(identity_key, 'hex') FROM home_accounts")).not.toBe(old);
    await expect(stranger.getByRole("heading", { name: "Quilting" })).toHaveCount(0, { timeout: 60_000 });
  } finally {
    await end();
  }
});

test("without the recovery key, a stranger is signed out and the person hears what they may still hold", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, signIn, sql, end } = await oneHome(browser, 222, "wb");
  try {
    // Someone with the password whose app names the person's own laptop.
    await signIn();
    await expect.poll(() => sql("SELECT count(*) FROM account_sessions WHERE proved_device IS NOT NULL")).toBe("2");
    const own = "(SELECT device_key FROM account_sessions ORDER BY id LIMIT 1)";
    sql(`UPDATE account_sessions SET device_key = ${own}, proved_device = NULL WHERE id = (SELECT max(id) FROM account_sessions)`);
    sql(`UPDATE account_notices SET device_key = ${own} WHERE kind = 'sign-in'`);
    await laptop.reload();
    const told = laptop.getByRole("region", { name: "New sign-in" });
    await told.getByRole("button", { name: "No", exact: true }).click({ timeout: 60_000 });
    await laptop.getByRole("dialog", { name: /^It's signed out/ }).getByRole("button", { name: "I don't have the key" }).click({ timeout: 30_000 });
    // Only what named the laptop is gone, not the laptop.
    expect(sql("SELECT count(*) FROM account_sessions")).toBe("1");
    const still = laptop.getByRole("dialog", { name: "The stranger may still hold your old keys" });
    await expect(still).toContainText("Only new keys stop that.");
    await screen(laptop, "91-not-me-no-key");
    await phones(laptop, laptop.getByRole("dialog"), "91-phone-not-me-no-key");
    // Put off, the question stays.
    await still.getByRole("button", { name: "Not now" }).click();
    await expect(told).toBeVisible();
    await told.getByRole("button", { name: "No", exact: true }).click();
    await laptop.getByRole("button", { name: "I don't have the key" }).click({ timeout: 30_000 });
    await still.getByRole("button", { name: "Set a new password…" }).click();
    const change = laptop.getByRole("dialog", { name: "Change password" });
    await change.getByLabel("Current password").fill("correct horse battery");
    await change.getByLabel("New password").fill("a battery of horses");
    await change.getByRole("button", { name: "Change", exact: true }).click();
    await expect(change).toHaveCount(0, { timeout: 30_000 });
    await expect(told).toHaveCount(0, { timeout: 30_000 });
  } finally {
    await end();
  }
});

/// The token `page` keeps for its home, and when it was given.
const signInOf = async (page: Page) => (await keptAccount(page)) as { token: string; signIn?: { token: string; at: number; renewed: number } };
/// Makes everything the home of `sql` knows of sign-ins `days` older.
const older = (sql: (query: string) => string, days: number) =>
  sql(`UPDATE account_sessions SET created_at = created_at - interval '${days} days', signed_in_at = signed_in_at - interval '${days} days', used_at = used_at - interval '${days} days', expires_at = expires_at - interval '${days} days'`);

test("a device that is used stays signed in past its token, in every tab, and one that was removed doesn't", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, origin, signIn, sql, devices, end } = await oneHome(browser, 224, "wd");
  try {
    const other = await laptop.context().newPage();
    await other.goto(origin);
    await expect(other.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    const phone = await signIn();
    await expect.poll(() => sql("SELECT count(*) FROM account_sessions WHERE proved_device IS NOT NULL"), { timeout: 30_000 }).toBe("2");
    const { token: first } = await signInOf(laptop);
    const answers = (token: string) => laptop.evaluate(async (token) => (await fetch("/v1/account/me", { headers: { authorization: `Bearer ${token}` } })).status, token);
    expect(await answers(first)).toBe(200);
    // Out of use for four months, its token is long over.
    older(sql, 120);
    expect(await answers(first)).toBe(401);
    // While its server is too busy to say, it isn't signed out, and asks again.
    const renewal = "**/v1/account/session/renew";
    let busy = 0;
    await laptop.context().route(renewal, (route) => {
      busy += 1;
      return route.fulfill({ status: 503, body: "" });
    });
    await laptop.reload();
    await expect(laptop.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => busy, { timeout: 30_000 }).toBeGreaterThan(0);
    await laptop.waitForTimeout(5_000);
    await expect(laptop.getByRole("region", { name: "You're signed out" })).toHaveCount(0);
    expect((await signInOf(laptop)).token).toBe(first);
    await laptop.context().unroute(renewal);
    await expect.poll(async () => (await signInOf(laptop)).token, { timeout: 90_000 }).not.toBe(first);
    await laptop.reload();
    await expect(laptop.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await expect.poll(async () => (await signInOf(laptop)).token, { timeout: 30_000 }).not.toBe(first);
    const second = (await signInOf(laptop)).token;
    expect(await answers(second)).toBe(200);
    // The tab beside it goes on with that one, and asks for no other.
    await settingsOf(other, "Privacy and security");
    await other.getByRole("button", { name: "Manage your passkeys…" }).click();
    await expect(other.getByText("You have none.")).toBeVisible({ timeout: 30_000 });
    expect((await signInOf(laptop)).token).toBe(second);
    expect(await answers(second)).toBe(200);
    await expect(laptop.getByRole("region", { name: "You're signed out" })).toHaveCount(0);
    // A week on, at a server that renews none for now: it goes on with the
    // one it has, and doesn't ask over and over.
    await other.close();
    let asked = 0;
    await laptop.context().route("**/v1/account/challenge", (route) => {
      asked += 1;
      return route.fulfill({ status: 503, body: "" });
    });
    await changeKept(laptop, { set: { signIn: { token: second, at: Date.now(), renewed: Date.now() - 8 * 24 * 3600 * 1000 } } });
    await laptop.reload();
    await expect.poll(() => asked, { timeout: 30_000 }).toBeGreaterThan(0);
    await send(laptop, "still here");
    await expect(log(laptop).locator(".message:not(.pending)", { hasText: "still here" })).toBeVisible({ timeout: 60_000 });
    await laptop.waitForTimeout(5_000);
    expect(asked).toBeLessThan(4);
    expect((await signInOf(laptop)).token).toBe(second);
    await expect(laptop.getByRole("region", { name: "You're signed out" })).toHaveCount(0);
    // Once it does again, a new one takes its place before it ends.
    await laptop.context().unroute("**/v1/account/challenge");
    await laptop.reload();
    await expect.poll(async () => (await signInOf(laptop)).token, { timeout: 30_000 }).not.toBe(second);
    await expect.poll(() => answers(second)).toBe(401);
    // One taken off the account stays out.
    await (await devices(laptop)).getByRole("button", { name: /^Remove/ }).click();
    await removeLater(laptop);
    await expect(phone.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible({ timeout: 60_000 });
    expect(sql("SELECT count(*) FROM account_sessions")).toBe("1");
  } finally {
    await end();
  }
});

test("with the password asked for every 90 days, a device isn't kept signed in past them", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page: laptop, sql, end } = await oneHome(browser, 225, "we");
  try {
    await expect.poll(async () => (await signInOf(laptop)).signIn?.token, { timeout: 30_000 }).toBeTruthy();
    const { token } = await signInOf(laptop);
    const day = 24 * 3600 * 1000;
    await changeKept(laptop, { set: { signIn: { token, at: Date.now() - 61 * day, renewed: Date.now() - 30 * day }, strict: [{ choice: "password90", addedAt: Date.now() }] } });
    older(sql, 31);
    await laptop.reload();
    const banner = laptop.getByRole("region", { name: "You're signed out" });
    await expect(banner).toBeVisible({ timeout: 30_000 });
    await banner.getByRole("button", { name: "Sign in again…" }).click();
    const dialog = laptop.getByRole("dialog", { name: "Sign in again" });
    await dialog.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await dialog.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(dialog).toHaveCount(0, { timeout: 30_000 });
    await expect(banner).toHaveCount(0);
  } finally {
    await end();
  }
});

test("a forgotten password is replaced from a signed-in device after three days, unless another one objects", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, origin, signIn, sql, end } = await oneHome(browser, 226, "wf");
  const { context, page: fresh } = await person(browser);
  try {
    const phone = await signIn();
    await expect.poll(() => sql("SELECT count(*) FROM account_sessions WHERE proved_device IS NOT NULL"), { timeout: 30_000 }).toBe("2");
    const ask = async (password: string) => {
      const account = await settingsOf(laptop, "Privacy and security");
      await account.getByRole("button", { name: "Change password…" }).click();
      await laptop.getByRole("dialog", { name: "Change password" }).getByRole("button", { name: "Set a new one with this device" }).click();
      const asking = laptop.getByRole("dialog", { name: "Set a new password" });
      await asking.getByLabel("New password").fill(password);
      await asking.getByRole("button", { name: "Set it in three days" }).click();
      return asking;
    };
    // The account is minutes old: no way for whoever just got in.
    const early = await ask("lantern harbour quiet 9");
    await expect(early.getByRole("alert")).toContainText("hasn't been on your account for 30 days yet", { timeout: 30_000 });
    await screen(laptop, "94-ask-password");
    await phones(laptop, laptop.getByRole("dialog").last(), "94-phone-ask-password");
    await early.getByRole("button", { name: "Cancel" }).click();
    await closeSettings(laptop);
    sql("UPDATE home_accounts SET created_at = now() - interval '40 days'");
    sql("UPDATE listed_devices SET listed_at = '-infinity'");
    const asked = await ask("lantern harbour quiet 9");
    await expect(laptop.getByRole("dialog", { name: "Your new password is on its way" })).toBeVisible({ timeout: 30_000 });
    await expect(asked).toHaveCount(0);
    await laptop.getByRole("button", { name: "OK" }).click();
    await closeSettings(laptop);
    // The recovery key here opens with it too, once it counts, and not if it
    // is cancelled.
    const { identity, recovery } = (await keptAccount(laptop)) as { identity: string; recovery: string };
    const { deviceSeed } = JSON.parse(identity) as { deviceSeed: string };
    const copies = async () => (await copiesBy(laptop, deviceSeed))?.length;
    expect(await copies()).toBe(2);
    const told = phone.getByRole("region", { name: "Someone asked for a new password" });
    await expect(told).toContainText("asked for a new password for your account.", { timeout: 30_000 });
    await screen(phone, "95-password-asked");
    await phones(phone, told, "95-phone-password-asked");
    await expect(laptop.getByRole("region", { name: "Your new password" })).toBeVisible({ timeout: 30_000 });
    await told.getByRole("button", { name: "Cancel it" }).click();
    await expect(told).toHaveCount(0, { timeout: 30_000 });
    await expect(laptop.getByRole("region", { name: "Your new password" })).toHaveCount(0, { timeout: 30_000 });
    expect(sql("SELECT count(*) FROM password_requests")).toBe("0");
    await expect.poll(copies, { timeout: 30_000 }).toBe(1);
    // Asked again, and nobody objects. A device long signed out hears of it too.
    await ask("lantern harbour quiet 9");
    await laptop.getByRole("button", { name: "OK" }).click({ timeout: 30_000 });
    await closeSettings(laptop);
    sql("DELETE FROM account_sessions WHERE id = (SELECT max(id) FROM account_sessions)");
    await phone.reload();
    await expect(told).toBeVisible({ timeout: 60_000 });
    // Two hours and a start of the app later the copy waits still.
    await copiesBy(laptop, deviceSeed, 2 * 3600 * 1000);
    const looked = laptop.waitForResponse((r) => new URL(r.url()).pathname === "/v1/account/vault");
    await laptop.reload();
    await looked;
    await expect(laptop.getByRole("region", { name: "Your new password" })).toBeVisible({ timeout: 30_000 });
    await laptop.waitForTimeout(1_000);
    expect(await copies()).toBe(2);
    sql("UPDATE password_requests SET due_at = now() - interval '1 second'");
    await fresh.goto(origin);
    await fresh.getByRole("button", { name: "Forgot your password?" }).click({ timeout: 30_000 });
    await expect(fresh.getByText("Are you still signed in anywhere?")).toBeVisible();
    await screen(fresh, "96-forgot");
    await phones(fresh, fresh.locator("main, body").first(), "96-phone-forgot");
    await fresh.getByRole("button", { name: "I have none of these" }).click();
    await expect(fresh.getByText("Start again with a new account")).toBeVisible();
    await fresh.getByRole("button", { name: "Back" }).click();
    await fresh.getByRole("button", { name: "Back" }).click();
    await fresh.getByLabel("Your name here").fill("quinn");
    await fresh.getByRole("textbox", { name: "Password" }).fill("lantern harbour quiet 9");
    await signInCode(fresh, await keptCode(laptop));
    await fresh.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(fresh.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await changeKept(laptop, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
    await expect(laptop.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    expect((await keptAccount(laptop)).recovery).toBeNull();
    expect(await keyBy(laptop, "lantern harbour quiet 9")).toBe(recovery);
    expect(await copies()).toBe(1);
  } finally {
    await context.close();
    await end();
  }
});

test("a password signs in elsewhere only with the account code that goes with it now", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: owner, origin, sql, code, end } = await oneHome(browser, 260, "ac");
  const contexts: BrowserContext[] = [];
  const signsIn = async (page: Page, password: string, typed: string) => {
    await page.getByRole("textbox", { name: "Password" }).fill(password);
    await signInCode(page, typed);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
  };
  const at = async () => {
    const { context, page } = await person(browser);
    contexts.push(context);
    await page.goto(origin);
    await page.getByLabel("Your name here").fill("quinn");
    return page;
  };
  try {
    expect(await accountCode(owner)).toBe(code);
    const invite = await inviteFrom(owner);
    const { context, page: other } = await person(browser);
    contexts.push(context);
    await other.goto(invite);
    await other.getByLabel("What should people call you?").fill("Ruth");
    await other.getByLabel("Choose a password").fill("correct horse battery");
    await other.getByRole("button", { name: "Join Quilting" }).click();
    await expect(other.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
    const theirs = await keptCode(other);
    expect(theirs).not.toBe(code);

    const second = await at();
    let asked = 0;
    second.context().on("request", (request) => {
      if (request.url().includes("/v1/account/password/login/")) asked++;
    });
    // One mistyped is found on the device, which asks the server nothing.
    await signsIn(second, "correct horse battery", code.slice(0, -1));
    await expect(second.getByRole("alert")).toContainText("That isn't an account code.");
    expect(asked).toBe(0);
    // Another account's is refused as a wrong password is.
    await signsIn(second, "correct horse battery", theirs);
    await expect(second.getByRole("alert")).toContainText("That name, password and account code don't match an account here.", { timeout: 30_000 });
    expect(asked).toBeGreaterThan(0);
    await signsIn(second, "correct horse battery", code);
    await expect(second.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
    expect(await keptCode(second)).toBe(code);

    // Signed out, keeping what it has, and the password is changed elsewhere.
    sql("DELETE FROM account_sessions WHERE id = (SELECT max(id) FROM account_sessions)");
    await changesPassword(owner, "correct horse battery", "a second horse battery");
    const renewed = await accountCode(owner);
    expect(renewed).not.toBe(code);

    // The code the device kept is the old one: it says to type the new one.
    await second.reload();
    await second.getByRole("region", { name: "You're signed out" }).getByRole("button", { name: "Sign in again…" }).click({ timeout: 30_000 });
    const dialog = second.getByRole("dialog", { name: "Sign in again" });
    await dialog.getByRole("textbox", { name: "Password" }).fill("a second horse battery");
    await dialog.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(dialog.getByRole("alert")).toContainText("type its new account code", { timeout: 30_000 });
    await signInCode(dialog, renewed);
    await dialog.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(dialog).toHaveCount(0, { timeout: 30_000 });

    // Nor does the old code sign in anywhere else.
    const third = await at();
    await signsIn(third, "a second horse battery", code);
    await expect(third.getByRole("alert")).toContainText("don't match an account here", { timeout: 30_000 });
    await signsIn(third, "a second horse battery", renewed);
    await expect(third.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("a passkey is added and removed in Settings with a way into the account", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, signIn, sql, end } = await oneHome(browser, 227, "wg");
  try {
    const phone = await signIn();
    await (await settingsOf(laptop, "Privacy and security")).getByRole("button", { name: "Manage your passkeys…" }).click();
    const passkeys = laptop.getByRole("dialog", { name: "Passkeys" });
    await expect(passkeys.getByText("You have none.")).toBeVisible({ timeout: 30_000 });
    await passkeys.getByRole("button", { name: "Add a passkey…" }).click();
    const sure = laptop.getByRole("dialog", { name: "Is this you?" });
    await sure.getByLabel("Your password").fill("not my password");
    await sure.getByRole("button", { name: "Add passkey" }).click();
    await expect(sure.getByRole("alert")).toContainText("That isn't your account password.", { timeout: 30_000 });
    expect(sql("SELECT count(*) FROM passkeys")).toBe("0");
    await sure.getByLabel("Your password").fill("correct horse battery");
    await screen(laptop, "97-add-passkey");
    await phones(laptop, sure, "97-phone-add-passkey");
    await sure.getByRole("button", { name: "Add passkey" }).click();
    await expect(passkeys.getByRole("listitem")).toHaveCount(1, { timeout: 30_000 });
    await expect(passkeys.getByRole("listitem")).toContainText(`, ${new Date().getFullYear()} at`);
    await screen(laptop, "98-passkeys");
    await phones(laptop, passkeys, "98-phone-passkeys");
    const told = phone.getByRole("region", { name: "New passkey" });
    await expect(told).toContainText("Was this you?", { timeout: 30_000 });
    await told.getByRole("button", { name: "Yes" }).click();
    await expect(told).toHaveCount(0, { timeout: 30_000 });

    await passkeys.getByRole("button", { name: "Remove…" }).click();
    const removing = laptop.getByRole("dialog", { name: "Remove this passkey?" });
    await removing.getByLabel("Your password").fill("correct horse battery");
    await removing.getByRole("button", { name: "Remove" }).click();
    await expect(passkeys.getByText("You have none.")).toBeVisible({ timeout: 30_000 });
    await expect(phone.getByRole("region", { name: "Passkey removed" })).toBeVisible({ timeout: 30_000 });
  } finally {
    await end();
  }
});

test("an app, which can't use passkeys, is signed in with one by the browser, once its code is typed there", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: quinn, origin, sql, end } = await oneHome(browser, 228, "wh");
  const ruth = await joinsQuilting(browser, quinn, "Ruth");
  const app = await browser.newContext();
  try {
    await inDesktopApp(app, () => ({ freeSpace: async () => ({ bytes: 1e12 }) }));
    const inApp = await app.newPage();
    await inApp.goto(origin);
    await inApp.getByRole("button", { name: "Use your passkey in the browser" }).click({ timeout: 30_000 });
    const opened = app.waitForEvent("page");
    await inApp.getByRole("button", { name: "Open the browser" }).click({ timeout: 30_000 });
    const link = await (await opened).evaluate(() => location.href);
    await (await opened).close();
    // Ruth's browser has the passkey, and is signed in to nothing.
    const web = ruth.page;
    await (await settingsOf(web, "Account")).getByRole("button", { name: "Sign out of this device…" }).click();
    await web.getByRole("dialog", { name: "Sign out of this device?" }).getByRole("button", { name: /^Sign out/ }).click();
    await expect(web.getByRole("heading", { name: "Welcome to Moose" })).toBeVisible({ timeout: 60_000 });
    const before = sql("SELECT count(*) FROM account_sessions");
    await web.goto(link);
    await expect(web.getByRole("heading", { name: "Sign in the app with your passkey" })).toBeVisible({ timeout: 30_000 });
    const code = inApp.locator(".link-code");
    await expect(code).toHaveText(/^\d{6}$/, { timeout: 30_000 });
    await screen(web, "99-passkey-for-app");
    await phones(web, web.locator("main, body").first(), "99-phone-passkey-for-app");
    const right = (await code.textContent())!;
    await web.getByLabel("The code the app shows").fill(right === "000000" ? "000001" : "000000");
    await web.getByRole("button", { name: "Use your passkey" }).click();
    await expect(web.getByRole("alert")).toContainText("That code doesn't match", { timeout: 30_000 });
    expect(sql("SELECT count(*) FROM account_sessions")).toBe(before);
    await web.getByLabel("The code the app shows").fill(right);
    await web.getByRole("button", { name: "Use your passkey" }).click();
    await expect(web.getByText("Now press Sign in in the app.")).toBeVisible({ timeout: 30_000 });
    await inApp.getByRole("button", { name: "Sign in", exact: true }).click({ timeout: 30_000 });
    await expect(inApp.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    // The browser keeps nothing of it.
    await web.goto(origin);
    await expect(web.getByRole("heading", { name: "Welcome to Moose" })).toBeVisible({ timeout: 30_000 });
  } finally {
    await app.close();
    await ruth.context.close();
    await end();
  }
});

test("a device the person lost is signed out, and new keys are offered or its danger told", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, signIn, sql, devices, end } = await oneHome(browser, 223, "wc");
  try {
    const recovery = (await keptAccount(laptop)).recovery as string;
    const old = sql("SELECT encode(identity_key, 'hex') FROM home_accounts");
    const lose = async (signedIn: number) => {
      await expect.poll(() => sql("SELECT count(*) FROM account_sessions WHERE proved_device IS NOT NULL"), { timeout: 30_000 }).toBe(String(signedIn));
      const other = (await devices(laptop)).getByRole("button", { name: /^Remove/ });
      await other.click({ timeout: 30_000 });
      const ask = laptop.getByRole("dialog", { name: /^Remove .* from your account\?$/ });
      await expect(ask).toContainText("Do you still have it?");
      await screen(laptop, "92-still-have-it");
      await phones(laptop, laptop.getByRole("dialog").last(), "92-phone-still-have-it");
      await ask.getByRole("button", { name: "No, it's gone" }).click();
      const next = laptop.getByRole("dialog", { name: "It's signed out. Make new keys too?" });
      await expect(next).toBeVisible({ timeout: 30_000 });
      expect(sql("SELECT count(*) FROM account_sessions")).toBe("1");
      return next;
    };
    await signIn();
    await (await lose(2)).getByRole("button", { name: "I don't have the key" }).click();
    const warned = laptop.getByRole("dialog", { name: /can still do$/ });
    await expect(warned).toContainText("Only new keys stop that.");
    await screen(laptop, "93-lost-no-key");
    await phones(laptop, laptop.getByRole("dialog").last(), "93-phone-lost-no-key");
    await warned.getByRole("button", { name: "OK" }).click();
    expect(sql("SELECT encode(identity_key, 'hex') FROM home_accounts")).toBe(old);
    await signIn();
    await (await lose(2)).getByRole("button", { name: "Make new keys…" }).click();
    const keys = laptop.getByRole("dialog", { name: "Change keys" });
    await keys.getByLabel("Recovery key").fill(recovery);
    await keys.getByLabel("New password").fill("a battery of horses");
    await keys.getByRole("button", { name: "Change keys" }).click();
    await expect(keys).toHaveCount(0, { timeout: 60_000 });
    expect(sql("SELECT encode(identity_key, 'hex') FROM home_accounts")).not.toBe(old);
  } finally {
    await end();
  }
});

test("the recovery key alone sets a password only for the account it was made for", async ({ browser }) => {
  test.setTimeout(300_000);
  const { page: owner, origin, sql, end } = await oneHome(browser, 301, "mk");
  const { context, page: phone } = await person(browser);
  const { context: second, page: laptop } = await person(browser);
  const { context: third, page: tablet } = await person(browser);
  try {
    const recovery = (await keptAccount(owner)).recovery as string;
    const items = () => sql("SELECT string_agg(item, ' ' ORDER BY item) FROM vault_items WHERE item LIKE 'wrap/%'");
    await expect.poll(items, { timeout: 30_000 }).toBe("wrap/password wrap/recovery wrap/recovery/identity");
    // Another account.
    const keys = await core();
    const host = new URL(origin).hostname;
    const other = JSON.parse(keys.new_identity("Quinn", "quinn", host, "phone", Date.now())) as Record<"identitySeed" | "document" | "recovery", string>;
    const document = keys.with_recovery(other.identitySeed, other.document, other.recovery, recovery, Date.now());
    const key = keys.vault_key();
    const identity = keys.vault_seal(key, "identity", new TextEncoder().encode(JSON.stringify({ ...other, document })));
    let serves: "another, named" | "another" | "its own" = "another, named";
    let sets = 0;
    await context.route("**/v1/account/password/change/**", (route) => {
      sets++;
      return route.continue();
    });
    await context.route(
      (url) => url.pathname === "/v1/account/vault",
      async (route) => {
        const response = await route.fetch({ url: route.request().url().replace(host, "127.0.0.1") });
        const answer = (await response.json()) as { items: { item: string; ciphertext: string }[] };
        if (serves !== "its own") {
          const named = answer.items.filter((i) => i.item === "wrap/recovery/identity");
          answer.items = [
            { ...answer.items[0], item: "identity", ciphertext: identity },
            { ...answer.items[0], item: "wrap/recovery", ciphertext: keys.wrap_for_recovery(key, document) },
            ...(serves === "another" ? [] : named),
          ];
        }
        await route.fulfill({ response, json: answer });
      },
    );
    await context.route("**/.well-known/moose/id/quinn", (route) =>
      serves === "its own" ? route.continue() : route.fulfill({ body: Buffer.from(document, "base64url"), contentType: "application/octet-stream" }),
    );
    await phone.goto(origin);
    await phone.getByRole("button", { name: "Forgot your password?" }).click();
    await phone.getByRole("button", { name: "Use your recovery key" }).click();
    await phone.getByLabel("Your name here").fill("quinn");
    await phone.getByLabel("Recovery key").fill(recovery);
    await phone.getByLabel("New password").fill("a horse of another colour");
    const signIn = phone.getByRole("button", { name: "Sign in", exact: true });
    await signIn.click();
    await expect(phone.getByText("made for another account than the one your server gave")).toBeVisible({ timeout: 30_000 });
    serves = "another";
    // It was another warning that they go on from.
    await phone.getByRole("button", { name: "Sign in anyway" }).click();
    await expect(phone.getByText("has nothing that shows that this is the account your recovery key was made for")).toBeVisible({ timeout: 30_000 });
    await expect(phone.getByRole("button", { name: "Sign in anyway" })).toBeEnabled();
    await phones(phone, phone.locator("form.sign-in"), "61-phone-recovery-unconfirmed");
    expect(sets).toBe(0);
    serves = "its own";
    // Typed anew, it is asked about anew.
    await phone.getByLabel("Recovery key").fill("");
    await phone.getByLabel("Recovery key").fill(recovery);
    await signIn.click();
    await expect(phone.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
    expect(sets).toBe(2);

    // Nothing says whose it is any more: once in, the key says so again only
    // after they compared safety numbers. No device that has the key is open.
    await owner.goto("about:blank");
    await phone.goto("about:blank");
    sql("DELETE FROM vault_items WHERE item = 'wrap/recovery/identity'");
    await laptop.goto(origin);
    await laptop.getByRole("button", { name: "Forgot your password?" }).click();
    await laptop.getByRole("button", { name: "Use your recovery key" }).click();
    await laptop.getByLabel("Your name here").fill("quinn");
    await laptop.getByLabel("Recovery key").fill(recovery);
    await laptop.getByLabel("New password").fill("a horse of a third colour");
    await laptop.getByRole("button", { name: "Sign in", exact: true }).click();
    await laptop.getByRole("button", { name: "Sign in anyway" }).click({ timeout: 30_000 });
    await expect(laptop.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
    const settings = await settingsOf(laptop, "Recovery");
    for (const compared of [false, true]) {
      await settings.getByRole("button", { name: "Check recovery key…" }).click();
      const check = laptop.getByRole("dialog", { name: "Check your recovery key" });
      // The question names the recovery key too.
      const typed = check.getByRole("textbox", { name: "Recovery key" });
      await typed.fill(recovery);
      const box = check.getByRole("checkbox", { name: "I compared safety numbers" });
      // Asked while the key stands there, and after a check that came first.
      if (!compared) await expect(box).toBeVisible();
      await typed.press("Enter");
      await expect(check.getByRole("status")).toContainText("it opens what your server keeps for you", { timeout: 30_000 });
      await expect(box).toBeVisible();
      await expect(box).not.toBeChecked();
      if (compared) await box.check();
      await check.getByRole("button", { name: "Done" }).click();
      await expect(check).toHaveCount(0);
      await expect.poll(items, { timeout: 30_000 }).toBe(`wrap/password wrap/recovery${compared ? " wrap/recovery/identity" : ""}`);
    }

    // A device signed in by the password doesn't know either, and takes the
    // key's own word without asking.
    await tablet.goto(origin);
    await tablet.getByLabel("Your name here").fill("quinn");
    await tablet.getByLabel("Password", { exact: true }).fill("a horse of a third colour");
    await signInCode(tablet, await keptCode(laptop));
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(tablet.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
    expect((await keptAccount(tablet)).accountUnsure).toBe(true);
    await (await settingsOf(tablet, "Recovery")).getByRole("button", { name: "Check recovery key…" }).click();
    const check = tablet.getByRole("dialog", { name: "Check your recovery key" });
    await check.getByLabel("Recovery key").fill(recovery);
    await expect.poll(async () => (await keptAccount(tablet)).accountUnsure, { timeout: 30_000 }).toBeUndefined();
    await expect(check.getByRole("checkbox")).toHaveCount(0);
    // The one that made the account was never in doubt.
    await owner.goto(`${origin}/healthz`);
    expect((await keptAccount(owner)).accountUnsure).toBeUndefined();
  } finally {
    await second.close();
    await third.close();
    await context.unrouteAll({ behavior: "ignoreErrors" });
    await context.close();
    await end();
  }
});

test("the recovery key alone signs in and sets a new password, and deletes the account from every device", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: owner, origin, sql, end } = await oneHome(browser, 96, "qu");
  const contexts: BrowserContext[] = [];
  const at = async () => {
    const { context, page } = await person(browser);
    contexts.push(context);
    await page.goto(origin);
    await expect(page.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    await page.getByLabel("Your name here").fill("wren");
    return page;
  };
  try {
    await owner.getByRole("button", { name: "Invite people" }).click();
    const invite = await owner.getByLabel("Community invite link").inputValue();
    await owner.getByRole("button", { name: "Close" }).click();
    const { context, page: laptop } = await person(browser);
    contexts.push(context);
    await laptop.goto(invite);
    await laptop.getByLabel("What should people call you?").fill("Wren");
    await laptop.getByLabel("Choose a password").fill("correct horse battery");
    await laptop.getByRole("button", { name: "Join Quilting" }).click();
    const members = owner.getByRole("complementary", { name: "Members" });
    await expect(members.getByText("Wren")).toBeVisible({ timeout: 60_000 });
    await send(laptop, "from the laptop");
    await expect(log(laptop).locator(".message:not(.pending)", { hasText: "from the laptop" })).toBeVisible({ timeout: 60_000 });
    const recovery = (await keptAccount(laptop)).recovery as string;
    const phone = await at();
    await phone.getByRole("button", { name: "Forgot your password?" }).click();
    await phone.getByRole("button", { name: "Use your recovery key" }).click();
    await expect(phone.getByLabel("Your name here")).toHaveValue("wren");
    await phone.getByLabel("Recovery key").fill((await core()).new_recovery_key());
    await phone.getByLabel("New password").fill("a horse of another colour");
    // The recovery key needs no account code.
    await expect(phone.getByLabel("Account code")).toHaveCount(0);
    await phone.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(phone.getByRole("alert")).toContainText("don't match an account here", { timeout: 30_000 });
    await phones(phone, phone.locator("form.sign-in"), "61-phone-recovery-sign-in");
    await phone.getByLabel("Recovery key").fill(recovery);
    await phone.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(phone.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
    const tablet = await at();
    await tablet.getByRole("textbox", { name: "Password" }).fill("a horse of another colour");
    await signInCode(tablet, await keptCode(phone));
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(tablet.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });

    await settingsOf(phone, "Account");
    await phone.getByRole("button", { name: "Delete account…" }).click();
    const sure = phone.getByRole("dialog", { name: "Delete your account?" });
    await expect(sure.getByRole("button", { name: "Delete account" })).toBeDisabled();
    await sure.getByLabel("Recovery key").fill("not my recovery key");
    await sure.getByRole("button", { name: "Delete account" }).click();
    await expect(sure.getByRole("alert")).toContainText("That isn't your recovery key.");
    await phones(phone, sure, "62-phone-delete-account");
    await sure.getByLabel("Recovery key").fill(recovery);
    // Asked about each community out of its reach, also one that the laptop
    // joined since it was asked about the first.
    const joinsUnread = async (server: string) => {
      const list = (await keptAccount(laptop)).list as { server: string }[];
      await changeKept(laptop, { set: { list: [...list, { ...list[0], server }] } });
      await expect.poll(async () => JSON.stringify((await keptAccount(phone)).list), { timeout: 60_000 }).toContain(server);
    };
    await joinsUnread("one.invalid");
    await sure.getByRole("button", { name: "Delete account" }).click();
    await expect(sure.getByRole("alert")).toContainText("can't read one.invalid now", { timeout: 30_000 });
    await joinsUnread("two.invalid");
    await sure.getByRole("button", { name: "Delete anyway" }).click();
    await expect(sure.getByRole("alert")).toContainText("two.invalid", { timeout: 30_000 });
    await sure.getByRole("button", { name: "Delete anyway" }).click();
    const gone = phone.getByRole("dialog", { name: "Your account is deleted" });
    await expect(gone).toBeVisible({ timeout: 60_000 });
    await gone.getByRole("button", { name: "Done" }).click();
    await expect(phone.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    expect(sql("SELECT name FROM home_accounts")).toBe("quinn");
    for (const other of [laptop, tablet]) {
      await expect(other.getByRole("heading", { name: "This device was removed from your account." })).toBeVisible({ timeout: 60_000 });
    }
    // She left the community first, which its owner can't.
    await expect(members.getByText("Wren")).toHaveCount(0, { timeout: 30_000 });
    const quinns = (await keptAccount(owner)).recovery as string;
    await settingsOf(owner, "Account");
    await owner.getByRole("button", { name: "Delete account…" }).click();
    const asked = owner.getByRole("dialog", { name: "Delete your account?" });
    await asked.getByLabel("Recovery key").fill(quinns);
    await asked.getByRole("button", { name: "Delete account" }).click();
    await expect(asked.getByRole("alert")).toContainText("You own a community on this server.", { timeout: 30_000 });
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("people sign in with what they said they are called, and are told the name they got where theirs was taken", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: owner, origin, sql, end } = await oneHome(browser, 110, "nm");
  const contexts: BrowserContext[] = [];
  const at = async (address: string, phone = false) => {
    const { context, page } = await person(browser, true, phone);
    contexts.push(context);
    await page.goto(address);
    return page;
  };
  try {
    await owner.getByRole("button", { name: "Invite people" }).click();
    const invite = await owner.getByLabel("Community invite link").inputValue();
    await owner.getByRole("button", { name: "Close" }).click();
    /// Joins as `name`, whose line says `shown`, having done `before`.
    const codes: Record<string, string> = {};
    const joins = async (name: string, shown: string, before = async (_: Page) => {}) => {
      const page = await at(invite);
      await page.getByLabel("What should people call you?").fill(name);
      const own = page.getByLabel("You'll sign in as");
      await expect(own).toHaveValue(shown, { timeout: 30_000 });
      await expect(own).toHaveAttribute("autocomplete", "username");
      await page.getByLabel("Choose a password").fill("correct horse battery");
      await before(page);
      await page.getByRole("button", { name: "Join Quilting" }).click();
      await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
      codes[name] = await keptCode(page);
      return page;
    };
    const signIn = async (page: Page, name: string, password = "correct horse battery", code = codes[name]) => {
      await page.getByLabel("Your name here").fill(name);
      await page.getByRole("textbox", { name: "Password" }).fill(password);
      await signInCode(page, code);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
    };
    const signedIn = async (name: string) => {
      const page = await at(origin);
      await signIn(page, name);
      await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
      return page;
    };

    await joins("Zoë Marie O'Neil", "zoe.marie.o.neil");
    await signedIn("Zoë Marie O'Neil");
    // As an app up to 0.10.0 named José, beside someone who has the name now.
    const change = (to: string) => async (page: Page) => {
      await page.getByRole("button", { name: "Change the name you sign in with" }).click();
      await page.getByLabel("You'll sign in as").fill(to);
    };
    await joins("José", "jose", change("jos"));
    await joins("Someone", "someone", async (page) => {
      await change("Jose")(page);
      await page.getByLabel("Choose a password").fill("another horse altogether");
    });
    await (await signedIn("José")).context().close();
    expect(sql("SELECT string_agg(name, ' ' ORDER BY name) FROM home_accounts")).toBe("jos jose quinn zoe.marie.o.neil");

    // One chosen that is taken is chosen again; one that filled itself in gets a number.
    const page = await at(invite);
    await page.getByLabel("What should people call you?").fill("José");
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await change("jos")(page);
    await page.getByRole("button", { name: "Join Quilting" }).click();
    await expect(page.getByRole("alert")).toHaveText("Someone here already signs in as jos. Choose another name.", { timeout: 30_000 });
    await page.getByLabel("You'll sign in as").fill("");
    await page.getByLabel("Choose a password").click();
    await expect(page.getByLabel("You'll sign in as")).toHaveValue("jose");
    await page.getByRole("button", { name: "Join Quilting" }).click();
    const told = page.getByRole("region", { name: "The name you sign in with" });
    await expect(told).toContainText(/You sign in here as jose\d{4}, because someone already has the name “jose”\./, { timeout: 60_000 });
    await phones(page, told, "79-phone-name-taken");
    await page.reload();
    await told.getByRole("button", { name: "Got it" }).click();
    await expect(told).toHaveCount(0, { timeout: 30_000 });

    const wrong = await at(origin);
    await signIn(wrong, "José", "not the right horse");
    await expect(wrong.getByRole("alert")).toContainText("yours has a number at its end", { timeout: 60_000 });
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("someone who forgot their password gets on with the recovery key, a new role's name stays until the role is there, and a wrong clock only delays a join", async ({ browser }) => {
  test.setTimeout(240_000);
  /// Each empty channel's text a page showed, in the order it did.
  const says = async (context: BrowserContext) => {
    await cuttable(context);
    await context.addInitScript(() => {
      const said = ((window as unknown as { __said: string[] }).__said = [] as string[]);
      new MutationObserver(() => {
        const text = document.querySelector(".messages .empty")?.textContent;
        if (text && said.at(-1) !== text) said.push(text);
      }).observe(document, { subtree: true, childList: true, characterData: true });
    });
  };
  const { page, origin, signIn, end } = await oneHome(browser, 111, "fg", says);
  const contexts: BrowserContext[] = [];
  try {
    const recovery = (await keptAccount(page)).recovery as string;
    const second = await signIn();
    await expect(second.locator(".messages .empty")).toHaveText("This is the start of #general. Say hello!", { timeout: 60_000 });
    expect((await second.evaluate(() => (window as unknown as { __said: string[] }).__said)).filter((said) => said.includes("#Loading"))).toEqual([]);
    await second.context().close();

    // The role is made at a server that is out of reach first.
    await page.getByRole("button", { name: "Community settings" }).click();
    await page.getByRole("button", { name: "Roles", exact: true }).click();
    await page.getByRole("button", { name: "New role…" }).click();
    await page.getByLabel("New role name").fill("Helpers");
    type Gateway = { __gateway: { offline: boolean; skew: number; release: () => void } };
    const away = (on: boolean) =>
      gatewayOf(page).evaluate((on) => {
        const { __gateway } = self as unknown as Gateway;
        __gateway.offline = on;
        if (on) __gateway.release();
      }, on);
    await away(true);
    await expect(async () => {
      await page.getByRole("button", { name: "Create", exact: true }).click({ timeout: 1000 });
      await expect(page.getByRole("dialog").getByRole("alert")).toContainText("can't be reached right now", { timeout: 1000 });
    }).toPass({ timeout: 60_000 });
    await expect(page.getByLabel("New role name")).toHaveValue("Helpers");
    await away(false);
    await expect(async () => {
      await page.getByRole("button", { name: "Create", exact: true }).click({ timeout: 1000 });
      await expect(page.getByLabel("New role name")).toHaveCount(0, { timeout: 3000 });
    }).toPass({ timeout: 60_000 });
    await expect(page.getByRole("button", { name: "Helpers" })).toHaveAttribute("aria-current", "true");
    await page.getByRole("button", { name: "Close" }).click();

    // The password is forgotten, the recovery key isn't.
    await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Change password…" }).click();
    const dialog = page.getByRole("dialog", { name: "Change password" });
    await dialog.getByLabel("Current password").fill("not the right horse");
    await dialog.getByLabel("New password").fill("a horse quite new to it");
    await dialog.getByRole("button", { name: "Change", exact: true }).click();
    await expect(dialog.getByRole("alert")).toHaveText("That isn't your current password.", { timeout: 30_000 });
    await expect(dialog).toContainText("Forgot it? Set a new one with this device, which takes three days, or use your recovery key.");
    await phones(page, dialog, "80-phone-forgot-password");
    await screen(page, "80-forgot-password");
    await dialog.getByRole("button", { name: "Use your recovery key" }).click();
    await dialog.getByLabel("Recovery key").fill("not a key");
    await dialog.getByRole("button", { name: "Change", exact: true }).click();
    await expect(dialog.getByRole("alert")).toHaveText("That isn't your recovery key.", { timeout: 30_000 });
    await dialog.getByLabel("Recovery key").fill(recovery);
    await dialog.getByRole("button", { name: "Change", exact: true }).click();
    await expect(dialog).toHaveCount(0, { timeout: 30_000 });
    await closeSettings(page);
    const { context, page: other } = await person(browser);
    contexts.push(context);
    await other.goto(origin);
    await other.getByLabel("Your name here").fill("Quinn");
    await other.getByRole("textbox", { name: "Password" }).fill("a horse quite new to it");
    await signInCode(other, await keptCode(page));
    await other.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(other.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });

    // Someone whose clock is ten minutes ahead joins once it is set right.
    await page.getByRole("button", { name: "Invite people" }).click();
    const invite = await page.getByLabel("Community invite link").inputValue();
    const { context: late, page: early } = await person(browser);
    contexts.push(late);
    await cuttable(late);
    await early.goto(invite);
    const clock = (skew: number) =>
      gatewayOf(early).evaluate((skew) => {
        (self as unknown as Gateway).__gateway.skew = skew;
      }, skew);
    await early.getByLabel("What should people call you?").fill("Clocky");
    await clock(600_000);
    await early.getByLabel("Choose a password").fill("correct horse battery");
    await early.getByRole("button", { name: "Join Quilting" }).click();
    await expect(early.getByRole("alert")).toContainText("Your device's clock is more than 5 minutes off.", { timeout: 60_000 });
    const again = early.getByRole("button", { name: "Try again" });
    await expect(again).toBeVisible();
    await screen(early, "81-wrong-clock");
    await again.click();
    await expect(again).toBeVisible({ timeout: 30_000 });
    await clock(0);
    // By itself, with nothing pressed.
    await expect(early.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
    await expect(early.getByText("Your device's clock is")).toHaveCount(0);
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

const setupOf = (page: Page) => page.getByRole("region", { name: "Finish setting up" });

test("an owner makes someone an administrator once others have joined, and who joins with a passkey hears how to sign in in the apps", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, end } = await oneHome(browser, 115, "ad");
  const contexts: BrowserContext[] = [];
  try {
    await savesKey(page);
    const { context } = await joinsQuilting(browser, page, "Bea");
    contexts.push(context);
    const setup = setupOf(page);
    // What may come before it: a call, and what the browser keeps.
    await setup.getByRole("button", { name: "Test a call" }).click();
    const check = page.getByRole("dialog", { name: "Test a call" });
    await check.getByRole("button", { name: "Test a call" }).click();
    await check.getByRole("button", { name: /^(Done|Skip)$/ }).click({ timeout: 60_000 });
    await expect(async () => {
      if ((await setup.textContent({ timeout: 1000 }))?.includes("may delete")) await setup.getByRole("button", { name: "Hide" }).click({ timeout: 1000 });
      await expect(setup).toContainText("Give someone you trust the Administrator role", { timeout: 1000 });
    }).toPass({ timeout: 30_000 });
    await screen(page, "87-administrator");
    await setup.getByRole("button", { name: "Choose…" }).click();
    const choose = page.getByRole("dialog", { name: "Choose an administrator" });
    await choose.getByLabel("Member").selectOption({ index: 1 });
    await phones(page, choose, "88-phone-administrator");
    await choose.getByRole("button", { name: "Give role" }).click();
    await expect(choose).toHaveCount(0, { timeout: 30_000 });
    await expect(setup).toHaveCount(0);
    await page.reload();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /Bea/ }).click();
    await expect(page.getByRole("checkbox", { name: "Administrator" })).toBeChecked();
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("who becomes an administrator is who the owner pressed for, whatever the connection does, by one role above the others", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, sql, end } = await oneHome(browser, 126, "dr", cuttable);
  const contexts: BrowserContext[] = [];
  try {
    await savesKey(page);
    for (const name of ["Bea", "Cem"]) contexts.push((await joinsQuilting(browser, page, name)).context);
    const roles = page.locator(".role-list li");
    const settings = async () => {
      await page.getByRole("button", { name: "Community settings" }).click();
      await page.getByRole("button", { name: "Roles", exact: true }).click();
    };
    const close = () => page.getByRole("button", { name: "Close" }).click();
    await settings();
    await page.getByRole("button", { name: "New role…" }).click();
    await page.getByLabel("New role name").fill("Helpers");
    await page.getByRole("button", { name: "Create", exact: true }).click();
    await expect(roles).toHaveCount(2, { timeout: 30_000 });
    await close();
    const setup = setupOf(page);
    await setup.getByRole("button", { name: "Test a call" }).click();
    const check = page.getByRole("dialog", { name: "Test a call" });
    await check.getByRole("button", { name: "Test a call" }).click();
    await check.getByRole("button", { name: /^(Done|Skip)$/ }).click({ timeout: 60_000 });
    await expect(async () => {
      if ((await setup.textContent({ timeout: 1000 }))?.includes("may delete")) await setup.getByRole("button", { name: "Hide" }).click({ timeout: 1000 });
      await expect(setup).toContainText("Give someone you trust the Administrator role", { timeout: 1000 });
    }).toPass({ timeout: 30_000 });
    await setup.getByRole("button", { name: "Choose…" }).click();
    const choose = page.getByRole("dialog", { name: "Choose an administrator" });
    const member = choose.getByLabel("Member");
    const give = choose.getByRole("button", { name: "Give role" });
    const pick = async (name: string) => member.selectOption((await member.locator("option", { hasText: name }).getAttribute("value"))!);
    /// Presses with what is sent (mute) or answered (deaf) lost, and drops
    /// the connection then; back, it has caught up.
    const drops = async (how: "mute" | "deaf") => {
      const entries = () => Number(sql("SELECT count(*) FROM governance_log"));
      const before = entries();
      await gatewayOf(page).evaluate((how) => void ((globalThis as any).__gateway[how] = true), how);
      await give.click();
      if (how === "deaf") await expect.poll(entries).toBe(before + 1);
      else await expect(choose.getByRole("button", { name: "Saving…" })).toBeVisible();
      await gatewayOf(page).evaluate(() => {
        const g = (globalThis as any).__gateway;
        g.offline = true;
        g.mute = g.deaf = false;
        g.lag = 1000;
        g.release();
      });
      await expect(choose.getByText("The connection dropped before Bea was an administrator.")).toBeVisible({ timeout: 30_000 });
      await expect(give).toBeDisabled();
      await pick("Cem");
      await gatewayOf(page).evaluate(() => void ((globalThis as any).__gateway.offline = false));
      await expect(give).toBeEnabled({ timeout: 60_000 });
      // Not before the log said what became of it.
      expect(await choose.textContent()).toContain("They get the role “Administrator”, which is here already.");
      await gatewayOf(page).evaluate(() => void ((globalThis as any).__gateway.lag = 0));
      // Nothing more by itself.
      await page.waitForTimeout(1500);
      await expect(choose).toBeVisible();
    };
    /// The roles, highest first, and who has the first.
    const stands = async () => {
      await choose.getByRole("button", { name: "Cancel" }).click();
      await settings();
      const names = (await roles.allTextContents()).map((t) => t.trim());
      await close();
      const has: string[] = [];
      for (const name of ["Bea", "Cem"]) {
        await page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: new RegExp(name) }).click();
        if (await page.getByRole("checkbox", { name: "Administrator" }).isChecked().catch(() => false)) has.push(name);
        await page.getByRole("dialog", { name }).getByRole("button", { name: "Close" }).click();
      }
      return { names, has };
    };
    // The role never left; made once all the same, and nobody has it.
    await pick("Bea");
    await drops("mute");
    await expect(choose).toContainText("They get the role “Administrator”, which is here already. It moves above the other roles first.");
    await screen(page, "88-administrator-dropped");
    expect(await stands()).toEqual({ names: ["Helpers", "Administrator", "@everyone"], has: [] });

    // Its move was made, and the answer lost.
    await setup.getByRole("button", { name: "Choose…" }).click();
    await pick("Bea");
    await drops("deaf");
    expect(await stands()).toEqual({ names: ["Administrator", "Helpers", "@everyone"], has: [] });

    // The giving too: she has it, and nobody else, as asked.
    await setup.getByRole("button", { name: "Choose…" }).click();
    await pick("Bea");
    await gatewayOf(page).evaluate(() => void ((globalThis as any).__gateway.deaf = true));
    const before = Number(sql("SELECT count(*) FROM governance_log"));
    await give.click();
    await expect.poll(() => Number(sql("SELECT count(*) FROM governance_log"))).toBe(before + 1);
    await gatewayOf(page).evaluate(() => {
      const g = (globalThis as any).__gateway;
      g.deaf = false;
      g.release();
    });
    await expect(page.getByText("Bea is an administrator now.")).toBeVisible({ timeout: 60_000 });
    await expect(choose).toHaveCount(0);
    await expect(setup).toHaveCount(0);
    await settings();
    await expect(roles).toHaveText([/Administrator/, /Helpers/, /@everyone/]);
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

const DAYS = 24 * 3600 * 1000;

/// Opens the recovery key kept on `page`'s device by `password`, and gives
/// the key, or what it says instead.
async function keyBy(page: Page, password: string) {
  const dialog = page.getByRole("dialog", { name: "Save your recovery key" });
  if (!(await dialog.isVisible())) await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Save recovery key…" }).click({ timeout: 30_000 });
  await dialog.getByRole("textbox", { name: "Password" }).fill(password);
  await dialog.getByRole("button", { name: "Show key" }).click();
  const shown = dialog.locator("code.recovery-key");
  await expect(shown.or(dialog.getByRole("alert"))).toBeVisible({ timeout: 30_000 });
  const said = (await shown.or(dialog.getByRole("alert")).textContent())!;
  await dialog.getByRole("button", { name: "Later" }).click();
  if (await page.getByRole("dialog", { name: "Settings", exact: true }).isVisible()) await closeSettings(page);
  return said;
}

/// Changes the password on `page`, and gives what the dialog says where that
/// fails.
async function changesPassword(page: Page, current: string, next: string) {
  await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Change password…" }).click();
  const dialog = page.getByRole("dialog", { name: "Change password" });
  await dialog.getByLabel("Current password").fill(current);
  await dialog.getByLabel("New password").fill(next);
  await dialog.getByRole("button", { name: "Change", exact: true }).click();
  await expect(dialog.getByRole("alert").or(page.getByText("Your password was changed."))).toBeVisible({ timeout: 30_000 });
}

/// What `page`'s browser keeps of copies of the recovery key, as it lies
/// there, or null.
const keptCopies = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<string | null>((done, fail) => {
        const opening = indexedDB.open("moose");
        opening.onerror = () => fail(opening.error);
        opening.onsuccess = () => {
          const asked = opening.result.transaction("kv").objectStore("kv").get("recovery-copy");
          asked.onerror = () => fail(asked.error);
          asked.onsuccess = () => {
            const text = (value: unknown) => (value instanceof ArrayBuffer || ArrayBuffer.isView(value) ? new TextDecoder("latin1").decode(value as ArrayBuffer) : value);
            opening.result.close();
            done(asked.result ? JSON.stringify(asked.result, (_, value) => text(value)) : null);
          };
        };
      }),
  );

/// The copies `page`'s browser keeps, opened by a device's seed, or null;
/// put back as `older` ms older, where that is given.
const copiesBy = (page: Page, seed: string, older = 0) =>
  page.evaluate(async ([seed, older]) => {
    const db = await new Promise<IDBDatabase>((done, fail) => {
      const opening = indexedDB.open("moose");
      opening.onsuccess = () => done(opening.result);
      opening.onerror = () => fail(opening.error);
    });
    const kept = await new Promise<{ iv: Uint8Array<ArrayBuffer>; sealed: ArrayBuffer }>((done) => {
      const asked = db.transaction("kv").objectStore("kv").get("recovery-copy");
      asked.onsuccess = () => done(asked.result);
    });
    const text = new TextEncoder();
    const base = await crypto.subtle.importKey("raw", text.encode(seed), "HKDF", false, ["deriveKey"]);
    const how = { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(0), info: text.encode("moose.v1 recovery-copy") };
    const key = await crypto.subtle.deriveKey(how, base, { name: "AES-GCM", length: 256 }, false, ["decrypt", "encrypt"]);
    const copies = await crypto.subtle.decrypt({ name: "AES-GCM", iv: kept.iv }, key, kept.sealed).then(
      (data) => JSON.parse(new TextDecoder().decode(data)) as { at: number }[],
      () => null,
    );
    if (copies && older) {
      const aged = text.encode(JSON.stringify(copies.map((c) => ({ ...c, at: c.at - older }))));
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const sealed = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, aged);
      await new Promise<void>((done) => {
        const tx = db.transaction("kv", "readwrite");
        tx.objectStore("kv").put({ iv, sealed }, "recovery-copy");
        tx.oncomplete = () => done();
      });
    }
    db.close();
    return copies;
  }, [seed, older] as const);

test("a recovery key is asked for after the first message, ever more seldom but never for the last time, until its end was typed", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, end } = await oneHome(browser, 135, "ak");
  const contexts: BrowserContext[] = [];
  try {
    const { context, page: rey } = await person(browser);
    contexts.push(context);
    await rey.goto(await inviteFrom(page));
    await rey.getByLabel("What should people call you?").fill("Rey");
    await rey.getByLabel("Choose a password").fill("a ninth horse battery");
    await rey.getByRole("button", { name: "Join Quilting" }).click();
    await expect(box(rey)).toBeVisible({ timeout: 60_000 });
    const asks = keyNotice(rey);
    await rey.reload();
    await expect(box(rey)).toBeVisible({ timeout: 30_000 });
    await rey.waitForTimeout(1500);
    await expect(asks).toHaveCount(0);
    await send(rey, "a first patch");
    await expect(asks).toBeVisible({ timeout: 30_000 });
    await screen(rey, "81-key-asked");
    await phones(rey, asks, "81-phone-key-asked");
    await rey.setViewportSize({ width: 1280, height: 720 });

    // Days pass on this device: what was put off comes back.
    const passes = async (days: number) => {
      await rey.evaluate((ms) => {
        const put = JSON.parse(localStorage.getItem("moose.notices") ?? "{}");
        for (const id in put) put[id].until -= ms;
        localStorage.setItem("moose.notices", JSON.stringify(put));
      }, days * DAYS);
      const account = await keptAccount(rey);
      await changeKept(rey, { set: { recoveryMadeAt: (account.recoveryMadeAt as number) - days * DAYS } });
      await expect(rey.getByRole("heading", { name: "Quilting", exact: true })).toBeVisible({ timeout: 30_000 });
    };
    await asks.getByRole("button", { name: "Later" }).click();
    await expect(asks).toHaveCount(0);
    await passes(6);
    await rey.waitForTimeout(1000);
    await expect(asks).toHaveCount(0);
    await passes(2);
    await expect(asks).toBeVisible();
    await asks.getByRole("button", { name: "Later" }).click();
    await passes(8);
    await rey.waitForTimeout(1000);
    await expect(asks).toHaveCount(0);
    // Two months in, only the copy is left that the password opens.
    await passes(44);
    expect((await keptAccount(rey)).recovery).toBeNull();
    await expect(asks).toBeVisible();

    await asks.getByRole("button", { name: "Show key" }).click();
    const shown = rey.getByRole("dialog", { name: "Save your recovery key" });
    await shown.getByRole("textbox", { name: "Password" }).fill("a ninth horse battery");
    await shown.getByRole("button", { name: "Show key" }).click();
    const key = (await shown.locator("code.recovery-key").textContent({ timeout: 30_000 }))!;
    await expect(shown).toContainText("Nobody will ever ask you for it");
    await screen(rey, "81-key-shown");
    await phones(rey, shown, "81-phone-key-shown");
    await rey.setViewportSize({ width: 1280, height: 720 });
    const file = rey.waitForEvent("download");
    await shown.getByRole("button", { name: "Save as a file" }).click();
    expect(readFileSync((await (await file).path())!, "utf8")).toContain(key);
    // Only the key is on the paper, and it leaves no trace behind.
    await rey.evaluate(() => {
      window.print = () => ((globalThis as any).__printed = document.querySelector(".print-sheet")?.textContent);
    });
    await shown.getByRole("button", { name: "Print" }).click();
    await expect.poll(() => rey.evaluate(() => (globalThis as any).__printed)).toContain(key);
    await rey.evaluate(() => window.dispatchEvent(new Event("afterprint")));
    await expect(rey.locator(".print-sheet")).toHaveCount(0);

    await shown.getByRole("button", { name: "I've saved it" }).click();
    const last = shown.getByLabel("Last group of your key");
    await last.fill("zzzz");
    await shown.getByRole("button", { name: "Done" }).click();
    await expect(shown.getByRole("alert")).toContainText("The key doesn't end like that.");
    await screen(rey, "81-key-typed");
    await expect(shown.locator("code.recovery-key")).toHaveCount(0);
    await last.fill(key.slice(key.lastIndexOf("-")).toLowerCase());
    await shown.getByRole("button", { name: "Done" }).click();
    await expect(shown).toHaveCount(0, { timeout: 30_000 });
    await expect(asks).toHaveCount(0);
    await expect.poll(() => keptCopies(rey)).toBeNull();
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("a recovery key nobody saved is asked about in its last days, and then only the password opens a copy of it, through every change of the password", async ({ browser }) => {
  test.setTimeout(300_000);
  const { page, signIn, end } = await oneHome(browser, 112, "rc");
  const first = "correct horse battery";
  try {
    const key = (await keptAccount(page)).recovery as string;
    const setup = keyNotice(page);
    await send(page, "the first stitch");
    await expect(setup).toContainText("it gets you back in if you lose your password and your devices", { timeout: 30_000 });
    await expect.poll(() => keptCopies(page)).not.toBeNull();
    // As it lies there it says nothing of what it is.
    expect(await keptCopies(page)).not.toMatch(/wrap|recovery|password/);
    await setup.getByRole("button", { name: "Later" }).click();
    await expect(setup).toHaveCount(0);

    // Its last days, whatever "Later" said.
    await changeKept(page, { set: { recoveryMadeAt: Date.now() - 25 * DAYS } });
    await expect(setup).toContainText("This device keeps it only until", { timeout: 30_000 });
    await screen(page, "82-last-days");
    await page.setViewportSize({ width: 390, height: 844 });
    await phones(page, setup, "82-phone-last-days");
    await setup.getByRole("button", { name: "Show key" }).click();
    const shown = page.getByRole("dialog", { name: "Save your recovery key" });
    await expect(shown.locator("code.recovery-key")).toHaveText(key);
    await expect(shown).toContainText("quinn@rc.localhost");
    await expect(shown).toContainText("A copy stays that only your password or passkey opens");
    await phones(page, shown, "83-phone-recovery-key");
    await screen(page, "83-recovery-key");
    await shown.getByRole("button", { name: "Later" }).click();
    await setup.getByRole("button", { name: "Later" }).click();
    await expect(setup).toHaveCount(0);

    // Gone, but for the copy. An owner is still asked.
    await changeKept(page, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    expect((await keptAccount(page)).recovery).toBeNull();
    expect(await keyBy(page, "not the right horse")).toBe("That isn't your account password.");
    expect(await keyBy(page, first)).toBe(key);
    await (await settingsOf(page, "Account")).getByRole("button", { name: "Sign out of this device…" }).click();
    const leaving = page.getByRole("dialog", { name: "Sign out of this device?" });
    await expect(leaving).toContainText("You haven't saved your recovery key");
    await expect(leaving).toContainText("quinn@rc.localhost");
    await phones(page, leaving, "84-phone-sign-out");
    await leaving.getByRole("button", { name: "Cancel" }).click();
    await screen(page, "84-settings-copy");
    // Where the key is asked for, it says that this device has it.
    for (const [section, button, title] of [
      ["Account", "Delete account…", "Delete your account?"],
      ["Privacy and security", "Change keys…", "Change keys"],
    ]) {
      await page.getByRole("navigation", { name: "Settings" }).getByRole("button", { name: section }).click();
      await page.getByRole("button", { name: button }).click();
      const asks = page.getByRole("dialog", { name: title });
      await expect(asks).toContainText("This device still has it: “Save…” under Settings › Privacy and security shows it.");
      await asks.getByRole("button", { name: "Cancel" }).click();
    }
    await closeSettings(page);

    // With the device locked, its files don't open the copy, whatever
    // password someone has: what it is sealed under lies behind the lock.
    const { deviceSeed } = JSON.parse((await keptAccount(page)).identity as string) as { deviceSeed: string };
    const devices = await settingsOf(page, "Devices");
    await devices.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await devices.getByLabel("PIN or password").fill("482913");
    await devices.getByLabel("Again").fill("482913");
    await devices.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(devices.getByText(/^This device is locked with a PIN/)).toBeVisible({ timeout: 30_000 });
    await page.reload();
    await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    expect((await storeShape(page)).cryptoKeys).toEqual([]);
    expect(await copiesBy(page, deviceSeed)).toHaveLength(1);
    expect(await copiesBy(page, "another seed")).toBeNull();
    await page.getByLabel("Your PIN").fill("482913");
    await page.getByRole("button", { name: "Unlock" }).click();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    expect(await keyBy(page, first)).toBe(key);
    await (await settingsOf(page, "Devices")).getByRole("button", { name: "Turn off the lock…" }).click();
    await devices.getByLabel("Current PIN or password").fill("482913");
    await devices.getByRole("button", { name: "Turn off", exact: true }).click();
    await expect(devices.getByRole("button", { name: "Lock with a PIN or password…" })).toBeVisible({ timeout: 30_000 });
    await closeSettings(page);
    expect(await keyBy(page, first)).toBe(key);

    // The app ends before the home took a new password, and after.
    const finish = (url: URL) => url.pathname === "/v1/account/password/change/finish";
    await page.context().route(finish, (route) => route.abort(), { times: 1 });
    await changesPassword(page, first, "a second horse battery");
    await page.reload();
    expect(await keyBy(page, first)).toBe(key);
    await page.context().route(
      finish,
      async (route) => {
        const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
        expect(response.status()).toBe(204);
        await route.abort();
      },
      { times: 1 },
    );
    await changesPassword(page, first, "a third horse battery");
    await page.reload();
    expect(await keyBy(page, first)).toBe("That isn't your account password.");
    expect(await keyBy(page, "a third horse battery")).toBe(key);
    await changesPassword(page, "a third horse battery", first);
    await page.reload();
    expect(await keyBy(page, first)).toBe(key);

    // Changed on another device, the copy opens no more, and says so.
    const other = await signIn(await keptCode(page));
    await expect((await settingsOf(other, "Recovery")).getByText("This device doesn't know whether you saved it.")).toBeVisible({ timeout: 30_000 });
    await closeSettings(other);
    await changesPassword(other, first, "a horse from elsewhere");
    await page.reload();
    // Behind what is more urgent.
    for (const [name, answer] of [
      ["Your password was changed", "It was me"],
      ["New sign-in", "Yes"],
    ]) {
      await page.getByRole("region", { name }).getByRole("button", { name: answer }).click({ timeout: 30_000 });
    }
    await expect(keyNotice(page)).toContainText("This device can't show your recovery key any more.", { timeout: 30_000 });
    const account = await settingsOf(page, "Recovery");
    await expect(account.getByText("The copy on this device can't be opened any more")).toBeVisible({ timeout: 30_000 });
    await screen(page, "85-copy-shut");
    // Whoever lost the key hears that it takes the key to make a new one.
    await expect(account.getByText("If you lost it, nobody can give you a new one.")).toBeVisible();
    await account.getByRole("button", { name: "Replace recovery key…" }).click();
    const replace = page.getByRole("dialog", { name: "New recovery key" });
    await expect(replace).toContainText("only a new account has a recovery key again");
    await screen(page, "85-key-lost");
    await page.setViewportSize({ width: 390, height: 844 });
    await screen(page, "85-phone-key-lost");
    await replace.getByRole("button", { name: "Cancel" }).click();
    await screen(page, "85-phone-copy-shut");
    await page.setViewportSize({ width: 1280, height: 800 });
    await expect(account.getByText("Nobody can make you another. Keep your passkey, or your password and account code, safe, and stay signed in on a second device.")).toBeVisible();
    // The key typed says that its owner has it.
    await account.getByRole("button", { name: "Check recovery key…" }).click();
    const check = page.getByRole("dialog", { name: "Check your recovery key" });
    await expect(check).toContainText("nobody can make you another");
    await check.getByLabel("Recovery key").fill(key);
    await check.getByRole("button", { name: "Check", exact: true }).click();
    await check.getByRole("button", { name: "Done" }).click({ timeout: 30_000 });
    await expect(account.getByText("can't be opened any more")).toHaveCount(0);
    await expect.poll(() => keptCopies(page)).toBeNull();
  } finally {
    await end();
  }
});

test("someone whose app kept no copy of their recovery key is asked for one in its last days, and it goes on with an account made again", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, sql, end } = await oneHome(browser, 118, "ra");
  const first = "correct horse battery";
  const contexts: BrowserContext[] = [];
  try {
    const { context, page: bea } = await person(browser);
    contexts.push(context);
    await page.getByRole("button", { name: "Invite people" }).click();
    const invite = await page.getByLabel("Community invite link").inputValue();
    await page.getByRole("button", { name: "Close" }).click();
    await bea.goto(invite);
    await bea.getByLabel("What should people call you?").fill("Bea");
    await bea.getByLabel("Choose a password").fill(first);
    await bea.getByRole("button", { name: "Join Quilting" }).click();
    await expect(bea.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => keptCopies(bea)).not.toBeNull();
    let beasKey = "";
    await expect(async () => {
      beasKey = (await keptAccount(bea)).recovery as string;
    }).toPass({ timeout: 30_000 });
    // As 0.10.0 leaves it: no copy.
    await bea.evaluate(
      () =>
        new Promise<void>((done) => {
          const opening = indexedDB.open("moose");
          opening.onsuccess = () => {
            const tx = opening.result.transaction("kv", "readwrite");
            tx.objectStore("kv").delete("recovery-copy");
            tx.oncomplete = () => done(opening.result.close());
          };
        }),
    );
    await changeKept(bea, { set: { recoveryMadeAt: Date.now() - 25 * DAYS } });
    await keyNotice(bea).getByRole("button", { name: "Show key" }).click({ timeout: 30_000 });
    const beas = bea.getByRole("dialog", { name: "Save your recovery key" });
    await screen(bea, "86-keep-a-copy");
    await beas.getByRole("button", { name: "Keep a copy after that…" }).click();
    await beas.getByRole("textbox", { name: "Password" }).fill(first);
    await beas.getByRole("button", { name: "Keep a copy" }).click();
    await expect(beas).toContainText("A copy stays that only your password", { timeout: 30_000 });
    await beas.getByRole("button", { name: "Later" }).click();

    // The server loses the account, which is made again.
    const makesAgain = async (password: string) => {
      sql("DELETE FROM home_accounts WHERE name = 'bea'");
      await bea.reload();
      await bea.getByRole("button", { name: "Make it again…" }).click({ timeout: 30_000 });
      await bea.getByRole("dialog").getByLabel("Choose a password").fill(password);
      await bea.getByRole("button", { name: "Make account" }).click();
      await dialogGone(bea);
      await expect(bea.getByRole("region", { name: "You're signed out" })).toHaveCount(0, { timeout: 30_000 });
    };
    await makesAgain("a kettle starts anew");
    await changeKept(bea, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
    await expect(bea.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    expect(await keyBy(bea, "a kettle starts anew")).toBe(beasKey);
    // Made again once the key is gone: the copy was of the password before.
    await makesAgain("a kettle starts once more");
    await expect((await settingsOf(bea, "Recovery")).getByText("The copy on this device can't be opened any more")).toBeVisible({ timeout: 30_000 });
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("a password changes on a full disk too, or while another tab holds the copy of the recovery key, which is then shown for saving", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, end } = await oneHome(browser, 124, "fd", cuttable);
  const words = ["correct horse battery", "a second horse battery", "a third horse battery", "a fourth horse battery"];
  const shown = page.getByRole("dialog", { name: "Save your recovery key" });
  const shut = page.getByText("The copy on this device can't be opened any more");
  const full = (on: boolean) => failWrites(page, "QuotaExceededError", on ? 1e9 : 0, "kv");
  /// Keeps a copy of the key from the dialog that shows it.
  const keeps = async (password: string) => {
    await shown.getByRole("button", { name: "Keep a copy after that…" }).click();
    await shown.getByRole("textbox", { name: "Password" }).fill(password);
    await shown.getByRole("button", { name: "Keep a copy" }).click();
  };
  try {
    const key = (await keptAccount(page)).recovery as string;
    await expect.poll(() => keptCopies(page)).not.toBeNull();
    const old = await keptCopies(page);
    await changeKept(page, { set: { recoveryMadeAt: Date.now() - 25 * DAYS } });
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });

    // While the key itself is here, only the copy after it is missing.
    await full(true);
    await changesPassword(page, words[0], words[1]);
    await expect(page.getByText("Your password was changed.")).toBeVisible();
    await expect(shown).toHaveCount(0);
    await page.getByRole("button", { name: "Save recovery key…" }).click();
    await keeps(words[1]);
    await expect(shown.getByRole("alert")).toHaveText("The copy couldn't be kept on this device. Save the key somewhere else.", { timeout: 30_000 });
    expect(await keptCopies(page)).toBe(old);
    await full(false);
    await shown.getByRole("button", { name: "Keep a copy" }).click();
    await expect(shown).toContainText("A copy stays that only your password", { timeout: 30_000 });
    await shown.getByRole("button", { name: "Later" }).click();
    await closeSettings(page);

    // Once only the copy is left, a tab that holds it keeps nobody waiting,
    // and the key shows a last time.
    await changeKept(page, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    expect(await keyBy(page, words[1])).toBe(key);
    await holdsCopies(page);
    await changesPassword(page, words[1], words[2]);
    await expect(page.getByText("Your password was changed.")).toBeVisible();
    await expect(shown.locator("code.recovery-key")).toHaveText(key);
    await expect(shown).toContainText("couldn't keep a copy of your recovery key");
    await screen(page, "85-last-sight");
    await page.setViewportSize({ width: 390, height: 844 });
    await screen(page, "85-phone-last-sight");
    await page.setViewportSize({ width: 1280, height: 720 });
    await shown.locator(".actions").getByRole("button", { name: "Close" }).click();
    await expect(shut).toBeVisible();
    await letGo(page);

    // Still so, and the home has the new password alone.
    await page.reload();
    const account = await settingsOf(page, "Recovery");
    await expect(shut).toBeVisible({ timeout: 30_000 });
    await expect(account.getByRole("button", { name: "Save recovery key…" })).toHaveCount(0);
    await closeSettings(page);
    await changesPassword(page, words[1], words[3]);
    await expect(page.getByRole("dialog", { name: "Change password" }).getByRole("alert")).toHaveText("That isn't your current password.");
    await page.reload();
    await changesPassword(page, words[2], words[3]);
    await expect(page.getByText("Your password was changed.")).toBeVisible();
    // It had nothing to lose, so nothing shows.
    await expect(shown).toHaveCount(0);
  } finally {
    await end();
  }
});

/// Has the home take what is sent to `path`, and its answer be lost. Gives
/// what ends that.
async function losesAnswer(page: Page, path: string) {
  const asked = (url: URL) => url.pathname === path;
  await page.context().route(asked, async (route) => {
    const taken = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
    expect(taken.ok()).toBe(true);
    await route.abort();
  });
  return () => page.context().unroute(asked);
}

test("a recovery key's copy ends on a full disk with a word and the key, and saved there it stays saved", async ({ browser }) => {
  test.setTimeout(120_000);
  const { page, end } = await oneHome(browser, 125, "fe", cuttable);
  try {
    const key = (await keptAccount(page)).recovery as string;
    await expect.poll(() => keptCopies(page)).not.toBeNull();
    const before = await keptCopies(page);
    await changeKept(page, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await failWrites(page, "QuotaExceededError", 1e9, "kv");
    // The home took it, and its answer is lost.
    await losesAnswer(page, "/v1/account/password/change/finish");
    await changesPassword(page, "correct horse battery", "a second horse battery");
    const shown = page.getByRole("dialog", { name: "Save your recovery key" });
    await expect(shown.locator("code.recovery-key")).toHaveText(key);
    expect(await keptCopies(page)).toBe(before);
    await failWrites(page, "QuotaExceededError", 0, "kv");
    // What is left of it goes at the next start where another tab holds it.
    await holdsCopies(page);
    await savesKey(page);
    await expect(shown).toHaveCount(0, { timeout: 30_000 });
    await letGo(page);
    expect(await keptCopies(page)).toBe(before);
    await page.reload();
    await expect((await settingsOf(page, "Recovery")).getByRole("button", { name: "Check recovery key…" })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByText("Never saved")).toHaveCount(0);
    await expect.poll(() => keptCopies(page)).toBeNull();
  } finally {
    await end();
  }
});

/// Holds the lock on the copies of the recovery key, as another tab may,
/// until `letGo`.
const holdsCopies = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((held) => {
        void navigator.locks.request("moose-recovery-copy", () => new Promise<void>((done) => (held(), ((globalThis as any).__letGo = done))));
      }),
  );

test("changed keys take the copy of a recovery key nobody saved along, or show it, and pasting it doesn't count as having it", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, end } = await oneHome(browser, 129, "kc");
  const account = page.getByRole("dialog", { name: "Settings", exact: true });
  const shown = page.getByRole("dialog", { name: "Save your recovery key" });
  const change = page.getByRole("dialog", { name: "Change keys" });
  const changes = async (key: string, password: string) => {
    await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    await expect(change).toContainText("This device still has it");
    await change.getByLabel("Recovery key").fill(key);
    await change.getByLabel("New password").fill(password);
    await change.getByRole("button", { name: "Change keys" }).click();
  };
  try {
    const key = (await keptAccount(page)).recovery as string;
    await expect.poll(() => keptCopies(page)).not.toBeNull();
    await changeKept(page, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    expect(await keyBy(page, "correct horse battery")).toBe(key);
    await changes(key, "a second horse battery");
    await expect(change).toHaveCount(0, { timeout: 60_000 });
    await expect(shown).toHaveCount(0);
    await expect(account.getByText("You typed it here, but haven't said that you saved it. This device has a copy")).toBeVisible({ timeout: 30_000 });
    await account.getByRole("button", { name: "Sign out of this device…" }).click();
    const leaving = page.getByRole("dialog", { name: "Sign out of this device?" });
    await expect(leaving).toContainText("You haven't saved your recovery key");
    await leaving.getByRole("button", { name: "Cancel" }).click();
    await closeSettings(page);

    // The copy shows at the start though the home doesn't answer, and the
    // new password opens it.
    let answer = () => {};
    const silent = new Promise<void>((done) => (answer = done));
    const asked = (url: URL) => url.pathname.startsWith("/.well-known/moose/rotation/");
    await page.context().route(asked, async (route) => {
      await silent;
      await route.fallback().catch(() => undefined);
    });
    await page.reload();
    await settingsOf(page, "Recovery");
    await expect(account.getByText("This device has a copy")).toBeVisible({ timeout: 8_000 });
    answer();
    await page.context().unroute(asked);
    await page.reload();
    expect(await keyBy(page, "a second horse battery")).toBe(key);

    // Another tab holds the copies, and the answer is lost: it shows once
    // more, and nobody waits long.
    await holdsCopies(page);
    await losesAnswer(page, "/v1/account/rotate/finish");
    await changes(key, "a third horse battery");
    await expect(shown.locator("code.recovery-key")).toHaveText(key, { timeout: 30_000 });
    await expect(shown).toContainText("Your keys were changed, but this device couldn't keep a copy of your recovery key.");
    await screen(page, "85-last-sight-keys");
    await page.setViewportSize({ width: 390, height: 844 });
    await screen(page, "85-phone-last-sight-keys");
    await page.setViewportSize({ width: 1280, height: 720 });
    await shown.locator(".actions").getByRole("button", { name: "Close" }).click();
    await expect(account.getByText("This device doesn't know whether you saved it.")).toBeVisible();

    // Typed now, it can't come from here: they have it, whatever still lies
    // behind the lock.
    await account.getByRole("button", { name: "Check recovery key…" }).click();
    const check = page.getByRole("dialog", { name: "Check your recovery key" });
    await check.getByLabel("Recovery key").fill(key);
    await check.getByRole("button", { name: "Check", exact: true }).click();
    await expect(check).toContainText("right", { timeout: 30_000 });
    await page.keyboard.press("Escape");
    await expect(account.getByText(/Never saved|doesn't know whether/)).toHaveCount(0);
    await letGo(page);
    await page.reload();
    await settingsOf(page, "Recovery");
    await expect(account.getByRole("button", { name: "Check recovery key…" })).toBeVisible({ timeout: 30_000 });
    await expect(account.getByText(/Never saved|doesn't know whether/)).toHaveCount(0);
    await expect.poll(() => keptCopies(page)).toBeNull();
  } finally {
    await end();
  }
});

/// Changes the keys on `page`, whose connection fails once its home took
/// them. The dialog stays open.
async function keysCutOff(page: Page, key: string, password: string) {
  const change = page.getByRole("dialog", { name: "Change keys" });
  const there = await losesAnswer(page, "/v1/account/rotate/finish");
  const asked = (url: URL) => url.pathname.startsWith("/.well-known/moose/rotation/");
  await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
  await change.getByLabel("Recovery key").fill(key);
  await change.getByLabel("New password").fill(password);
  await page.context().route(asked, (route) => route.abort());
  // Not before the last change has reached the community.
  await expect(async () => {
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(change.getByRole("alert")).toContainText("doesn't know yet whether it took your new keys", { timeout: 10_000 });
  }).toPass({ timeout: 60_000 });
  await page.context().unroute(asked);
  await there();
  return change;
}

/// A device whose recovery key nobody saved, 31 days on: only the copy is left.
async function copyAlone(page: Page): Promise<string> {
  const key = (await keptAccount(page)).recovery as string;
  await expect.poll(() => keptCopies(page)).not.toBeNull();
  await changeKept(page, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
  await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
  return key;
}

test("a recovery key's copy outlives changed keys whose answer is lost and can't be asked for either", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, end } = await oneHome(browser, 130, "kd");
  try {
    const key = await copyAlone(page);
    // Pressed again.
    const change = await keysCutOff(page, key, "a second horse battery");
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(change).toHaveCount(0, { timeout: 60_000 });
    await expect(page.getByRole("dialog", { name: "Save your recovery key" })).toHaveCount(0);
    await closeSettings(page);
    expect(await keyBy(page, "a second horse battery")).toBe(key);

    // The app started again.
    await keysCutOff(page, key, "a third horse battery");
    await page.reload();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    expect(await keyBy(page, "a third horse battery")).toBe(key);
  } finally {
    await end();
  }
});

test("a recovery key whose copy couldn't be kept as the keys changed shows once more, or a card says that it's gone", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, origin, end } = await oneHome(browser, 132, "kf");
  const shown = page.getByRole("dialog", { name: "Save your recovery key" });
  const card = keyNotice(page).getByText("This device can't show your recovery key any more.");
  const started = () => expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
  try {
    const key = await copyAlone(page);
    // Pressed again while another tab holds the copies.
    const change = await keysCutOff(page, key, "a second horse battery");
    await holdsCopies(page);
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(shown.locator("code.recovery-key")).toHaveText(key, { timeout: 60_000 });
    await shown.locator(".actions").getByRole("button", { name: "Close" }).click();
    await letGo(page);
    await page.reload();
    await started();
    await page.waitForTimeout(2000);
    await expect(card).toHaveCount(0);

    // At a start nobody is there to be shown it: a card says so until it is
    // read. The device has the key again for that.
    await changeKept(page, { set: { recovery: key, recoveryMadeAt: Date.now() }, drop: ["copyEnded", "recoverySaid"] });
    await started();
    await changesPassword(page, "a second horse battery", "a third horse battery");
    await copyAlone(page);
    await keysCutOff(page, key, "a fourth horse battery");
    const tab = await page.context().newPage();
    await tab.route("**/held", (route) => route.fulfill({ contentType: "text/html", body: "" }));
    await tab.goto(`${origin}/held`);
    await holdsCopies(tab);
    await page.reload();
    await expect(card).toBeVisible({ timeout: 30_000 });
    // Past the app's wait for the copies: free sooner, it keeps one after all.
    await page.waitForTimeout(4000);
    await tab.close();
    await page.reload();
    await expect(card).toBeVisible({ timeout: 30_000 });
    await screen(page, "90-copy-ended");
    await page.setViewportSize({ width: 390, height: 844 });
    await screen(page, "90-phone-copy-ended");
    await page.setViewportSize({ width: 1280, height: 720 });
    await keyNotice(page).getByRole("button", { name: "OK" }).click();
    await expect(card).toHaveCount(0);
    await page.reload();
    await started();
    await page.waitForTimeout(2000);
    await expect(card).toHaveCount(0);
  } finally {
    await end();
  }
});

test("a new password leaves alone the copy of the recovery key that a passkey opens", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, end } = await oneHome(browser, 127, "bw");
  try {
    const key = (await keptAccount(page)).recovery as string;
    // The account has both from here on.
    await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    const change = page.getByRole("dialog", { name: "Change keys" });
    await change.getByLabel("Recovery key").fill(key);
    await change.getByLabel("New password").fill("staple horse battery");
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(change).toHaveCount(0, { timeout: 60_000 });
    await page.getByRole("button", { name: "Sign out of this device…" }).click();
    await page.getByRole("dialog", { name: "Sign out of this device?" }).getByRole("button", { name: /^Sign out/ }).click();
    await expect(page.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    const byPasskey = page.getByRole("button", { name: "Sign in with your passkey" });
    const instead = page.getByRole("button", { name: "Sign in with a passkey instead" });
    await expect(byPasskey.or(instead)).toBeVisible();
    if (await instead.isVisible()) await instead.click();
    else await byPasskey.click();
    if (await byPasskey.isVisible()) await byPasskey.click();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
    // A new key, right after the passkey was given, has a copy it opens.
    await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Replace recovery key…" }).click();
    const replace = page.getByRole("dialog", { name: "New recovery key" });
    await replace.getByLabel("Your current recovery key").fill(key);
    await replace.getByRole("button", { name: "Make a new key" }).click();
    const shown = page.getByRole("dialog", { name: "Save your recovery key" });
    await expect(shown).toContainText("A copy stays that only your password or passkey opens", { timeout: 30_000 });
    const fresh = (await shown.locator("code.recovery-key").textContent())!;
    await shown.getByRole("button", { name: "Later" }).click();
    await closeSettings(page);
    await changeKept(page, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });

    await changesPassword(page, "staple horse battery", "a second horse battery");
    await expect(page.getByText("Your password was changed.")).toBeVisible();
    const account = page.getByRole("dialog", { name: "Settings", exact: true });
    await expect(account.getByRole("button", { name: "Save recovery key…" })).toBeVisible();
    await expect(account.getByText("can't be opened any more")).toHaveCount(0);
    await account.getByRole("button", { name: "Sign out of this device…" }).click();
    const leaving = page.getByRole("dialog", { name: "Sign out of this device?" });
    await expect(leaving).toContainText("You haven't saved your recovery key");
    await leaving.getByRole("button", { name: "Cancel" }).click();
    await account.getByRole("button", { name: "Save recovery key…" }).click();
    await shown.getByRole("button", { name: "Show key" }).click();
    await expect(shown.locator("code.recovery-key")).toHaveText(fresh, { timeout: 30_000 });
  } finally {
    await end();
  }
});

test("a recovery key that was saved or typed is never called one that wasn't", async ({ browser }) => {
  test.setTimeout(180_000);
  const dropsCopy = (page: Page) =>
    page.evaluate(
      () =>
        new Promise<void>((done) => {
          const opening = indexedDB.open("moose");
          opening.onsuccess = () => {
            const tx = opening.result.transaction("kv", "readwrite");
            tx.objectStore("kv").delete("recovery-copy");
            tx.oncomplete = () => done(opening.result.close());
          };
        }),
    );
  const { page, origin, end } = await oneHome(browser, 128, "sv");
  try {
    const key = (await keptAccount(page)).recovery as string;
    await expect.poll(() => keptCopies(page)).not.toBeNull();
    // Typed while the key is still here: it stays typed as the key goes.
    await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Change password…" }).click();
    const dialog = page.getByRole("dialog", { name: "Change password" });
    await dialog.getByRole("button", { name: "Use your recovery key" }).click();
    await dialog.getByLabel("Recovery key").fill(key);
    await dialog.getByLabel("New password").fill("a second horse battery");
    await dialog.getByRole("button", { name: "Change", exact: true }).click();
    await expect(page.getByText("Your password was changed.")).toBeVisible({ timeout: 30_000 });
    await expect(page.getByText("You typed it here, but haven't said that you saved it.")).toBeVisible();
    await expect(page.getByText("Not saved yet")).toHaveCount(0);
    await changeKept(page, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    const account = await settingsOf(page, "Recovery");
    await expect(account.getByText("You typed it here, but haven't said that you saved it. This device has a copy")).toBeVisible({ timeout: 30_000 });
    await dropsCopy(page);
    await page.reload();
    await settingsOf(page, "Recovery");
    await expect(account.getByRole("button", { name: "Check recovery key…" })).toBeVisible({ timeout: 30_000 });
    await expect(account.getByText("Never saved")).toHaveCount(0);
    await expect(account.getByText("This device doesn't know whether you saved it.")).toBeVisible();

    // Saved in one tab while another makes a copy: none is left.
    await account.getByRole("button", { name: "Replace recovery key…" }).click();
    const replace = page.getByRole("dialog", { name: "New recovery key" });
    await replace.getByLabel("Your current recovery key").fill(key);
    await replace.getByRole("button", { name: "Make a new key" }).click();
    const shown = page.getByRole("dialog", { name: "Save your recovery key" });
    await shown.getByRole("button", { name: "Later" }).click({ timeout: 30_000 });
    await closeSettings(page);
    await changeKept(page, { set: { recoveryMadeAt: Date.now() - 25 * DAYS } });
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    expect(await keptCopies(page)).toBeNull();
    const tab = await page.context().newPage();
    await tab.goto(origin);
    await expect(tab.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await keyNotice(page).getByRole("button", { name: "Show key" }).click();
    await shown.getByRole("button", { name: "Keep a copy after that…" }).click();
    await shown.getByRole("textbox", { name: "Password" }).fill("a second horse battery");
    let letGo = () => {};
    const waiting = new Promise<void>((done) => (letGo = done));
    let asked = 0;
    await page.context().route(
      (url) => url.pathname === "/v1/account/vault",
      async (route) => {
        // The first says that the password is right, the second is for the copy.
        if (route.request().method() === "GET" && ++asked === 2) await waiting;
        await route.fallback();
      },
    );
    await shown.getByRole("button", { name: "Keep a copy" }).click();
    await expect.poll(() => asked).toBe(2);
    await savesKey(tab);
    await expect(tab.getByRole("dialog")).toHaveCount(0, { timeout: 30_000 });
    letGo();
    await expect(shown).toHaveCount(0, { timeout: 30_000 });
    await page.waitForTimeout(2000);
    expect(await keptCopies(page)).toBeNull();
    await page.reload();
    await expect((await settingsOf(page, "Recovery")).getByRole("button", { name: "Check recovery key…" })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByText("Never saved")).toHaveCount(0);
  } finally {
    await end();
  }
});

test("who has a passkey opens the copy of their recovery key with it, and a new recovery key has a copy too", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, end } = await oneHome(browser, 119, "pk");
  const contexts: BrowserContext[] = [];
  try {
    const { context, page: bea } = await joinsQuilting(browser, page, "Bea");
    contexts.push(context);
    await expect.poll(() => keptCopies(bea)).not.toBeNull();
    const dialog = bea.getByRole("dialog", { name: "Save your recovery key" });
    const opens = async () => {
      const before = (await keptAccount(bea)).recovery as string;
      await changeKept(bea, { set: { recoveryMadeAt: Date.now() - 31 * DAYS } });
      await (await settingsOf(bea, "Recovery")).getByRole("button", { name: "Save recovery key…" }).click({ timeout: 30_000 });
      await expect(dialog).toContainText("Use your passkey to see your recovery key.");
      await dialog.getByRole("button", { name: "Show key" }).click();
      await expect(dialog.locator("code.recovery-key")).toHaveText(before, { timeout: 30_000 });
      return before;
    };
    const first = await opens();
    await dialog.getByRole("button", { name: "Later" }).click();

    // Replaced soon after the passkey was given.
    const account = bea.getByRole("dialog", { name: "Settings", exact: true });
    await account.getByRole("button", { name: "Replace recovery key…" }).click();
    const replace = bea.getByRole("dialog", { name: "New recovery key" });
    await replace.getByLabel("Your current recovery key").fill(first);
    await replace.getByRole("button", { name: "Make a new key" }).click();
    await expect(dialog).toContainText("A copy stays that only your password or passkey opens", { timeout: 30_000 });
    await dialog.getByRole("button", { name: "Later" }).click();
    await closeSettings(bea);
    expect(await opens()).not.toBe(first);
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("a recovery key saved in one tab is gone from the others", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, origin, end } = await oneHome(browser, 113, "tb");
  try {
    const tab = await page.context().newPage();
    await tab.goto(origin);
    await expect(tab.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await says(page, "worth keeping");
    await expect(keyNotice(tab)).toContainText("Save your recovery key", { timeout: 30_000 });
    await savesKey(page);
    await expect(keyNotice(tab)).toHaveCount(0);
    // The other tab saves the account, with none of it.
    await says(tab, "saved from the other tab");
    await page.waitForTimeout(3000);
    expect((await keptAccount(page)).recovery).toBeNull();
    expect(await keptCopies(page)).toBeNull();
    await tab.close();
  } finally {
    await end();
  }
});

/// The vault of the account `oneHome` made, as its database holds it, opened
/// with the key `page`'s device has: `read` and `write` an item's text, and
/// `copy` its rows, which the function it gives has the home give again, as
/// one that hides what was saved since would.
async function vaultOf(page: Page, sql: (query: string) => string) {
  const wasm = await core();
  const key = async () => (await keptAccount(page)).vaultKey as string;
  const cipher = (item: string) => sql(`SELECT encode(ciphertext, 'hex') FROM vault_items WHERE item = '${item}'`);
  const read = async <T,>(item: string): Promise<T | null> => {
    const held = cipher(item);
    if (!held) return null;
    return JSON.parse(new TextDecoder().decode(wasm.vault_open(await key(), item, Buffer.from(held, "hex").toString("base64url")))) as T;
  };
  const write = async (item: string, value: unknown) => {
    const sealed = wasm.vault_seal(await key(), item, new TextEncoder().encode(JSON.stringify(value)));
    sql(`INSERT INTO vault_items (name, item, ciphertext, version)
         VALUES ('quinn', '${item}', decode('${Buffer.from(sealed, "base64url").toString("hex")}', 'hex'), 1)
         ON CONFLICT (name, item) DO UPDATE SET ciphertext = excluded.ciphertext, version = vault_items.version + 1`);
  };
  const copy = (name: string, items = "") => {
    sql(`DROP TABLE IF EXISTS ${name}; CREATE TABLE ${name} AS SELECT * FROM vault_items${items && ` WHERE item IN (${items})`}`);
    return () => sql(`DELETE FROM vault_items v USING ${name} c WHERE v.item = c.item; INSERT INTO vault_items SELECT * FROM ${name}`);
  };
  const names = async (item: string) => ((await read<{ name?: string }[]>(item)) ?? []).flatMap((e) => e.name ?? []);
  const index = () => read<{ items: Record<string, number>; document: number }>("index");
  /// The version of the account's document that the index knows.
  const document = async () => (await index())?.document ?? 0;
  return { read, write, copy, names, index, document };
}

test("a new device given older saved lists is told of on the device that had seen newer ones, and on itself", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, sql, signIn, end } = await oneHome(browser, 131, "os");
  try {
    const vault = await vaultOf(page, sql);
    const warning = (on: Page) => on.getByRole("region", { name: "Warning" });
    await expect.poll(vault.document, { timeout: 30_000 }).toBeGreaterThan(0);
    const older = vault.copy("before");
    await vault.write("blocked", [blockedAs("Trudy"), { vault: { n: 9 } }]);
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(9);
    const newer = vault.copy("after");
    // That was a while ago.
    const seen = async () => (await keptAccount(page)).vaultSeen as { rises: [number, number][] };
    await expect.poll(async () => (await seen()).rises.length, { timeout: 30_000 }).toBeGreaterThan(1);
    const { rises, ...rest } = await seen();
    await changeKept(page, { set: { vaultSeen: { ...rest, rises: rises.map(([n, at]) => [n, at - 3_600_000]) } } });
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await page.goto("about:blank");

    older();
    const phone = await signIn();
    await phone.goto("about:blank");
    newer();
    await page.goBack();
    await expect(warning(page)).toContainText("Open Moose on both", { timeout: 60_000 });
    await screen(page, "94-lists-older-elsewhere");
    await phones(page, warning(page), "94-phone-lists-older-elsewhere");
    await expect.poll(async () => (await read(vault))?.length, { timeout: 30_000 }).toBe(1);
    await phone.goBack();
    await expect(warning(phone)).toContainText(LISTS_WARNING, { timeout: 60_000 });
    await expect
      .poll(async () => ((await keptAccount(phone)).blocked as { name: string }[]).map((b) => b.name), { timeout: 30_000 })
      .toEqual(["Trudy"]);
    // Once read, it is over on both.
    for (const on of [page, phone]) {
      await warning(on).getByRole("button", { name: "OK" }).click();
      // Gone once that is kept, which a reload before may prevent.
      await expect(warning(on)).toHaveCount(0);
      await on.reload();
      await expect(on.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
      await expect(warning(on)).toHaveCount(0);
    }
  } finally {
    await end();
  }
});

/// The devices the index of `vault` says were given older lists.
const read = async (vault: Awaited<ReturnType<typeof vaultOf>>) => (await vault.read<{ olderStarts?: string[] }>("index"))?.olderStarts;

/// Someone blocked, as the vault's list has them.
const blockedAs = (name: string) => ({ identity: Buffer.from(name.padEnd(32)).toString("hex"), name, addedAt: 1_700_000_000_000 });
const LISTS_WARNING = /^Your server ha[ds] an old copy of your lists/;

test("a device given an older copy of a saved list puts the newer one back, and says so once until it is read", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, sql, signIn, devices, end } = await oneHome(browser, 66, "ol");
  try {
    const vault = await vaultOf(page, sql);
    const warning = page.getByRole("region", { name: "Warning" });
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(1);
    const older = vault.copy("before", "'blocked'");
    await vault.write("blocked", [blockedAs("Mallory"), blockedAs("Trudy"), { vault: { n: 2 } }]);
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(2);
    await expect(warning).toHaveCount(0);

    // Told also where the app was closed since it saw the newer one.
    await page.goto("about:blank");
    older();
    await page.goBack();
    await expect(warning).toContainText(LISTS_WARNING, { timeout: 30_000 });
    await expect(warning).toContainText("This device put the new one back.");
    expect((await vault.names("blocked")).sort()).toEqual(["Mallory", "Trudy"]);
    await screen(page, "60-older-lists");
    await phones(page, warning, "60-phone-older-lists");
    await page.reload();
    await expect(warning).toContainText(LISTS_WARNING, { timeout: 30_000 });
    await warning.getByRole("button", { name: "OK" }).click();
    await expect(warning).toHaveCount(0);
    await expect.poll(async () => (await keptAccount(page)).olderLists).toMatchObject({ done: true });
    await page.reload();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await expect(warning).toHaveCount(0);

    // A home that takes no newer one: said so, on another day.
    await page.route("**/v1/account/vault/blocked", (route) =>
      route.fulfill({ status: 409, json: { code: "STALE_HEAD", message: "changed", current: null } }),
    );
    older();
    await changeKept(page, { drop: ["olderLists"] });
    await expect(warning).toContainText("Open Moose on your other devices: they may have the new one.", { timeout: 30_000 });
    await screen(page, "61-older-lists-there");
    await page.unroute("**/v1/account/vault/blocked");
    await page.reload();
    await expect.poll(async () => (await vault.names("blocked")).sort(), { timeout: 30_000 }).toEqual(["Mallory", "Trudy"]);

    // A new device finds nothing wrong then.
    const phone = await signIn();
    await expect(phone.getByRole("region", { name: "Warning" })).toHaveCount(0);
    await expect
      .poll(async () => ((await keptAccount(phone)).blocked as { name: string }[]).map((b) => b.name).sort(), { timeout: 30_000 })
      .toEqual(["Mallory", "Trudy"]);
    // Signed in as anybody is, it says how recent they are in Settings only.
    await expect(phone.getByRole("region", { name: "Your saved lists" })).toHaveCount(0);
    await expect(page.getByRole("region", { name: "Your saved lists" })).toHaveCount(0);
    await expect(await devices(phone)).toHaveCount(2);
    await expect(phone.getByText(/^Your saved lists last changed today at /)).toBeVisible();
    await screen(phone, "62-lists-changed");
  } finally {
    await end();
  }
});

test("a new device whose server leaves out saved lists stops before it opens a community, and signs in once they are there or anyway", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, origin, sql, document, end, code } = await oneHome(browser, 67, "nl");
  const contexts: BrowserContext[] = [];
  try {
    const vault = await vaultOf(laptop, sql);
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    await vault.write("members", [{ root: "left long ago", addedAt: 1, removedAt: 2 }, { vault: { n: 1 } }]);
    await vault.write("profile", { key: Buffer.alloc(32, 7).toString("base64url"), n: 1 });
    await laptop.reload();
    await expect.poll(async () => (await vault.index())?.items, { timeout: 30_000 }).toMatchObject({ blocked: 1, members: 1, profile: 1 });
    await laptop.goto("about:blank");
    const all = vault.copy("every");
    const hide = () => sql("DELETE FROM vault_items WHERE item IN ('blocked', 'members')");
    hide();

    const signIn = async () => {
      const { context, page } = await person(browser);
      contexts.push(context);
      await cuttable(page);
      await page.goto(origin);
      await page.getByLabel("Your name here").fill("quinn");
      await page.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
      await signInCode(page, code);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      return page;
    };
    const before = document();
    const phone = await signIn();
    const said = phone.getByRole("status").filter({ hasText: "Your server didn't give all of your account's saved lists: blocked people, community keys." });
    await expect(said).toContainText("people you blocked may reach you here, and communities may learn which account is yours.", { timeout: 30_000 });
    // Nothing is connected, and the account doesn't list this device yet.
    const connected = () => gatewayOf(phone).evaluate(() => {
      const { __gateway: gateway } = self as unknown as { __gateway: { mark(): void; old: Set<unknown> } };
      gateway.mark();
      return gateway.old.size;
    });
    expect(await connected()).toBe(0);
    expect(document()).toBe(before);
    await screen(phone, "63-lists-missing");
    await phones(phone, said, "63-phone-lists-missing");
    await phone.getByRole("button", { name: "Try again" }).click();
    await expect(phone.getByRole("button", { name: "Try again" })).toBeEnabled({ timeout: 30_000 });
    await expect(said).toBeVisible();
    all();
    await phone.getByRole("button", { name: "Try again" }).click();
    await expect(phone.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    expect(await connected()).toBeGreaterThan(0);
    await expect.poll(async () => ((await keptAccount(phone)).blocked as unknown[]).length, { timeout: 30_000 }).toBe(1);
    // One session for the one sign-in, however often it was tried again.
    expect(sql("SELECT count(*) FROM account_sessions")).toBe("2");
    await phone.goto("about:blank");

    hide();
    sql("DELETE FROM vault_items WHERE item = 'profile'");
    const tablet = await signIn();
    await tablet.getByRole("button", { name: "Sign in anyway" }).click({ timeout: 30_000 });
    await expect(tablet.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await expect(tablet.getByRole("region", { name: "Warning" })).toHaveCount(0);
    // It makes no second key for the profile where there should be one.
    await (await settingsOf(tablet, "Profile")).getByLabel("About you").fill("Out sailing");
    await tablet.getByRole("button", { name: "Save", exact: true }).click();
    await expect(tablet.getByText("Your server didn't give your profile's key, which it should have. Try again in a moment.")).toBeVisible({ timeout: 30_000 });
    expect(await vault.read("profile")).toBeNull();
    // A device that has the lists brings them back to every other.
    await laptop.goto(origin);
    await expect.poll(async () => await vault.names("blocked"), { timeout: 30_000 }).toEqual(["Mallory"]);
    await expect.poll(async () => ((await keptAccount(tablet)).blocked as unknown[]).length, { timeout: 30_000 }).toBe(1);
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("a page opened with a new device's link says what it waits for, and says so when the server stops answering", async ({ browser }) => {
  test.setTimeout(300_000);
  const { page: laptop, origin, sql, end } = await oneHome(browser, 229, "ws");
  const { context, page: phone } = await person(browser);
  const other = await person(browser);
  /// `page`'s requests of the relay that `path` fits are never answered.
  const unanswered = async (page: Page, method: string, path: RegExp) => {
    const held = { asked: 0, over: false };
    await page.route("**/v1/link/**", (route) => {
      const r = route.request();
      if (held.over || r.method() !== method || !path.test(r.url())) return route.fallback();
      held.asked++;
    });
    return held;
  };
  const lost = "Can't reach your server. Check your connection and try again.";
  try {
    await phone.goto(origin);
    await phone.getByRole("button", { name: "Use a signed-in device" }).click();
    const shown = phone.getByLabel("Link to open on your signed-in device");
    await expect(shown).toHaveValue(/\/link#/, { timeout: 30_000 });

    // The laptop's worker has opened the account, and what it shows is slow
    // to come.
    await laptop.addInitScript(() => {
      const held: (() => void)[] = [];
      const on = Object.getOwnPropertyDescriptor(Worker.prototype, "onmessage")!;
      Object.defineProperty(Worker.prototype, "onmessage", {
        ...on,
        set(this: Worker, hear: (event: MessageEvent) => void) {
          on.set!.call(this, (event: MessageEvent) => {
            if (event.data.type === "screen" && scope.held) held.push(() => hear(event));
            else hear(event);
            if (event.data.reply?.value?.account) scope.opened = true;
          });
        },
      });
      const scope = Object.assign(globalThis as unknown as { held: boolean; opened: boolean; release: () => void }, {
        held: true,
        opened: false,
        release: () => {
          scope.held = false;
          for (const hear of held) hear();
        },
      });
    });
    const accepts = await unanswered(laptop, "PUT", /\/1$/);
    await laptop.goto(await shown.inputValue());
    await laptop.waitForFunction(() => (globalThis as unknown as { opened: boolean }).opened, undefined, { timeout: 30_000 });
    await laptop.waitForTimeout(500);
    await expect(laptop.getByRole("heading", { name: "Open this on your signed-in device" })).toHaveCount(0);
    await expect(laptop.getByText("Loading…")).toBeVisible();
    await laptop.evaluate(() => (globalThis as unknown as { release: () => void }).release());
    await expect(laptop).toHaveURL(`${origin}/`);

    // The server gets neither the laptop's key nor that of a browser signed
    // in to nothing: both say that they wait, then why it didn't work.
    const dialog = laptop.getByRole("dialog", { name: "Link a device" });
    await expect(dialog.getByRole("button", { name: "Opening…" })).toBeVisible();
    const relay = (n: number) => {
      const id = Buffer.alloc(16, n);
      return { link: `${origin}/link?by=passkey#${id.toString("base64url")}.${"B".repeat(43)}`, make: () => sql(`INSERT INTO link_relays (id) VALUES (decode('${id.toString("hex")}', 'hex'))`) };
    };
    const [first, never, next] = [relay(1), relay(2), relay(3)];
    first.make();
    next.make();
    const opens = await unanswered(other.page, "PUT", /\/1$/);
    await other.page.goto(first.link);
    await expect(other.page.getByRole("button", { name: "Opening…" })).toBeVisible({ timeout: 30_000 });
    await expect(dialog.getByRole("alert")).toHaveText(lost, { timeout: 45_000 });
    await expect(other.page.getByRole("alert")).toHaveText(lost, { timeout: 45_000 });
    expect([accepts.asked, opens.asked]).toEqual([1, 1]);
    // Not by taking the routes away: Firefox then sends what they held.
    accepts.over = opens.over = true;
    const typed = other.page.getByLabel("The code the app shows");
    await expect(typed).toBeDisabled();
    await other.page.getByRole("button", { name: "Try again" }).click();
    await expect(typed).toBeEnabled({ timeout: 30_000 });
    // Another link opened in the same tab takes the place of the first.
    await other.page.goto(never.link);
    await expect(other.page.getByRole("alert")).toContainText("This link has expired or was used. Start again on the new device.", { timeout: 30_000 });
    await expect(other.page.getByRole("button", { name: "Try again" })).toHaveCount(0);
    await other.page.goto(next.link);
    await expect(typed).toBeEnabled({ timeout: 30_000 });

    // The phone shows its code, and then hears nothing more.
    const waits = await unanswered(phone, "GET", /\/3$/);
    await dialog.getByRole("button", { name: "Continue" }).click();
    await expect(phone.locator(".link-code")).toHaveText(/^\d{6}$/, { timeout: 30_000 });
    await expect(phone.getByRole("alert")).toHaveText(lost, { timeout: 60_000 });
    expect(waits.asked).toBe(1);
    await expect(phone.getByRole("button", { name: "Show a new link" })).toBeVisible();
  } finally {
    await context.close();
    await other.context.close();
    await end();
  }
});

test("a second link opened in a tab that shows an earlier one takes its place, on every page a link opens", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page: quinn, origin, end } = await oneHome(browser, 230, "sl");
  const { context, page } = await person(browser);
  /// Opens `first` and then `second` over it, as from the address bar:
  /// `says` shows only with the second.
  const over = async (first: string, second: string, says: Locator) => {
    await page.goto("about:blank");
    await page.goto(first);
    await expect(page.getByRole("heading").first()).toBeVisible({ timeout: 30_000 });
    await expect(says).toHaveCount(0);
    await page.goto(second);
    await expect.soft(says, second).toBeVisible({ timeout: 15_000 });
  };
  try {
    const invite = await inviteFrom(quinn);
    const wrong = `${origin}/invite#${"A".repeat(22)}`;
    await over(wrong, invite, page.getByLabel("What should people call you?"));
    await over(invite, wrong, page.getByRole("heading", { name: "This invite doesn't work" }));
    const friend = (name: string) => `${origin}/friend#${name}.${"A".repeat(43)}`;
    await over(friend("ada"), friend("bea"), page.getByText("bea@sl.localhost").first());
    // Both pages look the same: that it started again tells.
    for (const link of [(n: string) => `${origin}/claim#not-the-token-${n}`, (n: string) => `${origin}/join?server=other.localhost#${n.repeat(22)}`]) {
      await page.goto("about:blank");
      await page.goto(link("A"));
      await expect(page.getByRole("heading").first()).toBeVisible({ timeout: 30_000 });
      await page.evaluate(() => void ((globalThis as { earlier?: boolean }).earlier = true));
      await page.goto(link("B"));
      await expect.poll(() => page.evaluate(() => (globalThis as { earlier?: boolean }).earlier ?? false).catch(() => true), { message: link("B"), timeout: 15_000 }).toBe(false);
    }
  } finally {
    await context.close();
    await end();
  }
});

test("a device linked by another finds a whole older vault", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, origin, sql, end } = await oneHome(browser, 68, "wl");
  const { context, page: phone } = await person(browser);
  try {
    const vault = await vaultOf(laptop, sql);
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    await laptop.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(1);
    const older = vault.copy("whole");
    await vault.write("blocked", [blockedAs("Mallory"), blockedAs("Trudy"), { vault: { n: 2 } }]);
    await laptop.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(2);
    await expect.poll(async () => ((await keptAccount(laptop)).vaultSeen as { items: Record<string, number> }).items.blocked, { timeout: 30_000 }).toBe(2);
    // The laptop doesn't see what the phone is given.
    await laptop.route("**/v1/account/vault", (route) => route.abort());
    older();

    await phone.goto(origin);
    await phone.getByRole("button", { name: "Use a signed-in device" }).click();
    const link = phone.getByLabel("Link to open on your signed-in device");
    await expect(link).toHaveValue(/\/link#/, { timeout: 30_000 });
    await laptop.goto(await link.inputValue());
    const dialog = laptop.getByRole("dialog", { name: "Link a device" });
    const code = phone.locator(".link-code");
    await expect(code).toHaveText(/^\d{6}$/, { timeout: 30_000 });
    await dialog.getByLabel("Code shown on the new device").fill((await code.textContent())!);
    await dialog.getByRole("button", { name: "Link device" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Now press Sign in on the new device.", { timeout: 30_000 });
    await phone.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(phone.getByText("Your server didn't give all of your account's saved lists: blocked people.")).toBeVisible({ timeout: 30_000 });
    await screen(phone, "65-linked-lists-missing");
    // Once the laptop has put them back, the same link goes on.
    await laptop.unroute("**/v1/account/vault");
    await laptop.goto(origin);
    await expect.poll(async () => (await vault.names("blocked")).sort(), { timeout: 30_000 }).toEqual(["Mallory", "Trudy"]);
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBeGreaterThan(2);
    await phone.getByRole("button", { name: "Try again" }).click();
    await expect(phone.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
  } finally {
    await context.close();
    await end();
  }
});

/// What `page`'s worker says when it is asked for another code of the link
/// it shows, which the page itself never does.
const anotherCode = (page: Page) =>
  page.workers()[0].evaluate(
    () =>
      new Promise<string>((done) => {
        const scope = self as unknown as { postMessage: (m: unknown) => void };
        const post = scope.postMessage.bind(self);
        scope.postMessage = (m) => {
          const { id, reply } = m as { id?: number; reply?: { ok: boolean; message?: string } };
          if (id === -7) done(reply!.message ?? "another code");
          else post(m);
        };
        dispatchEvent(new MessageEvent("message", { data: { id: -7, request: { op: "linkCode" } } }));
        setTimeout(() => done("no answer"), 10_000);
      }),
  );

/// Has `signedIn` send its account to `other`, which shows a link under
/// "Use a signed-in device" in `where`.
async function links(other: Page, where: Page | Locator, signedIn: Page) {
  await where.getByRole("button", { name: "Use a signed-in device" }).click();
  const link = where.getByLabel("Link to open on your signed-in device");
  await expect(link).toHaveValue(/\/link#/, { timeout: 30_000 });
  await signedIn.goto(await link.inputValue());
  const dialog = signedIn.getByRole("dialog", { name: "Link a device" });
  const code = other.locator(".link-code");
  await expect(code).toHaveText(/^\d{6}$/, { timeout: 30_000 });
  // A second one would be another guess at the first.
  expect(await anotherCode(other)).toBe("Start linking again.");
  await dialog.getByLabel("Code shown on the new device").fill((await code.textContent())!);
  await dialog.getByRole("button", { name: "Link device" }).click();
  await expect(dialog.getByRole("status")).toHaveText("Now press Sign in on the new device.", { timeout: 30_000 });
  await dialog.getByRole("button", { name: "Done" }).click();
}

test("a device whose sign-in ended comes back through one still signed in, as the device it was, and a password is set where there was only a passkey", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: quinn, origin, sql, end } = await oneHome(browser, 148, "ra");
  const contexts: BrowserContext[] = [];
  try {
    const ruth = await joinsQuilting(browser, quinn, "Ruth");
    const second = await person(browser);
    contexts.push(ruth.context, second.context);
    const { page: phone } = second;
    await phone.goto(origin);
    await links(phone, phone, ruth.page);
    await phone.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(phone.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await says(phone, "from the phone");
    const name = (await ruth.page.locator("footer.me").innerText()).match(/(\S+)@ra\.localhost/)![1];
    const deviceOf = async (p: Page) => (JSON.parse((await keptAccount(p)).identity as string) as { deviceSeed: string }).deviceSeed;
    const was = await deviceOf(phone);
    const listed = () => sql(`SELECT count(*) FROM listed_devices l JOIN home_accounts a USING (identity_key) WHERE a.name = '${name}'`);
    expect(listed()).toBe("2");

    // Its sign-in ends, as after 90 days.
    const newest = `(SELECT max(id) FROM account_sessions WHERE name = '${name}')`;
    const named = sql(`SELECT encode(device_key, 'hex') FROM account_sessions WHERE id = ${newest}`);
    sql(`DELETE FROM account_sessions WHERE id = ${newest}`);
    await phone.reload();
    const banner = phone.getByRole("region", { name: "You're signed out" });
    await banner.getByRole("button", { name: "Sign in again…" }).click({ timeout: 30_000 });
    const dialog = phone.getByRole("dialog", { name: "Sign in again" });
    // Someone else's account isn't taken.
    await links(phone, dialog, quinn);
    await expect(dialog.getByRole("alert")).toContainText("That's another account than the one on this device.", { timeout: 30_000 });
    await dialog.getByRole("button", { name: "Back" }).click();
    await links(phone, dialog, ruth.page);
    await expect(dialog.getByText(`${name}@ra.localhost`)).toBeVisible({ timeout: 30_000 });
    await dialog.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(dialog).toHaveCount(0, { timeout: 30_000 });
    await expect(banner).toHaveCount(0);
    // Its own sign-in isn't told of here as another's, also once opened again.
    await phone.reload();
    await expect(phone.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await phone.waitForTimeout(2000);
    await expect(phone.getByRole("region", { name: "New sign-in" })).toHaveCount(0);

    // The device it was, with what it had, and no other on the account.
    await arrived(phone, "from the phone");
    await says(phone, "back again");
    expect(await deviceOf(phone)).toBe(was);
    expect(listed()).toBe("2");
    await expect
      .poll(() => sql(`SELECT encode(device_key, 'hex') || ' ' || (proved_device = device_key) FROM account_sessions WHERE id = ${newest}`), { timeout: 30_000 })
      .toBe(`${named} true`);

    // Ruth has only a passkey: a password is set by this device alone, in
    // three days, or by her recovery key.
    const asks = async () => {
      await phone.getByRole("button", { name: "Set a password…" }).click();
      await phone.getByRole("dialog", { name: "Set a password" }).getByRole("button", { name: "Set a password with this device" }).click();
      const asking = phone.getByRole("dialog", { name: "Set a new password" });
      await expect(asking).toContainText("unless someone signs in with your passkey before that");
      await asking.getByLabel("New password").fill("lantern harbour quiet 9");
      await asking.getByRole("button", { name: "Set it in three days" }).click();
      return asking;
    };
    await settingsOf(phone, "Privacy and security");
    const early = await asks();
    await expect(early.getByRole("alert")).toContainText("30 days", { timeout: 30_000 });
    await early.getByRole("button", { name: "Cancel" }).click();
    sql("UPDATE home_accounts SET created_at = now() - interval '40 days', device_removed_at = NULL");
    sql("UPDATE listed_devices SET listed_at = '-infinity'");
    await asks();
    const coming = phone.getByRole("dialog", { name: "Your new password is on its way" });
    await coming.getByRole("button", { name: "OK" }).click({ timeout: 30_000 });
    expect(sql("SELECT count(*) FROM password_requests")).toBe("1");
    const { recovery } = (await keptAccount(ruth.page)) as { recovery: string };
    const account = phone.getByRole("dialog", { name: "Settings", exact: true }).getByRole("region", { name: "Privacy and security", exact: true });
    await expect(account).toContainText("You have none: you sign in with a passkey");
    await phone.getByRole("button", { name: "Set a password…" }).click();
    const setting = phone.getByRole("dialog", { name: "Set a password" });
    await expect(setting.getByLabel("Current password")).toHaveCount(0);
    await setting.getByRole("button", { name: "Use your recovery key" }).click();
    await setting.getByLabel("Recovery key").fill("not my recovery key");
    await setting.getByLabel("New password").fill("lantern harbour quiet 9");
    await setting.getByRole("button", { name: "Set password" }).click();
    await expect(setting.getByRole("alert")).toContainText("That isn't your recovery key.");
    await setting.getByLabel("Recovery key").fill(recovery);
    await setting.getByRole("button", { name: "Set password" }).click();
    await expect(setting).toHaveCount(0, { timeout: 30_000 });
    await expect(account).toContainText("What you sign in with on a new device.");
    const third = await person(browser);
    contexts.push(third.context);
    await third.page.goto(origin);
    await third.page.getByLabel("Your name here").fill(name);
    await third.page.getByRole("textbox", { name: "Password" }).fill("lantern harbour quiet 9");
    await signInCode(third.page, await keptCode(phone));
    await third.page.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(third.page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    // Where the passkey is, it sets one at once.
    await settingsOf(ruth.page, "Privacy and security");
    await ruth.page.getByRole("button", { name: "Change password…" }).click();
    const byPasskey = ruth.page.getByRole("dialog", { name: "Change password" });
    await byPasskey.getByRole("button", { name: "Use your passkey" }).click();
    await byPasskey.getByLabel("New password").fill("meadow candle river 4");
    await phones(ruth.page, byPasskey, "99-phone-set-by-passkey");
    await byPasskey.getByRole("button", { name: "Change", exact: true }).click();
    await expect(byPasskey).toHaveCount(0, { timeout: 30_000 });
    await closeSettings(ruth.page);
    // The passkey goes on working, and neither device was signed out.
    await says(ruth.page, "still here");
    await arrived(phone, "still here");
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("new keys seal the lists this device has, not the older ones its server gives, and something left out is asked about", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, sql, end } = await oneHome(browser, 69, "kl");
  try {
    const vault = await vaultOf(page, sql);
    const extra = "device-key/00ff";
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    await vault.write(extra, { key: "of a later app", n: 3 });
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items, { timeout: 30_000 }).toMatchObject({ blocked: 1, [extra]: 3 });
    const older = vault.copy("before", "'blocked'");
    await vault.write("blocked", [blockedAs("Mallory"), blockedAs("Trudy"), { vault: { n: 2 } }]);
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(2);
    const had = (await keptAccount(page)) as { recovery: string; vaultKey: string };
    // Nothing the device puts back is taken before the keys change.
    await page.route("**/v1/account/vault/**", (route) => route.fulfill({ status: 409, json: { code: "STALE_HEAD", message: "", current: null } }));
    older();
    const kept = vault.copy("extra", `'${extra}'`);
    sql(`DELETE FROM vault_items WHERE item = '${extra}'`);

    await (await settingsOf(page, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    const change = page.getByRole("dialog", { name: "Change keys" });
    await change.getByLabel("Recovery key").fill(had.recovery);
    await change.getByLabel("New password").fill("staple horse battery");
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(change.getByRole("alert")).toContainText("Your server didn't give all of your account's saved lists: other saved data.", { timeout: 60_000 });
    await expect(change.getByRole("button", { name: "Go on anyway" })).toBeEnabled();
    await screen(page, "64-lists-lost");
    expect((await keptAccount(page)).vaultKey).toBe(had.vaultKey);
    // Changed again meanwhile, it is still asked once more, with all there.
    kept();
    await change.getByRole("button", { name: "Go on anyway" }).click();
    await expect(change).toHaveCount(0, { timeout: 60_000 });
    expect((await keptAccount(page)).vaultKey).not.toBe(had.vaultKey);
    expect((await vault.names("blocked")).sort()).toEqual(["Mallory", "Trudy"]);
    expect(await vault.read(extra)).toEqual({ key: "of a later app", n: 3 });
    expect((await vault.index())?.items).toMatchObject({ [extra]: 3 });
    expect((await vault.index())?.items.blocked).toBeGreaterThan(2);
  } finally {
    await end();
  }
});

test("after its server went back to a backup, a device in use puts the newer lists back, and a new one signs in to them", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, sql, signIn, end } = await oneHome(browser, 70, "rl");
  try {
    const vault = await vaultOf(page, sql);
    await expect.poll(vault.document, { timeout: 30_000 }).toBeGreaterThan(0);
    const backup = vault.copy("backup");
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(1);
    await page.goto("about:blank");
    sql("DELETE FROM vault_items");
    backup();
    expect(await vault.read("blocked")).toBeNull();
    await page.goBack();
    await expect(page.getByRole("region", { name: "Warning" })).toContainText("This device put the new one back.", { timeout: 30_000 });
    await expect.poll(() => vault.names("blocked"), { timeout: 30_000 }).toEqual(["Mallory"]);
    const phone = await signIn();
    await expect.poll(async () => ((await keptAccount(phone)).blocked as unknown[]).length, { timeout: 30_000 }).toBe(1);
    await expect(phone.getByRole("region", { name: "Warning" })).toHaveCount(0);
  } finally {
    await end();
  }
});

test("a vault without counters gets them at the first start, its keys once a change of those is settled, and a new device signs in with nothing said", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, origin, sql, signIn, end } = await oneHome(browser, 71, "fl");
  try {
    const vault = await vaultOf(page, sql);
    // With a field this app doesn't know.
    await page.route("**/*.js", (route) => route.abort());
    await page.goto(origin);
    const { n: _, ...identity } = (await vault.read<Record<string, unknown>>("identity"))!;
    await vault.write("identity", { ...identity, later: 1 });
    await vault.write("servers", (await vault.read<{ server?: string }[]>("servers"))!.filter((e) => e.server));
    await vault.write("blocked", [blockedAs("Mallory")]);
    sql("DELETE FROM vault_items WHERE item = 'index'");
    // While a change of its keys isn't settled, the vault's copy of them stays
    // as it is.
    await keptAccount(page, { set: { keyChange: { statement: "unsettled" } }, drop: ["vaultSeen"] });
    await page.unroute("**/*.js");
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked ?? 0, { timeout: 30_000 }).toBeGreaterThan(0);
    await page.waitForTimeout(1_000);
    expect(await vault.read("identity")).toEqual({ ...identity, later: 1 });
    await changeKept(page, { drop: ["keyChange"] });
    await expect.poll(async () => Object.keys((await vault.index())!.items).sort(), { timeout: 30_000 }).toEqual(["blocked", "identity", "servers"]);
    expect(await vault.read("identity")).toMatchObject({ ...identity, later: 1 });
    const phone = await signIn();
    for (const p of [page, phone]) await expect(p.getByRole("region", { name: "Warning" })).toHaveCount(0);
    await expect.poll(async () => ((await keptAccount(phone)).blocked as unknown[]).length, { timeout: 30_000 }).toBe(1);
  } finally {
    await end();
  }
});

/// Quinn's home, and another server, at `rooks`, with the community Rook club:
/// `joined` takes a page of Quinn's into it, and `shown` finds it in the rail.
/// With `peers`, the two reach each other.
async function homeAndRooks(browser: Browser, port: number, name: string, peers = false) {
  const s = { port: PORT + port + 1, domain: `${name}b.localhost`, db: `${DB}_${name}b` };
  const env: Record<string, string> = peers ? { MOOSE_PEER_ORIGINS: originsOf([{ domain: `${name}.localhost`, port: PORT + port }, s]) } : {};
  const home = await oneHome(browser, port, name, undefined, env);
  const origin = `http://${s.domain}:${s.port}`;
  freshDatabase(s.db);
  const server = await startServer(s.db, s.domain, s.port, env);
  const contexts: BrowserContext[] = [];
  const end = async () => {
    for (const context of contexts) await context.close();
    await home.end();
    await stop(server);
  };
  try {
    const { context, page } = await person(browser);
    contexts.push(context);
    await page.goto(setupLink(s.db, s.domain, origin));
    await page.getByLabel("Community name").fill("Rook club");
    await page.getByLabel("What should people call you?").fill("Ruth");
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Rook club" })).toBeVisible({ timeout: 30_000 });
    await page.getByRole("button", { name: "Invite people" }).click();
    const invite = await page.getByLabel("Community invite link").inputValue();
    const shown = (p: Page) => p.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: /^Rook club/ });
    const joined = async (p: Page) => {
      await p.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Add a server" }).click();
      await p.getByRole("dialog", { name: "Add a server" }).getByLabel("Invite link").fill(invite);
      await p.getByRole("dialog", { name: "Add a server" }).getByRole("button", { name: "Continue" }).click();
      await p.getByRole("dialog", { name: "Join Rook club" }).getByRole("button", { name: "Join Rook club" }).click();
      await expect(p.getByRole("heading", { name: "Rook club", exact: true })).toBeVisible({ timeout: 30_000 });
    };
    const rooks = `${s.domain}:${s.port}`;
    return { ...home, rooks, ruth: page, invite, joined, shown, end };
  } catch (error) {
    await end();
    throw error;
  }
}

/// Joins `page`'s account by `invite` with its identity, as an app did before
/// communities away from home had member keys: this one goes on with what that
/// one kept.
async function joinsByIdentity(page: Page, invite: string) {
  const { origin } = new URL(page.url());
  const { host, hash } = new URL(invite);
  // The app isn't running meanwhile, so it saves nothing over this.
  await page.goto(`${origin}/healthz`);
  const { list, servers } = (await keptAccount(page)) as { list: object[]; servers: object };
  const intent = JSON.stringify({ join: { inviteCode: hash.slice(1).split(".")[0] } });
  await keptAccount(page, { set: { list: [...list, { server: host, addedAt: Date.now() }], servers: { ...servers, [host]: { snapshot: null, intent, inviteLink: null } } } });
  await page.goto(origin);
}

/// Has the page's engine worker keep what it sends on each gateway
/// connection, for `sentTo`.
async function overheard(page: Page) {
  const keep = `{
    const send = WebSocket.prototype.send;
    self.__sent = [];
    WebSocket.prototype.send = function (data) {
      const bytes = typeof data === "string" ? new TextEncoder().encode(data) : new Uint8Array(data.buffer ?? data);
      self.__sent.push([this.url, Array.from(bytes, (b) => String.fromCharCode(b)).join("")]);
      return send.call(this, data);
    };
  }
  `;
  await page.route(ENGINE_WORKER, async (route) => {
    const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
    const headers = { ...response.headers() };
    delete headers["content-encoding"];
    delete headers["content-length"];
    headers["cache-control"] = "no-store";
    await route.fulfill({ status: response.status(), headers, body: keep + (await response.text()) });
  });
}

/// The frames `page` sent to `host`: how many, and how many name `identity`.
async function sentTo(page: Page, host: string, identity: string) {
  const sent = await gatewayOf(page).evaluate(
    (host) => (self as unknown as { __sent: [string, string][] }).__sent.filter(([url]) => url.includes(host)).map(([, frame]) => frame),
    host,
  );
  const raw = Buffer.from(identity, "base64url").toString("latin1");
  return { all: sent.length, naming: sent.filter((frame) => frame.includes(raw) || frame.includes(identity)).length };
}

/// Answers a reading of the vault with all but the member keys in it.
async function withoutMembers(route: Route) {
  try {
    const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
    const { items } = (await response.json()) as { items: { item: string }[] };
    await route.fulfill({ response, json: { items: items.filter((i) => i.item !== "members") } });
  } catch {
    // The page that asked was closed or opened again meanwhile.
    await route.abort().catch(() => undefined);
  }
}

for (const kind of ["leaves the member keys out", "fails now and then"] as const) {
  test(`a community another device joined opens on a new one under its member key alone, where the server ${kind} after the sign-in`, async ({ browser }) => {
    test.setTimeout(240_000);
    const left = kind === "leaves the member keys out";
    const { page: laptop, origin, rooks, joined, shown, keys, code, end } = await homeAndRooks(browser, left ? 72 : 74, left ? "mk" : "mf");
    const { context, page: phone } = await person(browser);
    try {
      await joined(laptop);
      const identity = (await core()).public_key_of((await keys(laptop)).identitySeed);
      await expect.poll(async () => ((await keptAccount(laptop)).vaultSeen as { items: Record<string, number> }).items.members ?? 0, { timeout: 30_000 }).toBeGreaterThan(0);

      await overheard(phone);
      let readings = 0;
      // Everything as the phone signs in, and not from then on.
      await phone.route("**/v1/account/vault", async (route) => {
        readings += 1;
        if (readings === 1) return route.continue();
        // Now and then the one that takes the member keys.
        if (!left) return readings % 2 === 0 && readings < 20 ? route.abort() : route.continue();
        await withoutMembers(route);
      });
      await phone.goto(origin);
      await phone.getByLabel("Your name here").fill("quinn");
      await phone.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
      await signInCode(phone, code);
      await phone.getByRole("button", { name: "Sign in", exact: true }).click();
      await expect(phone.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
      await expect.poll(async () => (await sentTo(phone, rooks, identity)).all, { timeout: 30_000 }).toBeGreaterThan(0);
      expect(readings).toBeGreaterThan(2);
      expect((await sentTo(phone, rooks, identity)).naming).toBe(0);
      await expect(shown(phone)).toBeVisible({ timeout: 30_000 });
      // Its own home does learn it, so it would be seen.
      expect((await sentTo(phone, new URL(origin).host, identity)).naming).toBeGreaterThan(0);
    } finally {
      await context.close();
      await end();
    }
  });
}

test("a community isn't joined until the account's server saved the member key for it, and never learns the identity", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, rooks, invite, shown, keys, end } = await homeAndRooks(browser, 81, "mk");
  const saving = "**/v1/account/vault/members";
  const nothing = { all: 0, naming: 0 };
  try {
    await overheard(page);
    await page.reload();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    const identity = (await core()).public_key_of((await keys(page)).identitySeed);
    let refused = 0;
    let refuses = Infinity;
    await page.route(saving, (route) => (refused < refuses ? (refused++, route.fulfill({ status: 503 })) : route.fallback()));
    const rail = page.getByRole("navigation", { name: "Servers" });
    const open = async () => {
      await rail.getByRole("button", { name: "Add a server" }).click();
      const adding = page.getByRole("dialog", { name: "Add a server" });
      await adding.getByLabel("Invite link").fill(invite);
      await adding.getByRole("button", { name: "Continue" }).click();
    };
    const join = page.getByRole("dialog", { name: "Join Rook club" });

    // Tried again by itself, then said, with the invite still there.
    await open();
    await join.getByRole("button", { name: "Join Rook club" }).click();
    await expect(join.getByRole("alert")).toContainText("You haven't joined yet: your account's own server, mk.localhost", { timeout: 30_000 });
    expect(refused).toBeGreaterThan(1);
    await expect(shown(page)).toHaveCount(0);
    expect(await sentTo(page, rooks, identity)).toEqual(nothing);
    await screen(page, "68-join-not-saved");
    await phones(page, join.getByRole("alert"), "68-phone-join-not-saved");

    // Closed while it tries: not joined once the key is saved either.
    const before = refused;
    refuses = before + 1;
    await join.getByRole("button", { name: "Try again" }).click();
    await expect.poll(() => refused, { timeout: 30_000 }).toBe(refuses);
    await join.getByRole("button", { name: "Cancel" }).click();
    await expect(join).toHaveCount(0);
    const saved = async () => ((await keptAccount(page)).members as unknown[] | undefined)?.length ?? 0;
    await expect.poll(saved, { timeout: 30_000 }).toBe(1);
    await page.waitForTimeout(2_000);
    await expect(shown(page)).toHaveCount(0);
    expect(await sentTo(page, rooks, identity)).toEqual(nothing);

    // One press goes on.
    await open();
    await join.getByRole("button", { name: "Join Rook club" }).click();
    await expect(page.getByRole("heading", { name: "Rook club" })).toBeVisible({ timeout: 30_000 });
    await expect.poll(async () => (await sentTo(page, rooks, identity)).all, { timeout: 30_000 }).toBeGreaterThan(0);
    expect((await sentTo(page, rooks, identity)).naming).toBe(0);
    expect(await saved()).toBe(1);
  } finally {
    await end();
  }
});

test("a community joined on another device waits for its member key on a device in use, and on a new one signed in anyway until a new invite brings it back", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, signIn, sql, origin, rooks, invite, joined, shown, keys, code, end } = await homeAndRooks(browser, 76, "mw");
  const { context, page: tablet } = await person(browser);
  const waitsHere = (page: Page) => page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "mwb.localhost" });
  try {
    const vault = await vaultOf(laptop, sql);
    const phone = await signIn();
    await phone.goto("about:blank");
    await joined(laptop);
    const identity = (await core()).public_key_of((await keys(laptop)).identitySeed);
    await expect.poll(async () => (await vault.index())?.items.members ?? 0, { timeout: 30_000 }).toBeGreaterThan(0);
    await expect.poll(async () => (await vault.read<{ server?: string }[]>("servers"))!.some((e) => e.server === rooks), { timeout: 30_000 }).toBe(true);
    await laptop.goto("about:blank");
    const all = vault.copy("members_too", "'members'");
    const withhold = (page: Page) => page.route("**/v1/account/vault", withoutMembers);

    await overheard(phone);
    await withhold(phone);
    // Not put over by the phone, which has none.
    await phone.route("**/v1/account/vault/members", (route) => route.fulfill({ status: 409, json: { code: "STALE_HEAD", message: "", current: null } }));
    await phone.goto(origin);
    const listed = async () => ((await keptAccount(phone)).list as { server: string }[]).some((e) => e.server === rooks);
    await expect(phone.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await phone.waitForTimeout(3_000);
    expect(await sentTo(phone, rooks, identity)).toEqual({ all: 0, naming: 0 });
    await expect.poll(listed, { timeout: 30_000 }).toBe(true);
    await expect(shown(phone)).toHaveCount(0);
    await expect(waitsHere(phone)).toBeVisible();
    // Also at the next start.
    await phone.reload();
    await expect(phone.getByRole("region", { name: "Warning" })).toContainText("Open Moose on your other devices: they may have the new one.", { timeout: 30_000 });
    await expect(shown(phone)).toHaveCount(0);

    // The person who goes on without the lists was told what that means.
    await overheard(tablet);
    await withhold(tablet);
    await tablet.goto(origin);
    await tablet.getByLabel("Your name here").fill("quinn");
    await tablet.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(tablet, code);
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await tablet.getByRole("button", { name: "Sign in anyway" }).click({ timeout: 30_000 });
    await expect(tablet.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    // Going on without the lists doesn't open it under the identity, which
    // isn't in it.
    await waitsHere(tablet).click({ timeout: 30_000 });
    await expect(tablet.getByRole("heading", { name: "mwb.localhost is waiting for its key" })).toBeVisible();
    await screen(tablet, "69-waits-for-key");
    await phones(tablet, tablet.getByRole("heading", { name: "mwb.localhost is waiting for its key" }), "69-phone-waits-for-key");
    expect(await sentTo(tablet, rooks, identity)).toEqual({ all: 0, naming: 0 });
    // The home hides the keys no longer, or it takes no new one.
    await tablet.unroute("**/v1/account/vault");
    sql("DELETE FROM vault_items WHERE item = 'members'");
    await tablet.getByRole("button", { name: "Use an invite link…" }).click();
    await tablet.getByLabel("Invite link").fill(invite);
    await tablet.getByRole("button", { name: "Continue" }).click();
    await tablet.getByRole("dialog", { name: "Join Rook club" }).getByRole("button", { name: "Join Rook club" }).click();
    await expect(tablet.getByRole("heading", { name: "Rook club" })).toBeVisible({ timeout: 30_000 });
    await expect.poll(async () => (await sentTo(tablet, rooks, identity)).all, { timeout: 30_000 }).toBeGreaterThan(0);
    expect((await sentTo(tablet, rooks, identity)).naming).toBe(0);
    await context.close();

    all();
    await phone.unroute("**/v1/account/vault/members");
    await phone.unroute("**/v1/account/vault");
    await phone.reload();
    await expect(shown(phone)).toBeVisible({ timeout: 30_000 });
    await expect.poll(async () => (await sentTo(phone, rooks, identity)).all, { timeout: 30_000 }).toBeGreaterThan(0);
    expect((await sentTo(phone, rooks, identity)).naming).toBe(0);
  } finally {
    await context.close();
    await end();
  }
});

test("a community an app up to 0.9 joined under a member key is marked so by a device that has the key, and waits elsewhere", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, sql, origin, rooks, joined, keys, code, end } = await homeAndRooks(browser, 91, "ma");
  const people = [await person(browser), await person(browser)];
  try {
    const vault = await vaultOf(laptop, sql);
    await joined(laptop);
    const identity = (await core()).public_key_of((await keys(laptop)).identitySeed);
    type Listed = { server?: string; member?: boolean };
    const marked = async () => (await vault.read<Listed[]>("servers"))!.find((e) => e.server === rooks)?.member;
    await expect.poll(marked, { timeout: 30_000 }).toBe(true);
    await expect.poll(async () => (await vault.index())?.items.members ?? 0, { timeout: 30_000 }).toBeGreaterThan(0);
    // As an earlier app leaves both.
    const unmarked = ({ member: _, ...e }: Listed) => e;
    await laptop.route("**/*.js", (route) => route.abort());
    await laptop.goto(origin);
    const list = (await keptAccount(laptop)).list as Listed[];
    await keptAccount(laptop, { set: { list: list.map(unmarked) } });
    await vault.write("servers", (await vault.read<Listed[]>("servers"))!.map(unmarked));

    // Without the lists, one that isn't marked is taken for the identity's.
    const anyway = async (page: Page) => {
      await overheard(page);
      await page.route("**/v1/account/vault", withoutMembers);
      await page.goto(origin);
      await page.getByLabel("Your name here").fill("quinn");
      await page.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
      await signInCode(page, code);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      await page.getByRole("button", { name: "Sign in anyway" }).click({ timeout: 30_000 });
      await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    };
    await anyway(people[0].page);
    await expect.poll(async () => (await sentTo(people[0].page, rooks, identity)).naming, { timeout: 30_000 }).toBeGreaterThan(0);
    await people[0].context.close();

    await laptop.unroute("**/*.js");
    await laptop.reload();
    await expect.poll(marked, { timeout: 30_000 }).toBe(true);
    await anyway(people[1].page);
    await expect(people[1].page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "mab.localhost" })).toBeVisible({ timeout: 30_000 });
    expect(await sentTo(people[1].page, rooks, identity)).toEqual({ all: 0, naming: 0 });
  } finally {
    for (const { context } of people) await context.close();
    await end();
  }
});

test("a saved list no device has any more is given up on a device in use, and one that turns up with it brings it back", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, sql, origin, signIn, end, code } = await oneHome(browser, 83, "gl");
  const { context, page: tablet } = await person(browser);
  try {
    const vault = await vaultOf(laptop, sql);
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    await laptop.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(1);
    const before = await vault.document();
    const phone = await signIn();
    await expect.poll(async () => ((await keptAccount(phone)).blocked as unknown[]).length, { timeout: 30_000 }).toBe(1);
    await expect.poll(vault.document, { timeout: 30_000 }).toBeGreaterThan(before);
    await phone.goto("about:blank");
    const older = vault.copy("before", "'blocked'");
    await vault.write("blocked", [blockedAs("Mallory"), blockedAs("Trudy"), { vault: { n: 2 } }]);
    await laptop.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(2);
    await laptop.goto("about:blank");
    older();

    await phone.goto(origin);
    const warning = phone.getByRole("region", { name: "Warning" });
    await expect(warning).toContainText("Open Moose on your other devices: they may have the new one.", { timeout: 30_000 });
    await screen(phone, "70-lists-gone-warning");
    await phones(phone, warning, "70-phone-lists-gone-warning");
    const asks = phone.getByRole("alertdialog", { name: "Use what this device has?" });
    await warning.getByRole("button", { name: "Use what this device has…" }).click();
    await expect(asks).toContainText("none of your other devices has the newest copy of: blocked people.");
    await asks.getByRole("button", { name: "Cancel" }).click();

    // Until then every sign-in stops.
    await tablet.goto(origin);
    await tablet.getByLabel("Your name here").fill("quinn");
    await tablet.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(tablet, code);
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(tablet.getByRole("button", { name: "Sign in anyway" })).toBeVisible({ timeout: 30_000 });
    await screen(tablet, "71-sign-in-lists-missing");
    await phones(tablet, tablet.getByRole("button", { name: "Sign in anyway" }), "71-phone-sign-in-lists-missing");

    const devices = await settingsOf(phone, "Devices");
    await expect(devices).toContainText("Your server doesn't have the newest copy of: blocked people.");
    await screen(phone, "72-lists-gone-settings");
    await phones(phone, devices, "72-phone-lists-gone-settings");
    await devices.getByRole("button", { name: "Use what this device has…" }).first().click();
    await screen(phone, "73-use-lists-here");
    await phones(phone, asks, "73-phone-use-lists-here");
    await asks.getByRole("button", { name: "Use what this device has" }).click();
    await expect(devices.getByText("Some saved lists aren't complete")).toHaveCount(0, { timeout: 30_000 });
    await closeSettings(phone);
    await expect(warning).toHaveCount(0);
    expect(await (await vaultOf(phone, sql)).names("blocked")).toEqual(["Mallory"]);

    await tablet.reload();
    await tablet.getByLabel("Your name here").fill("quinn");
    await tablet.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(tablet, code);
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(tablet.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });

    await laptop.goBack();
    await expect.poll(async () => (await vault.names("blocked")).sort(), { timeout: 30_000 }).toEqual(["Mallory", "Trudy"]);
    await expect.poll(async () => ((await keptAccount(phone)).blocked as unknown[]).length, { timeout: 30_000 }).toBe(2);
  } finally {
    await context.close();
    await end();
  }
});

test("a move of home says first which saved lists it would lose", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, sql, signIn, joined, end } = await homeAndRooks(browser, 94, "ml");
  try {
    const vault = await vaultOf(page, sql);
    await joined(page);
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(1);
    // Another device that could have what is missing.
    await (await signIn()).goto("about:blank");
    const opened = async () => {
      await (await settingsOf(page, "Account")).getByRole("button", { name: "Move home…" }).click();
      const dialog = page.getByRole("dialog", { name: "Move home" });
      await expect(dialog.getByRole("button", { name: "Make this my home" })).toBeEnabled({ timeout: 30_000 });
      return dialog;
    };
    await expect(await opened()).not.toContainText("the newest copy of");
    await page.reload();

    const index = (await vault.index())!;
    await vault.write("index", { ...index, items: { ...index.items, blocked: 5 } });
    const dialog = await opened();
    await expect(dialog).toContainText("Your server doesn't have the newest copy of: blocked people.");
    // A home that doesn't answer holds a move away from it up only once.
    await page.context().route(/\/v1\/account\/vault/, () => undefined);
    await page.reload();
    await (await settingsOf(page, "Account")).getByRole("button", { name: "Move home…" }).click();
    await expect(dialog.getByRole("button", { name: "Make this my home" })).toBeEnabled({ timeout: 13_000 });
    await expect(dialog).toContainText("Your server doesn't have the newest copy of: blocked people.");
    await page.context().unrouteAll({ behavior: "ignoreErrors" });
    await page.reload();
    await opened();
    await screen(page, "74-move-loses-lists");
    await phones(page, dialog, "74-phone-move-loses-lists");
    await dialog.getByRole("button", { name: "Make this my home" }).click();
    await expect(page.getByRole("dialog", { name: /^Make .* your home\?$/ })).toContainText("What this device doesn't have of your saved lists (blocked people) is then gone for good.");
  } finally {
    await end();
  }
});

test("the account's only device goes on with its lists by itself where its server lost the newest, and says so", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, sql, signIn, end } = await oneHome(browser, 84, "od");
  try {
    const vault = await vaultOf(page, sql);
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(1);
    const index = (await vault.index())!;
    await vault.write("index", { ...index, items: { ...index.items, blocked: 5 } });
    await page.reload();
    const warning = page.getByRole("region", { name: "Warning" });
    await expect(warning).toContainText("this device's lists count now", { timeout: 30_000 });
    await expect(warning.getByRole("button", { name: "Use what this device has…" })).toHaveCount(0);
    await warning.getByRole("button", { name: "OK" }).click();
    await expect(warning).toHaveCount(0);
    await page.reload();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await page.waitForTimeout(1_000);
    await expect(warning).toHaveCount(0);
    await signIn();
  } finally {
    await end();
  }
});

test("a device that put back an older list still asks before it changes the keys, until a device that has the newest is back", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, sql, signIn, end } = await oneHome(browser, 78, "ls");
  try {
    const vault = await vaultOf(laptop, sql);
    const phone = await signIn();
    const warning = phone.getByRole("region", { name: "Warning" });
    const { recovery } = (await keptAccount(laptop)) as { recovery: string };
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    for (const page of [laptop, phone]) await page.reload();
    const has = (page: Page) => async () => ((await keptAccount(page)).blocked as { name: string }[]).map((b) => b.name).sort();
    await expect.poll(has(phone), { timeout: 30_000 }).toEqual(["Mallory"]);
    const older = vault.copy("before", "'blocked'");
    await phone.goto("about:blank");
    await vault.write("blocked", [blockedAs("Mallory"), blockedAs("Trudy"), { vault: { n: 2 } }]);
    await laptop.reload();
    await expect.poll(async () => (await vault.index())?.items.blocked, { timeout: 30_000 }).toBe(2);
    await expect.poll(has(laptop), { timeout: 30_000 }).toEqual(["Mallory", "Trudy"]);
    await laptop.goto("about:blank");
    older();

    // The phone saves its own list there, which its server takes.
    await phone.goBack();
    const there = await vaultOf(phone, sql);
    await expect(warning).toContainText("Open Moose on your other devices: they may have the new one.", { timeout: 30_000 });
    await expect.poll(async () => (await there.index())?.items.blocked, { timeout: 30_000 }).toBeGreaterThan(2);
    await (await settingsOf(phone, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    const change = phone.getByRole("dialog", { name: "Change keys" });
    await change.getByLabel("Recovery key").fill(recovery);
    await change.getByLabel("New password").fill("staple horse battery");
    const lost = change.getByRole("alert").filter({ hasText: "Your server didn't give all of your account's saved lists: blocked people." });
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(lost).toBeVisible({ timeout: 60_000 });
    await change.getByRole("button", { name: "Cancel" }).click();
    await closeSettings(phone);
    // With the index left out as well, and after another start.
    sql("DELETE FROM vault_items WHERE item = 'index'");
    await dialogGone(phone);
    await phone.reload();
    await expect.poll(async () => (await there.index())?.items.blocked ?? 0, { timeout: 30_000 }).toBeGreaterThan(2);
    await (await settingsOf(phone, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    await change.getByLabel("Recovery key").fill(recovery);
    await change.getByLabel("New password").fill("staple horse battery");
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(lost).toBeVisible({ timeout: 60_000 });
    await change.getByRole("button", { name: "Cancel" }).click();
    await closeSettings(phone);
    await expect(warning).toContainText("Open Moose on your other devices: they may have the new one.");

    await laptop.goBack();
    await expect.poll(async () => (await vault.names("blocked")).sort(), { timeout: 30_000 }).toEqual(["Mallory", "Trudy"]);
    await expect.poll(has(phone), { timeout: 30_000 }).toEqual(["Mallory", "Trudy"]);
    await expect(warning).toContainText("This device put the new one back.", { timeout: 30_000 });
    await (await settingsOf(phone, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    await change.getByLabel("Recovery key").fill(recovery);
    await change.getByLabel("New password").fill("staple horse battery");
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(change).toHaveCount(0, { timeout: 60_000 });
    expect((await there.names("blocked")).sort()).toEqual(["Mallory", "Trudy"]);
  } finally {
    await end();
  }
});

test("a new device stops where its server leaves out the account's document or gives an earlier one", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, origin, signIn, sql, end, code } = await oneHome(browser, 79, "nd");
  const { context, page: phone } = await person(browser);
  try {
    const vault = await vaultOf(laptop, sql);
    const early = await laptop.evaluate(async () => Array.from(new Uint8Array(await (await fetch("/.well-known/moose/id/quinn")).arrayBuffer())));
    await expect.poll(vault.document, { timeout: 30_000 }).toBeGreaterThan(0);
    const before = await vault.document();
    await signIn();
    await laptop.reload();
    await expect.poll(vault.document, { timeout: 30_000 }).toBeGreaterThan(before);

    let gives: "nothing" | "an earlier one" | "the newest" = "nothing";
    await phone.route("**/.well-known/moose/id/quinn", (route) =>
      gives === "nothing"
        ? route.fulfill({ status: 404, body: "" })
        : gives === "an earlier one"
          ? route.fulfill({ body: Buffer.from(early) })
          : route.continue(),
    );
    await phone.goto(origin);
    await phone.getByLabel("Your name here").fill("quinn");
    await phone.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(phone, code);
    await phone.getByRole("button", { name: "Sign in", exact: true }).click();
    const said = phone.getByRole("status").filter({ hasText: "Your server didn't give your account's list of devices" });
    await expect(said).toBeVisible({ timeout: 30_000 });
    await screen(phone, "67-devices-missing");
    await phones(phone, said, "67-phone-devices-missing");
    gives = "an earlier one";
    const again = phone.getByRole("button", { name: "Try again" });
    await again.click();
    await expect(again).toBeEnabled({ timeout: 30_000 });
    await expect(said).toBeVisible();
    gives = "the newest";
    await again.click();
    await expect(phone.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
  } finally {
    await context.close();
    await end();
  }
});

test("saved lists that don't open are put back by a device that has them", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, sql, signIn, end } = await oneHome(browser, 80, "jl");
  try {
    const vault = await vaultOf(page, sql);
    await vault.write("blocked", [blockedAs("Mallory"), { vault: { n: 1 } }]);
    await vault.write("profile", { key: Buffer.alloc(32, 7).toString("base64url"), n: 1 });
    await page.reload();
    await expect.poll(async () => (await vault.index())?.items, { timeout: 30_000 }).toMatchObject({ blocked: 1, profile: 1 });
    await expect.poll(async () => (await keptAccount(page)).profileKey, { timeout: 30_000 }).toBeTruthy();
    const { identitySeed } = (await vault.read<{ identitySeed: string }>("identity"))!;
    sql("UPDATE vault_items SET ciphertext = '\\x00', version = version + 1 WHERE item IN ('blocked', 'identity')");
    sql("UPDATE vault_items SET ciphertext = (SELECT ciphertext FROM vault_items WHERE item = 'servers'), version = version + 1 WHERE item = 'profile'");
    await page.reload();
    await expect(page.getByRole("region", { name: "Warning" })).toContainText("This device put the new one back.", { timeout: 30_000 });
    await expect.poll(async () => Object.values((await vault.index())!.items).every((n) => n > 0), { timeout: 30_000 }).toBe(true);
    expect(await vault.names("blocked")).toEqual(["Mallory"]);
    expect((await vault.read<{ key: string }>("profile"))!.key).toBe(Buffer.alloc(32, 7).toString("base64url"));
    expect((await vault.read<{ identitySeed: string }>("identity"))!.identitySeed).toBe(identitySeed);
    await expect.poll(async () => (await vault.index())!.items.blocked, { timeout: 30_000 }).toBeGreaterThan(1);
    await signIn();
  } finally {
    await end();
  }
});

test("new keys in a log delete nothing until a home has them from a signed-in device", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, signIn, end } = await oneHome(browser, 87, "qo");
  try {
    const phone = await signIn();
    await send(phone, "from the phone");
    await expect(log(phone).locator(".message:not(.pending)", { hasText: "from the phone" })).toBeVisible({ timeout: 60_000 });
    // As where someone with the recovery key alone put new keys in the
    // community's log: no home of the account has them.
    const said = (url: URL) => url.pathname.startsWith("/.well-known/moose/rotation/");
    await phone.context().route(said, (route) => route.fulfill({ status: 404, body: "" }));
    const recovery = await readsKey(laptop);
    await (await settingsOf(laptop, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    const dialog = laptop.getByRole("dialog", { name: "Change keys" });
    await dialog.getByLabel("Recovery key").fill(recovery);
    await dialog.getByLabel("New password").fill("battery staple horse");
    await dialog.getByRole("button", { name: "Change keys" }).click();
    await expect(dialog).toHaveCount(0, { timeout: 60_000 });

    const asked = phone.getByRole("region", { name: "Did you change your keys?" });
    await expect(asked).toBeVisible({ timeout: 60_000 });
    // It keeps the account, and what it held of it.
    expect((await keptAccount(phone)).identity).toBeTruthy();
    // The safe answer comes first, and the other says what it does.
    await expect(asked.getByRole("button")).toHaveText(["I didn't change them", "I changed them: delete everything on this device…"]);
    await asked.getByRole("button", { name: "I didn't change them" }).click();
    await expect(asked.getByRole("alert")).toContainText("Then someone else has your recovery key.");
    await phones(phone, asked, "59-phone-did-you-change-keys");
    await asked.getByRole("button", { name: /^I changed them/ }).click();
    const sure = phone.getByRole("alertdialog", { name: "Delete your account from this device?" });
    await sure.getByRole("button", { name: "Cancel" }).click();
    await expect(sure).toHaveCount(0);
    expect((await keptAccount(phone)).identity).toBeTruthy();
    await dialogGone(phone);
    await phone.reload();
    await expect(asked).toBeVisible({ timeout: 60_000 });

    // The home has them, from the laptop's change while signed in.
    await phone.context().unroute(said);
    await phone.reload();
    await expect(phone.getByRole("heading", { name: "Your account's keys were changed." })).toBeVisible({
      timeout: 60_000,
    });
  } finally {
    await end();
  }
});

/// Makes the engine worker's next `__failSaves` writes of the account fail.
const SAVES_FAIL = `
self.__failSaves = 0;
(() => {
  const put = IDBObjectStore.prototype.put;
  IDBObjectStore.prototype.put = function (value, key) {
    if (self.__failSaves > 0 && /^account(@2)?$/.test(key)) {
      self.__failSaves--;
      this.transaction.abort();
      throw new DOMException("no room for a moment", "QuotaExceededError");
    }
    return put.call(this, value, key);
  };
})();
`;

/// `oneHome` with a page opened anew, whose engine takes `__failSaves` and
/// `GATEWAY_CUT`, and the account's recovery key.
async function homeToChangeKeys(browser: Browser, port: number, name: string, before = "", prepare?: (context: BrowserContext) => Promise<void>) {
  const home = await oneHome(browser, port, name, prepare);
  const { page } = home;
  await page.context().route(ENGINE_WORKER, async (route) => {
    const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
    const headers = { ...response.headers() };
    delete headers["content-encoding"];
    delete headers["content-length"];
    headers["cache-control"] = "no-store";
    await route.fulfill({ status: response.status(), headers, body: GATEWAY_CUT + SAVES_FAIL + before + (await response.text()) });
  });
  const recovery = (await keptAccount(page)).recovery as string;
  await page.reload();
  await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
  /// Opens the change of keys on `on` and sends it.
  const change = async (on: Page, password: string) => {
    if (await on.getByRole("dialog", { name: "Settings", exact: true }).isVisible()) await closeSettings(on);
    if (!(await on.getByRole("dialog", { name: "Change keys" }).isVisible())) {
      await (await settingsOf(on, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    }
    const dialog = on.getByRole("dialog", { name: "Change keys" });
    await dialog.getByLabel("Recovery key").fill(recovery);
    await dialog.getByLabel("New password").fill(password);
    await dialog.getByRole("button", { name: "Change keys" }).click();
    return dialog;
  };
  /// Once the home took a change of keys, does `then` before the app hears.
  const onceTaken = (then: () => Promise<unknown>) =>
    page.context().route(
      (url) => url.pathname === "/v1/account/rotate/finish",
      async (route) => {
        const response = await route.fetch({ url: route.request().url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") });
        expect(response.status()).toBe(204);
        await then();
        await route.fulfill({ response });
      },
      { times: 1 },
    );
  const says = async (on: Page, text: string) => {
    if (await on.getByRole("dialog", { name: "Settings", exact: true }).isVisible()) await closeSettings(on);
    await send(on, text);
    await expect(log(on).locator(".message:not(.pending)", { hasText: text })).toBeVisible({ timeout: 60_000 });
  };
  return { ...home, recovery, change, onceTaken, says };
}

test("keys changed in a new community where nobody has written yet leave its channels open", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, change, says, end } = await homeToChangeKeys(browser, 94, "rd");
  try {
    await expect(await change(page, "battery staple horse")).toHaveCount(0, { timeout: 60_000 });
    await says(page, "the first word");
  } finally {
    await end();
  }
});

/// Leaves the key of a community's names out of what a change of keys hands
/// on, as releases up to 0.9.2 did.
const INTENT_WITHOUT_NAMES = `
(() => {
  const text = JSON.stringify;
  JSON.stringify = (value, ...how) => text(value?.rotate && value.names ? { ...value, names: undefined } : value, ...how);
})();
`;
const NAMES_LEFT_OUT = `${INTENT_WITHOUT_NAMES}
Object.defineProperty(Object.prototype, "inheritNames", { configurable: true, get: () => undefined, set() {} });
`;

test("every key of names held is handed on in a change of keys", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, change, says, end } = await homeToChangeKeys(browser, 132, "rk", INTENT_WITHOUT_NAMES);
  try {
    await expect(await change(page, "battery staple horse")).toHaveCount(0, { timeout: 60_000 });
    await closeSettings(page);
    await says(page, "the first word");
    await expect(page.getByRole("heading", { name: "general", level: 1 })).toBeVisible();
    await expect(page.getByText("Name not here yet")).toHaveCount(0);
  } finally {
    await end();
  }
});

for (const [from, port, name] of [
  ["a link this device made", 95, "re"],
  ["its invite link opened again", 96, "rf"],
] as const) {
  test(`names a change of keys left closed open from ${from}`, async ({ browser }) => {
    test.setTimeout(240_000);
    const { page, change, says, end } = await homeToChangeKeys(browser, port, name, NAMES_LEFT_OUT);
    try {
      await page.getByRole("button", { name: "Invite people" }).click();
      if (from === "a link this device made") {
        await page.getByRole("button", { name: "Options" }).click();
        await page.getByRole("button", { name: "Create link" }).click();
      } else await page.getByRole("button", { name: "Options" }).click();
      const link = page.getByLabel(from === "a link this device made" ? "Invite link" : "Link that doesn't expire", { exact: true });
      await expect(link).toHaveValue(/#[\w-]+\.[\w-]{43}\.[\w-]{43}$/, { timeout: 30_000 });
      const invite = await link.inputValue();
      await expect(page.getByLabel("Community invite link")).toHaveValue(/invite#/);
      await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
      if (from !== "a link this device made") {
        // The other link made here would open them too, so it goes first.
        await page.getByRole("button", { name: "Community settings" }).click();
        await page.getByRole("button", { name: "Invites", exact: true }).click();
        const other = page.locator("ul.links > li").filter({ hasNotText: "doesn't expire" });
        await other.getByRole("button", { name: /^Cancel link/ }).click();
        await agree(page);
        await expect(other).toHaveCount(0, { timeout: 30_000 });
        await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
      }
      await expect(await change(page, "battery staple horse")).toHaveCount(0, { timeout: 60_000 });
      await closeSettings(page);
      if (from !== "a link this device made") {
        await expect(page.getByRole("heading", { name: "Name not here yet", level: 1 })).toBeVisible({ timeout: 60_000 });
        await expect(page.getByText("An older invite link to this community may still bring them back.", { exact: false })).toBeVisible();
        await screen(page, "92-names-closed");
        await dialogGone(page);
        await page.goto(invite);
      }
      await expect(page.getByRole("heading", { name: "general", level: 1 })).toBeVisible({ timeout: 60_000 });
      await says(page, "the first word");
      await page.reload();
      await expect(page.getByRole("heading", { name: "general", level: 1 })).toBeVisible({ timeout: 60_000 });
    } finally {
      await end();
    }
  });
}

test("names whose key a change of keys lost are given anew", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, change, end } = await homeToChangeKeys(browser, 130, "rn", NAMES_LEFT_OUT);
  try {
    await expect(await change(page, "battery staple horse")).toHaveCount(0, { timeout: 60_000 });
    await closeSettings(page);
    await page.getByRole("button", { name: "Give new names…" }).click({ timeout: 60_000 });
    const dialog = page.getByRole("dialog", { name: "Give new names" });
    for (const field of await dialog.getByRole("textbox").all()) await field.fill(`New ${await field.evaluate((e) => (e as HTMLInputElement).labels![0].textContent)}`);
    await dialog.getByRole("button", { name: "Save names" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByRole("heading", { name: "new-text-channel", level: 1 })).toBeVisible({ timeout: 60_000 });
    await expect(page.getByText("Name not here yet")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Give new names…" })).toHaveCount(0);
    const field = page.getByRole("textbox", { name: "Message #new-text-channel" });
    await field.fill("under its new name");
    await field.press("Enter");
    await expect(page.getByRole("log").locator(".message:not(.pending)", { hasText: "under its new name" })).toBeVisible({ timeout: 60_000 });
    await page.reload();
    await expect(page.getByRole("heading", { name: "new-text-channel", level: 1 })).toBeVisible({ timeout: 60_000 });
  } finally {
    await end();
  }
});

for (const [who, port, name] of [
  ["who can read the old ones", 121, "rx"],
  ["who can't either", 122, "ry"],
] as const) {
  test(`names are given anew beside someone ${who}`, async ({ browser }) => {
    test.setTimeout(300_000);
    const { page, change, end } = await homeToChangeKeys(browser, port, name, NAMES_LEFT_OUT);
    const joined = await person(browser);
    const pete = joined.page;
    const reads = who === "who can read the old ones";
    const heading = (on: Page, name: string) => on.getByRole("heading", { name, level: 1 });
    const second = (on: Page) => on.getByRole("button", { name: /^plans\b/ });
    const arrives = (on: Page, text: string) =>
      expect(on.getByRole("log").locator(".message:not(.pending)", { hasText: text })).toBeVisible({ timeout: 60_000 });
    const says = async (on: Page, text: string) => {
      const field = on.getByRole("textbox", { name: "Message #lobby" });
      await field.fill(text);
      await field.press("Enter");
      await arrives(on, text);
    };
    try {
      await page.getByRole("button", { name: "Create channel", exact: true }).click();
      await page.getByLabel("Channel name").fill("plans");
      await page.getByRole("button", { name: "Create channel" }).last().click();
      await expect(second(page)).toBeVisible({ timeout: 30_000 });
      await page.getByRole("button", { name: "Invite people" }).click();
      const link = page.getByLabel("Community invite link", { exact: true });
      await expect(link).toHaveValue(/#[\w-]+\.[\w-]{43}\.[\w-]{43}$/, { timeout: 30_000 });
      const invite = await link.inputValue();
      await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
      // Without the key of the names at its end, only a message brings it.
      await pete.goto(reads ? invite : invite.slice(0, invite.lastIndexOf(".")));
      await pete.getByLabel("What should people call you?").fill("Pete");
      await pete.getByRole("button", { name: "Use a passkey instead" }).click();
      await pete.getByRole("button", { name: /^Join / }).click();
      await expect(page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /^Pete/ })).toBeVisible({ timeout: 60_000 });
      if (reads) await expect(heading(pete, "general")).toBeVisible({ timeout: 60_000 });
      else await expect(heading(pete, "general")).toHaveCount(0);
      const origin = new URL(pete.url()).origin;
      await pete.goto("about:blank");

      await expect(await change(page, "battery staple horse")).toHaveCount(0, { timeout: 60_000 });
      await closeSettings(page);
      await expect(page.getByText("If nobody has them any more, name everything anew.")).toBeVisible({ timeout: 60_000 });
      await page.getByRole("button", { name: "Give new names…" }).click();
      const dialog = page.getByRole("dialog", { name: "Give new names" });
      await dialog.getByLabel("Text channel 1").fill("lobby");
      await dialog.getByRole("button", { name: "Save names" }).click();
      await expect(dialog).toHaveCount(0);
      await expect(heading(page, "lobby")).toBeVisible({ timeout: 60_000 });
      await expect(second(page)).toHaveCount(0);
      await says(page, "under its new name");

      await pete.goto(origin);
      await expect(heading(pete, "lobby")).toBeVisible({ timeout: 60_000 });
      await arrives(pete, "under its new name");
      await says(pete, "I see it");
      await arrives(page, "I see it");
      // Whoever holds both keys, neither of which opens the other, brings
      // back what was left out; nobody else does.
      if (reads) await expect(second(page)).toBeVisible({ timeout: 60_000 });
      else await expect(page.getByText("Name not here yet").first()).toBeVisible();
      await expect(heading(page, "lobby")).toBeVisible();
    } finally {
      await joined.context.close();
      await end();
    }
  });
}

test("a new device says that it waits for another of its member's, or for somebody else's", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, signIn, end } = await oneHome(browser, 123, "aw", (context) => cuttable(context));
  const joined = await person(browser);
  // Still connected, as far as the server knows, and silent.
  const silent = (page: Page) => gatewayOf(page).evaluate(() => void ((globalThis as unknown as { __gateway: { cut: boolean } }).__gateway.cut = true));
  try {
    await send(laptop, "the first word");
    await arrived(laptop, "the first word");
    await laptop.getByRole("button", { name: "Invite people" }).click();
    const invite = await laptop.getByLabel("Community invite link", { exact: true }).inputValue();
    await laptop.getByRole("button", { name: "Close" }).click();
    await silent(laptop);
    const tablet = await signIn();
    await expect(tablet.getByText("Open Moose on your other device to see the messages here.")).toBeVisible({ timeout: 20_000 });
    await send(tablet, "from the tablet");
    await arrived(tablet, "from the tablet");
    await expect(tablet.getByText("Open Moose on your other device")).toHaveCount(0);

    await cuttable(joined.context);
    await joined.page.goto(invite);
    await joined.page.getByLabel("What should people call you?").fill("Pete");
    await joined.page.getByRole("button", { name: "Use a passkey instead" }).click();
    await joined.page.getByRole("button", { name: /^Join / }).click();
    await arrived(tablet, "from the tablet");
    await send(joined.page, "from Pete");
    await arrived(tablet, "from Pete");
    await silent(tablet);
    await silent(joined.page);
    const phone = await signIn();
    await expect(phone.getByText("Someone's app is letting this device in.")).toBeVisible({ timeout: 30_000 });
  } finally {
    await joined.context.close();
    await end();
  }
});

test("a change of keys the home took goes on into the community though storing it fails, and another waits for it", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, change, onceTaken, says, end } = await homeToChangeKeys(browser, 97, "ra");
  try {
    await says(page, "before");
    for (const [n, fails] of [1, 3].entries()) {
      await onceTaken(() => gatewayOf(page).evaluate((n) => void ((globalThis as any).__failSaves = n), fails));
      const dialog = await change(page, `battery staple horse ${n}`);
      await expect(dialog).toHaveCount(0, { timeout: 60_000 });
      await says(page, `after change ${n}`);
      expect(await gatewayOf(page).evaluate(() => (globalThis as any).__failSaves)).toBe(0);
    }
    await page.reload();
    await expect(log(page).getByText("after change 1")).toBeVisible({ timeout: 60_000 });
    await says(page, "after a new start");

    // One that hasn't reached the community yet is finished first.
    await onceTaken(() =>
      gatewayOf(page).evaluate(() => {
        const g = (globalThis as any).__gateway;
        g.offline = true;
        g.release();
      }),
    );
    await expect(await change(page, "horse staple battery")).toHaveCount(0, { timeout: 60_000 });
    await closeSettings(page);
    await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Home" }).click();
    const next = await change(page, "staple battery horse");
    await expect(next.getByRole("alert")).toContainText(/Your last change of keys hasn't reached (Quilting|ra\.localhost) yet\./, { timeout: 30_000 });
    await gatewayOf(page).evaluate(() => void ((globalThis as any).__gateway.offline = false));
    await next.getByRole("button", { name: "Cancel" }).click();
    await closeSettings(page);
    await page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Quilting" }).click({ timeout: 60_000 });
    await says(page, "once it was reached");
  } finally {
    await end();
  }
});

for (const [device, port, name] of [
  ["with no lock", 98, "rb"],
  ["locked with a PIN", 99, "rc"],
  ["whose key the system's key store keeps", 108, "rk"],
  ["locked with a passkey and a PIN", 133, "rp"],
] as const) {
  test(`keys changed while a second tab is open delete nothing on a device ${device}`, async ({ browser }) => {
    test.setTimeout(240_000);
    const pin = device.startsWith("locked with") ? "482913" : null;
    // Only the first tab has the passkey: a virtual one is one page's.
    const passkey = name === "rp";
    const stores: StandInStore[] = [];
    const moved = name === "rk";
    const { page, origin, change, onceTaken, says, end } = await homeToChangeKeys(browser, port, name, DEAF, async (context) => {
      if (moved) stores.push(await withKeyStore(context));
    });
    try {
      if (moved) {
        await savesKey(page);
        await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);
        await startAgain(page, stores[0]);
        await quilting(page);
        await waysOf(page).toEqual(["account", "system"]);
      }
      const opens = async (on: Page) => {
        if (passkey && on === page) await on.getByRole("button", { name: "Unlock with your passkey" }).click({ timeout: 60_000 });
        else if (pin) {
          if (passkey) await on.getByRole("button", { name: "Use your PIN instead" }).click({ timeout: 60_000 });
          await on.getByLabel("PIN").fill(pin, { timeout: 60_000 });
          await on.getByRole("button", { name: "Unlock", exact: true }).click();
        }
        await expect(on.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 60_000 });
      };
      await says(page, "kept from before");
      if (pin) {
        const devices = await settingsOf(page, "Devices");
        if (passkey) {
          await devices.getByRole("button", { name: "Lock with a passkey…" }).click();
          await page.getByRole("button", { name: "Lock with a passkey", exact: true }).click();
          await expect(devices.getByText("This device is locked with a passkey.")).toBeVisible({ timeout: 30_000 });
        }
        await devices.getByRole("button", { name: passkey ? "Add a PIN or password…" : "Lock with a PIN or password…" }).click();
        await devices.getByLabel("PIN or password").fill(pin);
        await devices.getByLabel("Again").fill(pin);
        await devices.getByRole("button", { name: passkey ? "Add" : "Lock", exact: true }).click();
        await expect(devices.getByText(passkey ? /locked with a passkey, with your PIN/ : /^This device is locked with a PIN/)).toBeVisible({ timeout: 30_000 });
        await closeSettings(page);
      }
      const other = await page.context().newPage();
      await other.goto(origin);
      await opens(other);
      // Said with nothing reaching the server, and one still being written.
      await gatewayOf(other).evaluate(() => void ((globalThis as any).__gateway.mute = true));
      await send(other, "never sent");
      await expect(log(other).locator(".message", { hasText: "never sent" })).toBeVisible();
      await box(other).fill("half a thought");
      await other.waitForTimeout(2_000);
      await expect(log(page).getByText("never sent")).toHaveCount(0);
      const kept = await keptMessages(page);
      expect(kept).toBeGreaterThan(0);

      // The other tab hears of it from the home before this one does, unless
      // something it stored has told it already.
      await onceTaken(async () => {
        await gatewayOf(other)
          .evaluate(() => {
            const g = (globalThis as any).__gateway;
            g.mute = false;
            g.release();
          })
          .catch(() => {});
        await page.waitForTimeout(5_000);
      });
      await expect(await change(page, "battery staple horse")).toHaveCount(0, { timeout: 60_000 });
      await opens(other);
      await expect(box(other)).toHaveValue("half a thought", { timeout: 30_000 });
      await says(page, "said with the new keys");
      for (const on of [page, other]) {
        await expect(log(on).getByText("kept from before")).toBeVisible({ timeout: 60_000 });
        await expect(log(on).getByText("said with the new keys")).toBeVisible({ timeout: 60_000 });
      }
      expect(await keptMessages(page)).toBeGreaterThanOrEqual(kept);
      await page.reload();
      await opens(page);
      await expect(log(page).locator(".message", { hasText: "never sent" })).toContainText("Not sent", { timeout: 30_000 });
      await says(other, "and from the other tab");
      if (!moved) return;
      // Still opened by the same two, in the next run of the app too.
      expect((await lockOf(page))?.ways).toEqual(["account", "system"]);
      await other.close();
      await startAgain(page, stores[0]);
      await quilting(page);
      await expect(log(page).getByText("kept from before")).toBeVisible({ timeout: 30_000 });
      await expect(log(page).getByText("and from the other tab")).toBeVisible({ timeout: 30_000 });
    } finally {
      await end();
    }
  });
}

test("a device that heard of a move from a log follows it once its person says so, and tells the old home with a way in", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, laptop, moving, end } = await startedMove(browser, 82, ["qi", "qj"], { founder: "Quinn" });
  const db = databaseUrl(`${DB}_move82`);
  try {
    await page.close();
    await moving.getByRole("button", { name: "Move here" }).click();
    // As if the laptop had been on the account as long as the page, so that
    // the home takes the move from it too.
    execFileSync("psql", [db, "-qc", "DELETE FROM listed_devices"]);
    const asked = laptop.getByRole("region", { name: "Did you move your account?" });
    await asked.getByRole("button", { name: "I moved it" }).click({ timeout: 60_000 });
    await expect(laptop.getByRole("region", { name: "Your account moved" })).toContainText(/quinn\d{4}@qj\.localhost/, { timeout: 30_000 });
    // Its old home takes that only from someone with a way in.
    await laptop.getByRole("button", { name: "Tell it…" }).click();
    const tells = laptop.getByRole("dialog", { name: /^Tell .* that you moved$/ });
    await tells.getByLabel("Your password").fill("correct horse battery");
    await tells.getByRole("button", { name: "Tell it", exact: true }).click();
    await expect(tells).toHaveCount(0, { timeout: 30_000 });
    const stored = () => execFileSync("psql", [db, "-tAc", "SELECT address FROM identities ORDER BY address LIMIT 1"]).toString().trim();
    await expect.poll(stored, { timeout: 30_000 }).toMatch(/^quinn\d{4}@qj\.localhost$/);
  } finally {
    await end();
  }
});

test("an account moved away can be taken back on a device left at its old home", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page, laptop, moving, serves, here, there, end } = await startedMove(browser, 74, ["qc", "qd"]);
  try {
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    // The page that moved it tells the old home, so no device is asked.
    await expect.poll(serves, { timeout: 30_000 }).toBe(there);
    await page.close();
    const moved = laptop.getByRole("region", { name: "Your account moved" });
    await expect(moved).toContainText(`Your account moved to ${there}.`, { timeout: 60_000 });
    await expect(moved).not.toContainText("doesn't know");
    await expect(laptop.getByRole("region", { name: "Did you move your account?" })).toHaveCount(0);

    await moved.getByRole("button", { name: "I didn't move it" }).click();
    await laptop.getByRole("button", { name: "Keep it here" }).click();
    await laptop.getByRole("dialog", { name: "Your account stays" }).getByRole("button", { name: "Later" }).click({ timeout: 30_000 });
    await expect(moved).toHaveCount(0);
    expect(await serves()).toBe(here);
    await send(laptop, "back at home");
    await expect(log(laptop).getByText("back at home")).toBeVisible({ timeout: 30_000 });

    // The other home's device, which only the move listed, asks in turn.
    await expect(moving.getByRole("region", { name: "Did you remove this device?" })).toBeVisible({ timeout: 60_000 });
    await expect(await settingsOf(laptop, "Account")).toContainText(here);
    await closeSettings(laptop);
  } finally {
    await end();
  }
});

test("a member searches the messages their device kept, finds files by name, never what was deleted, and jumps back to a match", async ({ browser }) => {
  // A server of its own, so its many messages leave the other tests' history as it was.
  const port = PORT + 70;
  const domain = "k.localhost";
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_k`;
  freshDatabase(db);
  const server = await startServer(db, domain, port);
  try {
    const { context, page: erin } = await person(browser);
    await erin.goto(setupLink(db, domain, origin));
    await erin.getByLabel("Community name").fill("Book club");
    await erin.getByLabel("What should people call you?").fill("Erin");
    await erin.getByLabel("Choose a password").fill("correct horse battery");
    await erin.getByRole("button", { name: "Create community" }).click();
    await expect(erin.getByRole("button", { name: "general", exact: true })).toBeVisible({ timeout: 30_000 });

    const search = erin.getByRole("dialog", { name: "Search Book club" });
    const field = search.getByRole("searchbox", { name: "Search messages" });
    const matches = search.getByRole("list", { name: "Matches" }).getByRole("listitem");
    async function find(query: string) {
      await field.fill(query);
      await expect(search.getByRole("status")).not.toHaveText("Searching…", { timeout: 30_000 });
    }

    await send(erin, "Crêpes at Anna's on Friday");
    await send(erin, "the crepe pan is broken");
    await send(erin, "a secret pancake plan");
    await expect(log(erin).getByText("a secret pancake plan")).toBeVisible({ timeout: 30_000 });
    // A file sent without text.
    const chooser = erin.waitForEvent("filechooser");
    await erin.getByRole("button", { name: "Attach files" }).click();
    await (await chooser).setFiles({ name: "minutes.txt", mimeType: "text/plain", buffer: Buffer.from("the meeting's minutes") });
    const chips = erin.getByRole("list", { name: "Files to send" });
    await expect(chips.getByText("minutes.txt")).toBeVisible();
    await expect(chips.getByRole("progressbar")).toHaveCount(0, { timeout: 30_000 });
    await erin.getByRole("textbox", { name: "Message #general" }).press("Enter");
    await expect(log(erin).getByText("minutes.txt")).toBeVisible({ timeout: 30_000 });

    await erin.getByRole("button", { name: "Search messages" }).click();
    await find("CREPE");
    await expect(matches).toHaveCount(2);
    await expect(matches.first()).toContainText("the crepe pan is broken");
    await expect(matches.first().locator("mark")).toHaveText("crepe");
    await find("crepe fri");
    await expect(matches).toHaveCount(1);
    await expect(matches.first()).toContainText("Crêpes at Anna's on Friday");
    // A file sent without text is found by its name.
    await find("minutes");
    await expect(matches).toHaveCount(1);
    await expect(matches.first()).toContainText("minutes.txt");
    await screen(erin, "3d-search");
    await search.getByRole("button", { name: "Close" }).click();

    // A message deleted for everyone is no longer found, and its words
    // leave the index this device keeps.
    await takeBack(erin, log(erin).locator(".message", { hasText: "a secret pancake plan" }));
    await expect(log(erin).getByText("a secret pancake plan")).toHaveCount(0, { timeout: 30_000 });
    await erin.getByRole("button", { name: "Search messages" }).click();
    await find("pancake");
    await expect(search.getByRole("status")).toContainText("Nothing found here since");
    await expect.poll(() => indexedWords(erin), { timeout: 10_000 }).not.toContain("pancake");
    expect(await indexedWords(erin)).toContain("crepes");
    await search.getByRole("button", { name: "Close" }).click();

    // A deleted channel (its messages go with it, its moderator was told)
    // is searched no more, though this device still keeps what it showed
    // of it.
    await erin.getByRole("button", { name: "Create channel", exact: true }).click();
    await erin.getByLabel("Channel name").fill("secrets");
    await erin.getByRole("button", { name: "Create channel" }).last().click();
    await erin.getByRole("button", { name: "secrets", exact: true }).click();
    const secrets = erin.getByRole("textbox", { name: "Message #secrets" });
    await secrets.fill("the hidden plan");
    await secrets.press("Enter");
    await expect(erin.getByRole("log", { name: "Messages in secrets" }).getByText("the hidden plan")).toBeVisible({ timeout: 30_000 });
    await erin.getByRole("button", { name: "Search messages" }).click();
    await find("hidden");
    await expect(matches).toHaveCount(1);
    await search.getByRole("button", { name: "Close" }).click();
    await erin.getByRole("button", { name: "Edit #secrets" }).click();
    await erin.getByRole("button", { name: "Delete channel" }).click();
    await agree(erin);
    await expect(erin.getByRole("button", { name: "secrets", exact: true })).toHaveCount(0, { timeout: 30_000 });
    await erin.getByRole("button", { name: "general", exact: true }).click();
    await erin.getByRole("button", { name: "Search messages" }).click();
    await find("hidden");
    await expect(search.getByRole("status")).toContainText("Nothing found here since");
    await search.getByRole("button", { name: "Close" }).click();

    // A match older than what the channel shows is shown from what the
    // device kept, scrolled to and marked.
    // Ten at a time, each ten sent before the next, within the server's
    // limit on frames a connection sends.
    for (let i = 0; i < 60; i++) {
      await send(erin, `filler ${i}`);
      if (i % 10 === 9) await expect(log(erin).locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });
    }
    // Kept (and so shown after a reload) once search finds it.
    await erin.getByRole("button", { name: "Search messages" }).click();
    await expect
      .poll(
        async () => {
          await find("59");
          return matches.count();
        },
        { timeout: 30_000 },
      )
      .toBe(1);
    await search.getByRole("button", { name: "Close" }).click();
    await dialogGone(erin);
    // The first start after them shows them all; the next shows only the
    // newest.
    await erin.reload();
    await expect(log(erin).getByText("filler 59")).toBeVisible({ timeout: 30_000 });
    await erin.reload();
    await expect(log(erin).getByText("filler 59")).toBeVisible({ timeout: 30_000 });
    await expect(log(erin).getByText("Crêpes at Anna's on Friday")).toHaveCount(0);
    // Older ones are read back to by scrolling.
    await expect
      .poll(
        async () => {
          await log(erin).evaluate((el) => el.scrollBy(0, -500));
          return log(erin).getByText("Crêpes at Anna's on Friday").count();
        },
        { timeout: 30_000 },
      )
      .toBe(1);
    await erin.reload();
    await expect(log(erin).getByText("filler 59")).toBeVisible({ timeout: 30_000 });
    await erin.getByRole("button", { name: "Search messages" }).click();
    await find("crepes");
    await matches.first().getByRole("button").click();
    await expect(log(erin).locator(".message.focused")).toContainText("Crêpes at Anna's on Friday", { timeout: 30_000 });
    await expect(log(erin).locator(".message.focused")).toBeInViewport();

    // An index lost (or made by no earlier release) is made again from
    // the kept messages.
    await erin.evaluate(
      () =>
        new Promise<void>((resolve, reject) => {
          const deleting = indexedDB.deleteDatabase("moose-search");
          deleting.onsuccess = () => resolve();
          deleting.onerror = () => reject(deleting.error);
        }),
    );
    await erin.reload();
    await expect(log(erin).getByText("filler 59")).toBeVisible({ timeout: 30_000 });
    await erin.getByRole("button", { name: "Search messages" }).click();
    await expect
      .poll(
        async () => {
          await find("crepe");
          return matches.count();
        },
        { timeout: 30_000 },
      )
      .toBe(2);
    await search.getByRole("button", { name: "Close" }).click();

    // A message kept while the index missed it (an app from before search
    // ran, or one closed between the two writes) is found after the next
    // start.
    await keepBehindIndex(erin, "a waffle kept behind the index");
    await erin.reload();
    await expect(log(erin).getByText("filler 59")).toBeVisible({ timeout: 30_000 });
    await erin.getByRole("button", { name: "Search messages" }).click();
    await expect
      .poll(
        async () => {
          await find("waffle");
          return matches.count();
        },
        { timeout: 30_000 },
      )
      .toBe(1);
    await search.getByRole("button", { name: "Close" }).click();
    await context.close();
  } finally {
    await stop(server);
  }
});

/// What waits beside the account for the kept messages, sealed as it is: there
/// from its next save on.
const WAITING = "unkept@2";

/// What `moose`'s store holds, by key: whether each value is a
/// CryptoKey, and the lock record's fields.
function storeShape(page: Page) {
  return page.evaluate(
    () =>
      new Promise<{ keys: string[]; cryptoKeys: string[]; lock: string[] | null }>((done, fail) => {
        const request = indexedDB.open("moose");
        request.onerror = () => fail(request.error);
        request.onsuccess = () => {
          const db = request.result;
          const store = db.transaction("kv").objectStore("kv");
          const keys = store.getAllKeys();
          const values = store.getAll();
          values.onsuccess = () => {
            const names = (keys.result as IDBValidKey[]).map(String);
            const all = values.result as unknown[];
            const lock = all[names.indexOf("lock")] as Record<string, unknown> | undefined;
            const holdsKey = (v: unknown): boolean =>
              v instanceof CryptoKey || (typeof v === "object" && v !== null && Object.values(v).some(holdsKey));
            db.close();
            done({
              keys: names,
              cryptoKeys: names.filter((_, i) => holdsKey(all[i])),
              lock: lock ? Object.keys(lock).sort() : null,
            });
          };
          values.onerror = () => fail(values.error);
        };
      }),
  );
}

/// Makes the engine worker's first write of the re-sealed account fail,
/// once `__crashRekey` is set, as a tab closed right after a lock was
/// recorded would leave it.
const REKEY_CRASH = `
(() => {
  const put = IDBObjectStore.prototype.put;
  IDBObjectStore.prototype.put = function (value, key) {
    if (self.__crashRekey && key === "account@2") throw new Error("crashed while re-keying");
    return put.call(this, value, key);
  };
})();
`;

test("a device locked with a PIN opens only with it, keeps what it kept through a lock cut short, and holds no key a copy could use", async ({
  browser,
}) => {
  test.setTimeout(240_000);
  const port = PORT + 11;
  const domain = "l.localhost";
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_l`;
  freshDatabase(db);
  const server = await startServer(db, domain, port);
  try {
    const context = await browser.newContext();
    await context.route(
      (url) => url.host === domain,
      (route) => route.continue({ url: route.request().url().replace(`http://${domain}/`, `${origin}/`) }),
    );
    // The worker can be made to fail while re-keying, and to find the
    // server out of reach.
    let away: string[] = [];
    await context.route(ENGINE_WORKER, async (route) => {
      const response = await route.fetch({ url: route.request().url().replace(`//${domain}:`, "//127.0.0.1:") });
      const headers = { ...response.headers() };
      delete headers["content-encoding"];
      delete headers["content-length"];
      headers["cache-control"] = "no-store";
      await route.fulfill({
        status: response.status(),
        headers,
        body: `self.__away = ${JSON.stringify(away)};` + GATEWAY_CUT + REKEY_CRASH + (await response.text()),
      });
    });
    const page = await context.newPage();
    await page.goto(setupLink(db, domain, origin));
    await page.getByLabel("Community name").fill("Locksmiths");
    await page.getByLabel("What should people call you?").fill("Lou");
    const instead = page.getByRole("button", { name: "Use a password instead" });
    if (await instead.isVisible()) await instead.click();
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Locksmiths" })).toBeVisible({ timeout: 30_000 });
    await send(page, "kept before the lock");
    await expect(log(page).getByText("kept before the lock")).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => keptMessages(page), { timeout: 30_000 }).toBeGreaterThan(0);
    const keptBefore = await keptMessages(page);

    // A second tab, open from before the lock.
    const other = await context.newPage();
    await other.goto(origin);
    await expect(other.getByRole("heading", { name: "Locksmiths" })).toBeVisible({ timeout: 30_000 });
    // A third, out of reach of the server so it writes nothing: only the
    // broadcast tells it of the lock.
    away = [domain, "127.0.0.1"];
    const idle = await context.newPage();
    await idle.goto(origin);
    await expect(idle.getByRole("heading", { name: "Locksmiths" })).toBeVisible({ timeout: 30_000 });
    away = [];

    // Locking stops right after the lock is recorded.
    await gatewayOf(page).evaluate(() => ((globalThis as { __crashRekey?: boolean }).__crashRekey = true));
    await settingsOf(page, "Devices");
    const settings = page.getByRole("dialog", { name: "Settings" });
    await settings.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await settings.getByLabel("PIN or password").fill("12345");
    await settings.getByLabel("Again").fill("12345");
    await settings.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(settings.getByRole("alert")).toHaveText("Use at least 6 digits.");
    await settings.getByLabel("PIN or password").fill("482913");
    await settings.getByLabel("Again").fill("482913");
    await settings.getByRole("button", { name: "Lock", exact: true }).click();
    // The worker failing mid-way shows as the app failing.
    await expect(settings.getByRole("alert")).toBeVisible({ timeout: 30_000 });
    const cut = await storeShape(page);
    expect(cut.lock).toContain("rekeying");
    expect(cut.keys).toContain("account");
    // The tab opened before the lock, which no broadcast told, writes
    // nothing under the old key: its next save finds the lock changed. That
    // is the message's, unless one under way finds it sooner.
    await box(other)
      .fill("sent from the tab opened before the lock", { timeout: 5_000 })
      .then(() => box(other).press("Enter", { timeout: 5_000 }))
      .catch(() => undefined);
    await expect(other.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });

    // Reopened with the server out of reach: only the PIN opens it, and
    // what it kept is there, read from the device.
    away = [domain, "127.0.0.1"];
    await page.reload();
    await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    await screen(page, "lock-1-unlock");
    await page.getByLabel("Your PIN").fill("000000");
    await page.getByRole("button", { name: "Unlock" }).click();
    await expect(page.getByRole("alert")).toHaveText("That PIN isn't right.");
    const started = Date.now();
    await page.getByLabel("Your PIN").fill("482913");
    await page.getByRole("button", { name: "Unlock" }).click();
    await expect(page.getByRole("heading", { name: "Locksmiths" })).toBeVisible({ timeout: 30_000 });
    console.log(`unlocked with a PIN, re-keying finished, in ${Date.now() - started} ms`);
    // Finishing the lock tells the tab that wrote nothing, which reloads.
    await expect(idle.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    await expect(log(page).getByText("kept before the lock")).toBeVisible({ timeout: 30_000 });
    expect(await keptMessages(page)).toBe(keptBefore);
    // The browser keeps no key that opens anything, and nothing sealed
    // under the one it made.
    // What was queued beside the state joins it within moments.
    await expect.poll(async () => (await storeShape(page)).keys.filter((k) => k !== WAITING).sort()).toEqual(["account@2", "desk@2", "lock", "lock-auths@2", "recovery-copy", "signIn", "threadsLooked", "traces"]);
    const shape = await storeShape(page);
    expect(shape.cryptoKeys).toEqual([]);
    expect(shape.lock).not.toContain("rekeying");
    // Search finds what was kept before the lock: its index, sealed under
    // the key before, is made again under the new one.
    await page.getByRole("button", { name: "Search messages" }).click();
    const search = page.getByRole("dialog", { name: /^Search/ });
    await search.getByRole("searchbox", { name: "Search messages" }).fill("before lock");
    await expect(search.getByRole("list", { name: "Matches" }).getByRole("listitem")).toHaveText([/kept before the lock/], {
      timeout: 30_000,
    });
    await search.getByRole("button", { name: "Close" }).click();

    // Kept messages lost on their own (or never kept, by a build with
    // kept history off): the next unlock starts them again under the lock,
    // rather than taking them for another tab's and locking again.
    await page.evaluate(
      () =>
        new Promise<void>((done, fail) => {
          const deleting = indexedDB.deleteDatabase("moose-history");
          deleting.onsuccess = () => done();
          deleting.onerror = () => fail(deleting.error);
        }),
    );
    away = [];
    await page.reload();
    await page.getByLabel("Your PIN").fill("482913");
    await page.getByRole("button", { name: "Unlock" }).click();
    await expect(page.getByRole("heading", { name: "Locksmiths" })).toBeVisible({ timeout: 30_000 });
    await send(page, "kept after the history went");
    await expect(log(page).getByText("kept after the history went")).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => keptMessages(page), { timeout: 30_000 }).toBeGreaterThan(0);
    await expect(page.getByRole("heading", { name: "This device is locked" })).toBeHidden();

    // The tab opened before the lock reloads to the unlock screen; there,
    // a forgotten PIN erases the device, which then signs in afresh.
    await expect(other.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    await page.close();
    await other.getByRole("button", { name: "Forgot your PIN?" }).click();
    await expect(other.getByRole("heading", { name: "Erase this device?" })).toBeVisible();
    await screen(other, "lock-2-erase");
    // Erasing is offered only once the home is seen to have the account.
    const erase = other.getByRole("button", { name: "Erase and sign in again" });
    await other.getByLabel("Your name here").fill("nobody");
    await other.getByRole("button", { name: "Look for my account" }).click();
    await expect(other.getByRole("alert")).toContainText("no account named nobody");
    await expect(erase).toHaveCount(0);
    // A server set up anew never has it: they aren't shut out for good.
    await other.getByRole("button", { name: "Erase it all the same…" }).click();
    await expect(other.getByRole("button", { name: "Erase it for good" })).toBeVisible();
    await expect(other.getByText("it is gone for good")).toBeVisible();
    await other.getByRole("button", { name: "Keep it" }).click();
    await other.getByRole("button", { name: "Try another name" }).click();
    await other.getByLabel("Your name here").fill("lou");
    await other.getByRole("button", { name: "Look for my account" }).click();
    await erase.click();
    await expect(other.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    // Nothing but which sign-in the next one is.
    expect((await storeShape(other)).keys.filter((k) => k !== "key")).toEqual(["signIn"]);
    expect(await keptMessages(other)).toBe(0);
    await context.close();
  } finally {
    await stop(server);
  }
});

test("a device's lock changes or turns off only with its current PIN, and what it keeps stays readable", async ({ browser }) => {
  test.setTimeout(240_000);
  const port = PORT + 12;
  const domain = "m.localhost";
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_m`;
  freshDatabase(db);
  const server = await startServer(db, domain, port);
  try {
    const context = await browser.newContext();
    await context.route(
      (url) => url.host === domain,
      (route) => route.continue({ url: route.request().url().replace(`http://${domain}/`, `${origin}/`) }),
    );
    await context.route(ENGINE_WORKER, async (route) => {
      const response = await route.fetch({ url: route.request().url().replace(`//${domain}:`, "//127.0.0.1:") });
      const headers = { ...response.headers() };
      delete headers["content-encoding"];
      delete headers["content-length"];
      headers["cache-control"] = "no-store";
      await route.fulfill({ status: response.status(), headers, body: REKEY_CRASH + (await response.text()) });
    });
    const page = await context.newPage();
    // The page's clock can be moved on, for the idle lock.
    await page.clock.install();
    await page.goto(setupLink(db, domain, origin));
    await page.getByLabel("Community name").fill("Keyholders");
    await page.getByLabel("What should people call you?").fill("Kit");
    const instead = page.getByRole("button", { name: "Use a password instead" });
    if (await instead.isVisible()) await instead.click();
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });
    await send(page, "still here");
    await expect(log(page).getByText("still here")).toBeVisible({ timeout: 30_000 });

    const settings = page.getByRole("dialog", { name: "Settings" });
    const openSettings = () => settingsOf(page, "Devices");
    const unlock = async (pin: string) => {
      await page.reload();
      await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
      await page.getByLabel(/^Your (PIN|password)$/).fill(pin);
      await page.getByRole("button", { name: "Unlock" }).click();
      await expect(page.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });
    };
    // A first lock cut short, then turned off in the same tab: the device
    // opens with no prompt, with its account and what it kept.
    const engine = () => page.workers().find((w) => ENGINE_WORKER.test(w.url()))!;
    await engine().evaluate(() => ((globalThis as { __crashRekey?: boolean }).__crashRekey = true));
    await openSettings();
    await settings.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await settings.getByLabel("PIN or password").fill("112233");
    await settings.getByLabel("Again").fill("112233");
    await settings.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(settings.getByRole("alert")).toBeVisible({ timeout: 30_000 });
    await engine().evaluate(() => ((globalThis as { __crashRekey?: boolean }).__crashRekey = false));
    await settings.getByRole("button", { name: "Close" }).click();
    await openSettings();
    await settings.getByRole("button", { name: "Turn off the lock…" }).click();
    await settings.getByLabel("Current PIN or password").fill("112233");
    await settings.getByRole("button", { name: "Turn off", exact: true }).click();
    await expect(settings.getByRole("button", { name: "Lock with a PIN or password…" })).toBeVisible({ timeout: 30_000 });
    // The tab that finished sealing what it kept under the new key finds
    // it by search too: its index is made again under that key.
    await settings.getByRole("button", { name: "Close" }).click();
    await page.getByRole("button", { name: "Search messages" }).click();
    const search = page.getByRole("dialog", { name: /^Search/ });
    await search.getByRole("searchbox", { name: "Search messages" }).fill("still");
    await expect(search.getByRole("list", { name: "Matches" }).getByRole("listitem")).toHaveText([/still here/], {
      timeout: 30_000,
    });
    await search.getByRole("button", { name: "Close" }).click();
    await dialogGone(page);
    await page.reload();
    await expect(page.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });
    await expect(log(page).getByText("still here")).toBeVisible({ timeout: 30_000 });

    await openSettings();
    await settings.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await settings.getByLabel("PIN or password").fill("246810");
    await settings.getByLabel("Again").fill("246810");
    await settings.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(settings.getByRole("button", { name: "Change PIN or password…" })).toBeVisible({ timeout: 30_000 });

    // A wrong current PIN changes nothing.
    await settings.getByRole("button", { name: "Change PIN or password…" }).click();
    await settings.getByLabel("Current PIN or password").fill("135791");
    await settings.getByLabel("New PIN or password").fill("a longer passphrase");
    await settings.getByLabel("Again").fill("a longer passphrase");
    await settings.getByRole("button", { name: "Change", exact: true }).click();
    await expect(settings.getByRole("alert")).toHaveText("That isn't your current PIN or password.");
    await screen(page, "lock-3-change");
    await unlock("246810");

    // Another tab, open while the PIN changes, reloads to the unlock
    // screen rather than offering the lock it read before.
    const other = await context.newPage();
    await other.goto(origin);
    await other.getByLabel("Your PIN").fill("246810");
    await other.getByRole("button", { name: "Unlock" }).click();
    await expect(other.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });

    // The right one changes it: the old PIN opens nothing.
    await openSettings();
    await settings.getByRole("button", { name: "Change PIN or password…" }).click();
    await settings.getByLabel("Current PIN or password").fill("246810");
    await settings.getByLabel("New PIN or password").fill("a longer passphrase");
    await settings.getByLabel("Again").fill("a longer passphrase");
    await settings.getByRole("button", { name: "Change", exact: true }).click();
    await expect(settings.getByRole("button", { name: "Turn off the lock…" })).toBeVisible({ timeout: 30_000 });
    await expect(other.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    await other.close();
    await page.reload();
    await page.getByLabel("Your password").fill("246810");
    await page.getByRole("button", { name: "Unlock" }).click();
    await expect(page.getByRole("alert")).toHaveText("That password isn't right.");
    await page.getByLabel("Your password").fill("a longer passphrase");
    await page.getByRole("button", { name: "Unlock" }).click();
    await expect(page.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });

    // Turned off, it opens with no prompt, with what it kept; set again,
    // it asks once more.
    await openSettings();
    await settings.getByRole("button", { name: "Turn off the lock…" }).click();
    await settings.getByLabel("Current PIN or password").fill("a longer passphrase");
    await settings.getByRole("button", { name: "Turn off", exact: true }).click();
    await expect(settings.getByRole("button", { name: "Lock with a PIN or password…" })).toBeVisible({ timeout: 30_000 });
    await page.reload();
    await expect(page.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });
    await expect(log(page).getByText("still here")).toBeVisible({ timeout: 30_000 });
    await openSettings();
    await settings.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await settings.getByLabel("PIN or password").fill("975310");
    await settings.getByLabel("Again").fill("975310");
    await settings.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(settings.getByRole("button", { name: "Change PIN or password…" })).toBeVisible({ timeout: 30_000 });
    await unlock("975310");
    await expect(log(page).getByText("still here")).toBeVisible({ timeout: 30_000 });

    // An hour without input locks it again (the default); 15 minutes
    // once chosen.
    await page.clock.fastForward("59:00");
    await expect(page.getByRole("heading", { name: "Keyholders" })).toBeVisible();
    await page.clock.fastForward("01:30");
    await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    await page.getByLabel("Your PIN").fill("975310");
    await page.getByRole("button", { name: "Unlock" }).click();
    await expect(page.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });
    await openSettings();
    await settings.getByLabel("Lock again after").selectOption("15");
    await screen(page, "lock-4-settings");
    await settings.getByRole("button", { name: "Close" }).click();
    await page.clock.fastForward("16:00");
    await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    await context.close();
  } finally {
    await stop(server);
  }
});

const NO_BROADCAST = `self.BroadcastChannel = class { postMessage() {} close() {} };\n`;

for (const action of ["turn off", "idle"]) test(`a tab that missed a PIN change after its first lock was cut short can't undo it (${action})`, async ({ browser }) => {
  test.setTimeout(240_000);
  const port = PORT + 12;
  const domain = "m.localhost";
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_m`;
  freshDatabase(db);
  const server = await startServer(db, domain, port);
  try {
    const context = await browser.newContext();
    await context.route(
      (url) => url.host === domain,
      (route) => route.continue({ url: route.request().url().replace(`http://${domain}/`, `${origin}/`) }),
    );
    let fetched = 0;
    await context.route(ENGINE_WORKER, async (route) => {
      const response = await route.fetch({ url: route.request().url().replace(`//${domain}:`, "//127.0.0.1:") });
      const headers = { ...response.headers() };
      delete headers["content-encoding"];
      delete headers["content-length"];
      headers["cache-control"] = "no-store";
      // The first tab's worker hears no broadcast, as when one hasn't arrived yet.
      const prefix = (fetched++ === 0 ? NO_BROADCAST : "") + REKEY_CRASH;
      await route.fulfill({ status: response.status(), headers, body: prefix + (await response.text()) });
    });
    const page = await context.newPage();
    await page.goto(setupLink(db, domain, origin));
    await page.getByLabel("Community name").fill("Keyholders");
    await page.getByLabel("What should people call you?").fill("Kit");
    const instead = page.getByRole("button", { name: "Use a password instead" });
    if (await instead.isVisible()) await instead.click();
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });
    const settings = page.getByRole("dialog", { name: "Settings" });
    const engine = () => page.workers().find((w) => ENGINE_WORKER.test(w.url()))!;
    await engine().evaluate(() => ((globalThis as { __crashRekey?: boolean }).__crashRekey = true));
    await settingsOf(page, "Devices");
    await settings.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await settings.getByLabel("PIN or password").fill("112233");
    await settings.getByLabel("Again").fill("112233");
    await settings.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(settings.getByRole("alert")).toBeVisible({ timeout: 30_000 });
    await engine().evaluate(() => ((globalThis as { __crashRekey?: boolean }).__crashRekey = false));
    await settings.getByRole("button", { name: "Close" }).click();

    // Another tab, which the first doesn't hear from, changes the PIN.
    const other = await context.newPage();
    await other.goto(origin);
    await other.getByLabel("Your PIN").fill("112233");
    await other.getByRole("button", { name: "Unlock" }).click();
    await expect(other.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });
    const s2 = other.getByRole("dialog", { name: "Settings" });
    await settingsOf(other, "Devices");
    await s2.getByRole("button", { name: "Change PIN or password…" }).click();
    await s2.getByLabel("Current PIN or password").fill("112233");
    await s2.getByLabel("New PIN or password").fill("998877");
    await s2.getByLabel("Again").fill("998877");
    await s2.getByRole("button", { name: "Change", exact: true }).click();
    await expect(s2.getByRole("button", { name: "Turn off the lock…" })).toBeVisible({ timeout: 30_000 });

    // The first tab, with the old PIN or none, changes nothing and reloads.
    await settingsOf(page, "Devices");
    if (action === "idle") {
      await settings.getByLabel("Lock again after").selectOption("15");
    } else {
      await settings.getByRole("button", { name: "Turn off the lock…" }).click();
      await settings.getByLabel("Current PIN or password").fill("112233");
      await settings.getByRole("button", { name: "Turn off", exact: true }).click();
    }
    await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });

    await other.reload();
    await expect(other.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    await other.getByLabel("Your PIN").fill("998877");
    await other.getByRole("button", { name: "Unlock" }).click();
    await expect(other.getByRole("heading", { name: "Keyholders" })).toBeVisible({ timeout: 30_000 });
  } finally {
    await stop(server);
  }
});

test("a device locked with a passkey opens with it, takes a PIN beside it, and drops the passkey only with the PIN", async ({ browser }) => {
  test.setTimeout(240_000);
  const port = PORT + 13;
  const domain = "n.localhost";
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_n`;
  freshDatabase(db);
  const server = await startServer(db, domain, port);
  try {
    const { context, page } = await person(browser);
    await context.route(
      (url) => url.host === domain,
      (route) => route.continue({ url: route.request().url().replace(`http://${domain}/`, `${origin}/`) }),
    );
    await page.goto(setupLink(db, domain, origin));
    await page.getByLabel("Community name").fill("Gatehouse");
    await page.getByLabel("What should people call you?").fill("Gus");
    const instead = page.getByRole("button", { name: "Use a password instead" });
    if (await instead.isVisible()) await instead.click();
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Gatehouse" })).toBeVisible({ timeout: 30_000 });
    await send(page, "behind the gate");
    await expect(log(page).getByText("behind the gate")).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => keptMessages(page), { timeout: 30_000 }).toBeGreaterThan(0);

    const settings = page.getByRole("dialog", { name: "Settings" });
    const openSettings = () => settingsOf(page, "Devices");
    const reopened = async () => {
      await page.reload();
      await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    };
    const opened = async () => {
      await expect(page.getByRole("heading", { name: "Gatehouse" })).toBeVisible({ timeout: 30_000 });
      await expect(log(page).getByText("behind the gate")).toBeVisible({ timeout: 30_000 });
    };

    // A passkey alone locks the device; no PIN is asked for or offered.
    await openSettings();
    await settings.getByRole("button", { name: "Lock with a passkey…" }).click();
    await settings.getByRole("button", { name: "Lock with a passkey", exact: true }).click();
    await expect(settings.getByText("This device is locked with a passkey.")).toBeVisible({ timeout: 30_000 });
    await expect.poll(async () => (await storeShape(page)).keys.filter((k) => k !== WAITING).sort()).toEqual(["account@2", "desk@2", "lock", "lock-auths@2", "recovery-copy", "signIn", "traces"]);
    expect((await storeShape(page)).cryptoKeys).toEqual([]);
    await reopened();
    await expect(page.getByLabel(/^Your (PIN|password)$/)).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Lost your passkey?" })).toBeVisible();
    await screen(page, "lock-4-passkey");
    await page.getByRole("button", { name: "Unlock with your passkey" }).click();
    await opened();

    // A PIN beside it, proven by the passkey; the passkey stays first.
    await openSettings();
    await settings.getByRole("button", { name: "Add a PIN or password…" }).click();
    await settings.getByLabel("PIN or password").fill("246810");
    await settings.getByLabel("Again").fill("246810");
    await settings.getByRole("button", { name: "Add", exact: true }).click();
    await expect(settings.getByText(/locked with a passkey, with your PIN or password as the other way in/)).toBeVisible({
      timeout: 30_000,
    });
    await reopened();
    await page.getByRole("button", { name: "Unlock with your passkey" }).click();
    await opened();
    await reopened();
    await page.getByRole("button", { name: "Use your PIN instead" }).click();
    await page.getByLabel("Your PIN").fill("000000");
    await page.getByRole("button", { name: "Unlock", exact: true }).click();
    await expect(page.getByRole("alert")).toHaveText("That PIN isn't right.");
    await page.getByLabel("Your PIN").fill("246810");
    await page.getByRole("button", { name: "Unlock", exact: true }).click();
    await opened();

    // With both set, the passkey can prove a change of the PIN.
    await openSettings();
    await settings.getByRole("button", { name: "Change PIN or password…" }).click();
    await settings.getByRole("button", { name: "Use your passkey instead" }).click();
    await settings.getByLabel("New PIN or password").fill("112358");
    await settings.getByLabel("Again").fill("112358");
    await settings.getByRole("button", { name: "Change", exact: true }).click();
    await expect(settings.getByRole("button", { name: "Remove the passkey…" })).toBeVisible({ timeout: 30_000 });
    await settings.getByRole("button", { name: "Close" }).click();

    // Dropping the passkey takes the PIN; a wrong one changes nothing.
    await openSettings();
    await settings.getByRole("button", { name: "Remove the passkey…" }).click();
    await settings.getByLabel("Current PIN or password").fill("135791");
    await settings.getByRole("button", { name: "Remove", exact: true }).click();
    await expect(settings.getByRole("alert")).toHaveText("That isn't your current PIN or password.");
    await settings.getByLabel("Current PIN or password").fill("112358");
    await settings.getByRole("button", { name: "Remove", exact: true }).click();
    await expect(settings.getByText("This device is locked with a PIN or password.")).toBeVisible({ timeout: 30_000 });
    await reopened();
    await expect(page.getByRole("button", { name: "Unlock with your passkey" })).toHaveCount(0);
    await page.getByLabel("Your PIN").fill("112358");
    await page.getByRole("button", { name: "Unlock", exact: true }).click();
    await opened();
    expect((await storeShape(page)).cryptoKeys).toEqual([]);
    await context.close();
  } finally {
    await stop(server);
  }
});

test("a picture that waits for slow mode arrives whole though the app was closed and the message refused, and one taken back goes without its place", async ({ browser }) => {
  // Three times slow mode's shortest wait but one.
  test.setTimeout(420_000);
  const club = await namesake(8, "g");
  const [ada, ben] = [(await person(browser)).page, (await person(browser)).page];
  try {
    await enters(ada, setupLink(club.db, "localhost", club.origin), "Garden club", "Ada");
    const invite = await inviteFrom(ada);
    await ada.getByRole("button", { name: "Community settings" }).click();
    await ada.getByRole("button", { name: "Moderation", exact: true }).click();
    await ada.getByRole("button", { name: "New rule…" }).click();
    await ada.getByLabel("Rule name").fill("No swearing");
    await ada.getByLabel("Words and phrases, one per line").fill("darn");
    await ada.getByRole("button", { name: "Create rule" }).click();
    await expect(ada.getByText("No swearing")).toBeVisible();
    await ada.getByRole("button", { name: "Close" }).click();
    await ada.getByRole("button", { name: "Edit #general" }).click();
    await ada.getByLabel("Slow mode").selectOption({ label: "1 minute" });
    await ada.getByRole("button", { name: "Save" }).click();
    await ada.getByRole("button", { name: "Close" }).click();
    await enters(ben, invite, "Garden club", "Ben");
    await expect(ben.getByText("Slow mode is on: one message every 1 minute.")).toBeVisible({ timeout: 60_000 });
    await send(ben, "hello garden");
    await expect(log(ada).getByText("hello garden")).toBeVisible({ timeout: 60_000 });

    const picture = noisy(500, 400);
    expect(picture.length).toBeGreaterThan(500_000);
    const row = (text: string) => log(ben).getByRole("article").filter({ hasText: text });
    const add = (buffer: Buffer) => ben.locator('form input[type="file"]').setInputFiles({ name: "trip.png", mimeType: "image/png", buffer });
    const chips = ben.getByRole("list", { name: "Files to send" });
    /// What Ada saves of the picture in `text`.
    const saved = async (text: string) => {
      await log(ada).getByRole("article").filter({ hasText: text }).getByRole("button", { name: "Open photo.png" }).click({ timeout: 90_000 });
      const kept = ada.waitForEvent("download");
      await ada.getByRole("dialog").getByRole("button", { name: "Download" }).click();
      const bytes = readFileSync((await (await kept).path())!);
      await ada.keyboard.press("Escape");
      return bytes;
    };
    await add(picture);
    await expect(chips.getByText("photo.png")).toBeVisible();
    await send(ben, "darn good tomatoes");
    await expect(row("darn good tomatoes").getByText(/^Slow mode: goes in \d+ seconds$/)).toBeVisible({ timeout: 30_000 });
    // Once that is kept, it still waits where the app is opened again.
    await ben.waitForTimeout(1_000);
    await ben.reload();
    await expect(row("darn good tomatoes").getByText(/^Slow mode: goes in \d+ seconds$/)).toBeVisible({ timeout: 40_000 });
    // As it may go, the rule refuses it. That lasts, and says nothing of its file.
    await expect(row("darn good tomatoes").getByText("Not sent", { exact: true })).toBeVisible({ timeout: 90_000 });
    await ben.reload();
    await expect(row("darn good tomatoes").getByText("Not sent", { exact: true })).toBeVisible({ timeout: 60_000 });
    await ada.getByRole("button", { name: "Community settings" }).click();
    await ada.getByRole("button", { name: "Moderation", exact: true }).click();
    await ada.getByRole("button", { name: "Delete rule No swearing" }).click();
    await agree(ada);
    await ada.getByRole("button", { name: "Close" }).click();
    await expect(async () => {
      const again = row("darn good tomatoes").getByRole("button", { name: "Try again" });
      if (await again.isVisible()) await again.press("Enter");
      await expect(log(ada).getByText("darn good tomatoes")).toBeVisible({ timeout: 5_000 });
    }).toPass({ timeout: 60_000 });
    expect((await saved("darn good tomatoes")).equals(picture)).toBe(true);

    // To go with its place at first, and taken back.
    const placed = Buffer.concat([picture, Buffer.from("GPS 52.3702N")]);
    const hidden = ben.getByRole("checkbox", { name: /^Remove hidden data/ });
    await add(placed);
    await hidden.uncheck();
    await send(ben, "the beans");
    await expect(row("the beans").getByText(/^Slow mode: goes in/)).toBeVisible({ timeout: 30_000 });
    await row("the beans").getByRole("button", { name: "Take back" }).press("Enter");
    await expect(box(ben)).toHaveValue("the beans");
    await expect(chips.getByText("photo.png")).toBeVisible();
    await expect(hidden).toBeChecked();
    await box(ben).press("Enter");
    expect((await saved("the beans")).equals(picture)).toBe(true);
  } finally {
    await ben.context().close();
    await ada.context().close();
    await stop(club.server);
  }
});

test("moderators set automod and slow mode, members report a message, and moderators act on the report", async ({ browser }) => {
  // A server of its own, so its rules hold back no other test's messages.
  const portG = PORT + 8;
  const domainG = "g.localhost";
  const originG = `http://${domainG}:${portG}`;
  const dbG = `${DB}_g`;
  freshDatabase(dbG);
  const server = await startServer(dbG, domainG, portG);
  try {
    const ada = (await person(browser)).page;
    await ada.goto(setupLink(dbG, domainG, originG));
    await ada.getByLabel("Community name").fill("Garden club");
    await ada.getByLabel("What should people call you?").fill("Ada");
    await ada.getByRole("button", { name: "Use a passkey instead" }).click();
    await ada.getByRole("button", { name: "Create community" }).click();
    await expect(ada.getByRole("heading", { name: "Garden club" })).toBeVisible({ timeout: 30_000 });
    await ada.getByRole("button", { name: "Invite people" }).click();
    const invite = await ada.getByLabel("Community invite link").inputValue();
    await ada.getByRole("button", { name: "Close" }).click();
    await expect(log(ada).getByText("Say hello!")).toBeVisible({ timeout: 30_000 });

    const ben = (await person(browser)).page;
    await ben.goto(invite);
    await ben.getByLabel("What should people call you?").fill("Ben");
    await ben.getByRole("button", { name: "Use a passkey instead" }).click();
    // A first message brings the channels' sealed names to whoever joins.
    await send(ada, "welcome to the garden");
    await expect(log(ada).getByText("welcome to the garden")).toBeVisible({ timeout: 30_000 });
    await ben.getByRole("button", { name: "Join Garden club" }).click();
    await expect(log(ben).getByText("welcome to the garden")).toBeVisible({ timeout: 60_000 });

    // Ada adds a rule and turns slow mode on in #general.
    await ada.getByRole("button", { name: "Community settings" }).click();
    await ada.getByRole("button", { name: "Moderation", exact: true }).click();
    await ada.getByRole("button", { name: "New rule…" }).click();
    await ada.getByLabel("Rule name").fill("No swearing");
    await ada.getByLabel("Words and phrases, one per line").fill("darn");
    await ada.getByRole("button", { name: "Create rule" }).click();
    await expect(ada.getByText("No swearing")).toBeVisible();
    await screen(ada, "moderation-settings");
    await ada.getByRole("button", { name: "Close" }).click();
    await ada.getByRole("button", { name: "Edit #general" }).click();
    await ada.getByLabel("Slow mode").selectOption({ label: "1 minute" });
    await ada.getByRole("button", { name: "Save" }).click();
    await ada.getByRole("button", { name: "Close" }).click();

    // Ben's app refuses the text the rule matches, then holds him to slow mode.
    await expect(ben.getByText("Slow mode is on: one message every 1 minute.")).toBeVisible({ timeout: 30_000 });
    await send(ben, "oh darn");
    await expect(ben.getByText('it matches this server\'s rule "No swearing"')).toBeVisible();
    // What he wrote stays his, after a reload too, until he removes it.
    const refused = log(ben).locator(".message.failed", { hasText: "oh darn" });
    await expect(refused).toContainText("Not sent");
    await ben.reload();
    await expect(refused).toContainText("Not sent", { timeout: 60_000 });
    await refused.getByRole("button", { name: "Remove" }).click();
    await expect(refused).toHaveCount(0);
    await send(ben, "the tomatoes are in");
    await expect(log(ada).getByText("the tomatoes are in")).toBeVisible({ timeout: 30_000 });
    await expect(ben.getByText(/^Slow mode: your next message goes in \d+ seconds\.$/)).toBeVisible();
    // The next one waits for its time, or for slow mode to end.
    await send(ben, "and the beans");
    await expect(log(ben).locator(".message.pending", { hasText: "and the beans" })).toContainText(/Slow mode: goes in \d+ seconds/);
    await expect(log(ada).getByText("and the beans")).toHaveCount(0);

    // Ada reports a message Ben edited; she sees the edit as he wrote it,
    // and deleting it from the report deletes the message.
    await ada.getByRole("button", { name: "Edit #general" }).click();
    await ada.getByLabel("Slow mode").selectOption({ label: "Off" });
    await ada.getByRole("button", { name: "Save" }).click();
    await ada.getByRole("button", { name: "Close" }).click();
    await expect(ben.getByText(/^Slow mode: your next message/)).toHaveCount(0, { timeout: 30_000 });
    await expect(log(ada).getByText("and the beans")).toBeVisible({ timeout: 30_000 });
    await send(ben, "buy my seeds");
    const benBox = ben.getByRole("textbox", { name: "Message #general" });
    await expect(log(ben).getByText("buy my seeds")).toBeVisible({ timeout: 30_000 });
    // What the rule refused stays, as not sent.
    await expect(ben.locator(".message.pending:not(.failed)")).toHaveCount(0, { timeout: 30_000 });
    await benBox.press("ArrowUp");
    const editing = ben.getByRole("textbox", { name: "Edit your message" });
    await expect(editing).toHaveValue("buy my seeds");
    await editing.fill("buy my seeds at seeds.example");
    await editing.press("Enter");
    const said = log(ada).locator(".message", { hasText: "buy my seeds at seeds.example" });
    await expect(said.getByText("(edited)")).toBeVisible({ timeout: 30_000 });
    await said.hover();
    await said.getByRole("button", { name: "Report message" }).click();
    const dialog = ada.getByRole("dialog", { name: "Report message" });
    await expect(dialog.getByText("Moderators will see this message and your reason, but not who reported it.")).toBeVisible();
    await dialog.getByLabel("Anything moderators should know (optional)").fill("posted in every channel");
    await screen(ada, "report-dialog");
    await dialog.getByRole("button", { name: "Send report" }).click();
    await expect(ada.getByText("Reported to the moderators.")).toBeVisible({ timeout: 30_000 });

    await expect(ada.getByRole("button", { name: "Reports (1)" })).toBeVisible({ timeout: 30_000 });
    await ada.getByRole("button", { name: "Reports (1)" }).click();
    const reports = ada.getByRole("dialog", { name: "Reports" });
    await expect(reports.getByText("buy my seeds at seeds.example")).toBeVisible();
    await expect(reports.getByText("posted in every channel")).toBeVisible();
    await expect(reports.getByText("This is an edit: deleting it deletes the message it changed too.")).toBeVisible();
    await screen(ada, "reports");
    await reports.getByRole("button", { name: "Delete message" }).click();
    await agree(ada);
    await expect(log(ben).getByText("buy my seeds")).toHaveCount(0, { timeout: 30_000 });
    // Deleting the message closed its report.
    await reports.getByRole("button", { name: "Close", exact: true }).click();
    await ada.getByRole("button", { name: /^Reports/ }).click();
    await expect(reports.getByText("No open reports.")).toBeVisible({ timeout: 30_000 });
    await reports.getByRole("button", { name: "Close", exact: true }).click();

    // A forum post a rule added later holds by its title stays held after
    // its author edits only the body.
    await ada.getByRole("button", { name: "Create channel", exact: true }).click();
    await ada.getByRole("radio", { name: "Forum" }).check();
    await ada.getByLabel("Channel name").fill("ideas");
    await ada.getByRole("button", { name: "Create channel" }).last().click();
    const forum = (page: Page) => page.getByRole("button", { name: /^ideas \(forum\)(\W+unread)?$/ });
    const posts = (page: Page) => page.getByRole("list", { name: "Posts in ideas" });
    await forum(ben).click({ timeout: 30_000 });
    await ben.getByRole("textbox", { name: "Post title" }).fill("Seed swap");
    await ben.getByRole("textbox", { name: "New post" }).fill("bring yours");
    await ben.getByRole("textbox", { name: "New post" }).press("Enter");
    await expect(posts(ben).getByRole("button", { name: /Seed swap/ })).toBeVisible({ timeout: 30_000 });
    // A post refused keeps its title and its text.
    await ben.getByRole("textbox", { name: "Post title" }).fill("Darn frost");
    await ben.getByRole("textbox", { name: "New post" }).fill("every bean is gone");
    await ben.getByRole("textbox", { name: "New post" }).press("Enter");
    const unsent = posts(ben).getByRole("listitem").filter({ hasText: "Not sent" });
    await expect(unsent).toContainText(/Darn frost.*every bean is gone/);
    await expect(unsent.getByRole("button", { name: "Try again" })).toBeVisible();
    await unsent.getByRole("button", { name: "Remove" }).click();
    await expect(unsent).toHaveCount(0);
    await ada.getByRole("button", { name: "Community settings" }).click();
    await ada.getByRole("button", { name: "Moderation", exact: true }).click();
    await ada.getByRole("button", { name: "New rule…" }).click();
    await ada.getByLabel("Rule name").fill("No swaps");
    await ada.getByLabel("Words and phrases, one per line").fill("swap");
    await ada.getByRole("button", { name: "Create rule" }).click();
    await ada.getByRole("button", { name: "Close" }).click();
    await expect(posts(ben).getByText("Hidden post")).toBeVisible({ timeout: 30_000 });
    await posts(ben).getByRole("button", { name: /Hidden post/ }).click();
    const reply = ben.getByRole("textbox", { name: "Reply in thread" });
    await reply.press("ArrowUp");
    const rewriting = ben.getByRole("textbox", { name: "Edit your message" });
    await expect(rewriting).toHaveValue("bring yours");
    await rewriting.fill("bring your seeds");
    await rewriting.press("Enter");
    // An edit says the title too, which the rule takes.
    await expect(ben.getByText(/matches this server's rule "No swaps"/).first()).toBeVisible();
    await forum(ada).click();
    await expect(posts(ada).getByText("bring yours")).toBeVisible({ timeout: 30_000 });
    await expect(posts(ada).getByText("bring your seeds")).toHaveCount(0);
    await ben.reload();
    await forum(ben).click({ timeout: 60_000 });
    await expect(posts(ben).getByText("Hidden post")).toBeVisible({ timeout: 30_000 });
    await expect(posts(ben).getByText("Seed swap")).toHaveCount(0);
    for (const page of [ada, ben]) await page.getByRole("button", { name: "general", exact: true }).click();

    // A rule added later hides Ben's earlier message once opened again, and
    // only a moderator may show it. A 10-minute wait holds Ben back, who
    // joined minutes ago, and says until when.
    await ada.getByRole("button", { name: "Community settings" }).click();
    await ada.getByRole("button", { name: "Moderation", exact: true }).click();
    await ada.getByRole("button", { name: "New rule…" }).click();
    await ada.getByLabel("Rule name").fill("No tomatoes");
    await ada.getByLabel("Words and phrases, one per line").fill("tomatoes");
    await ada.getByRole("button", { name: "Create rule" }).click();
    await ada.getByLabel("Wait 10 minutes").check();
    await ada.getByRole("button", { name: "Close" }).click();
    await expect(ben.getByPlaceholder(/^You can send here in \d+ minutes?\.$/)).toBeVisible({ timeout: 30_000 });
    const hidden = 'Hidden by this server\'s rule "No tomatoes".';
    await ben.reload();
    await expect(log(ben).getByText(hidden)).toBeVisible({ timeout: 60_000 });
    await expect(log(ben).getByRole("button", { name: "Show" })).toHaveCount(0);
    // Nor does search show him what the rule hides.
    await ben.getByRole("button", { name: "Search messages" }).click();
    const benSearch = ben.getByRole("dialog", { name: "Search Garden club" });
    await benSearch.getByRole("searchbox", { name: "Search messages" }).fill("tomatoes");
    await expect(benSearch.getByRole("status")).toContainText("Nothing found here since", { timeout: 30_000 });
    await benSearch.getByRole("button", { name: "Close" }).click();
    await ada.reload();
    await log(ada).locator(".message", { hasText: hidden }).getByRole("button", { name: "Show" }).click({ timeout: 60_000 });
    await expect(log(ada).getByText("the tomatoes are in")).toBeVisible();
  } finally {
    await stop(server);
  }
});

test("a device with remote wipe unlocks through its home, counts wrong tries there, and opens nothing once the home drops its share", async ({
  browser,
}) => {
  test.setTimeout(300_000);
  const port = PORT + 14;
  const domain = "p.localhost";
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_p`;
  freshDatabase(db);
  const server = await startServer(db, domain, port);
  const shares = () =>
    Number(execFileSync("psql", [databaseUrl(db), "-tAc", "SELECT count(*) FROM device_locks"]).toString().trim());
  try {
    const { context, page } = await person(browser);
    await context.route(
      (url) => url.host === domain,
      (route) => route.continue({ url: route.request().url().replace(`http://${domain}/`, `${origin}/`) }),
    );
    const asked: string[] = [];
    page.on("request", (r) => {
      if (r.url().includes("/v1/device-lock/open")) asked.push(r.url());
    });
    await page.goto(setupLink(db, domain, origin));
    await page.getByLabel("Community name").fill("Strongroom");
    await page.getByLabel("What should people call you?").fill("Rae");
    const instead = page.getByRole("button", { name: "Use a password instead" });
    if (await instead.isVisible()) await instead.click();
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Strongroom" })).toBeVisible({ timeout: 30_000 });
    await send(page, "in the vault");
    await expect(log(page).getByText("in the vault")).toBeVisible({ timeout: 30_000 });

    const settings = page.getByRole("dialog", { name: "Settings" });
    const openSettings = () => settingsOf(page, "Devices");
    const locked = async () => {
      await dialogGone(page);
      await page.reload();
      await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    };
    const tryPin = (pin: string) =>
      page
        .getByLabel("Your PIN")
        .fill(pin)
        .then(() => page.getByRole("button", { name: "Unlock" }).click());
    const opened = async () => {
      await expect(page.getByRole("heading", { name: "Strongroom" })).toBeVisible({ timeout: 30_000 });
      await expect(log(page).getByText("in the vault")).toBeVisible({ timeout: 30_000 });
    };

    // Remote wipe needs a lock; with a PIN it turns on with that PIN.
    await openSettings();
    await expect(settings.getByRole("button", { name: "Turn on remote wipe…" })).toHaveCount(0);
    await settings.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await settings.getByLabel("PIN or password").fill("246810");
    await settings.getByLabel("Again").fill("246810");
    await settings.getByRole("button", { name: "Lock", exact: true }).click();
    await settings.getByRole("button", { name: "Turn on remote wipe…" }).click();
    await settings.getByLabel("Current PIN or password").fill("135791");
    await settings.getByRole("button", { name: "Turn on remote wipe", exact: true }).click();
    await expect(settings.getByRole("alert")).toHaveText("That isn't your current PIN or password.");
    expect(shares()).toBe(0);
    await settings.getByLabel("Current PIN or password").fill("246810");
    await settings.getByRole("button", { name: "Turn on remote wipe", exact: true }).click();
    await expect(settings.getByRole("button", { name: "Turn off remote wipe…" })).toBeVisible({ timeout: 30_000 });
    expect(shares()).toBe(1);
    await settings.getByRole("button", { name: "Close" }).click();

    // Unlocking asks the home; it counts each wrong try and says how
    // many are left once few are.
    await locked();
    await expect(page.getByText(`unlocking asks your home server, ${domain}:${port}`)).toBeVisible();
    for (let left = 9; left >= 5; left--) {
      await tryPin("111111");
      await expect(page.getByRole("alert")).toHaveText(
        left <= 5 ? `That PIN isn't right. ${left} tries left.` : "That PIN isn't right.",
        { timeout: 30_000 },
      );
    }
    expect(asked.length).toBe(5);
    await tryPin("246810");
    await expect(page.getByRole("heading", { name: "Wrong tries on this device" })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByRole("alert")).toContainText("5 wrong tries were made");
    await expect(page.getByRole("alert")).toContainText("counted 5 wrong tries in all");
    await screen(page, "lock-remote-tries");
    await page.getByRole("button", { name: "Continue" }).click();
    await opened();
    // Tries already told of aren't told again, but while the home's
    // count is near its end each unlock offers to start it again.
    await locked();
    await tryPin("246810");
    await expect(page.getByRole("alert")).toHaveText(/^Your home server has counted 5 wrong tries in all/, {
      timeout: 30_000,
    });
    await page.getByRole("button", { name: "Set the lock again" }).click();
    await opened();
    const failures = () =>
      execFileSync("psql", [databaseUrl(db), "-tAc", "SELECT string_agg(failures::text, ',') FROM device_locks"])
        .toString()
        .trim();
    await expect.poll(failures, { timeout: 30_000 }).toBe("0");
    await locked();
    await tryPin("246810");
    await opened();

    // Turning it off stops asking the home and drops the share, at the
    // next opening when the home didn't answer the first time.
    const dropping = (url: URL) => url.pathname.startsWith("/v1/account/device-lock/");
    await context.route(dropping, (route) => route.abort());
    await openSettings();
    await settings.getByRole("button", { name: "Turn off remote wipe…" }).click();
    await settings.getByLabel("Current PIN or password").fill("246810");
    await settings.getByRole("button", { name: "Turn off remote wipe", exact: true }).click();
    await expect(settings.getByRole("button", { name: "Turn on remote wipe…" })).toBeVisible({ timeout: 30_000 });
    await settings.getByRole("button", { name: "Close" }).click();
    expect(shares()).toBe(1);
    await context.unroute(dropping);
    await locked();
    await expect(page.getByText(/unlocking asks your home server/)).toHaveCount(0);
    const before = asked.length;
    await tryPin("246810");
    await opened();
    expect(asked.length).toBe(before);
    await expect.poll(shares, { timeout: 30_000 }).toBe(0);

    // On again, then the home drops the share (after too many wrong tries,
    // or as when the device is removed): the right PIN opens nothing, and
    // erasing is the way on.
    await openSettings();
    await settings.getByRole("button", { name: "Turn on remote wipe…" }).click();
    await settings.getByLabel("Current PIN or password").fill("246810");
    await settings.getByRole("button", { name: "Turn on remote wipe", exact: true }).click();
    await expect(settings.getByRole("button", { name: "Turn off remote wipe…" })).toBeVisible({ timeout: 30_000 });
    await settings.getByRole("button", { name: "Close" }).click();
    // A 404 that isn't the home's own answer leaves the way back open.
    const opening = (url: URL) => url.pathname === "/v1/device-lock/open";
    await context.route(opening, (route) => route.fulfill({ status: 404, body: "not here" }));
    await locked();
    await tryPin("246810");
    await expect(page.getByRole("alert")).toContainText("couldn't open the lock", { timeout: 30_000 });
    await context.unroute(opening);
    await tryPin("246810");
    await opened();
    await expect.poll(shares, { timeout: 30_000 }).toBe(1);
    // The last wrong try the home allows deletes its share: the app says
    // so at once, rather than counting "0 tries left".
    execFileSync("psql", [databaseUrl(db), "-qc", "UPDATE device_locks SET failures = 9"]);
    await locked();
    await tryPin("111111");
    await expect(page.getByRole("heading", { name: "This device's data can't be opened" })).toBeVisible({
      timeout: 30_000,
    });
    expect(shares()).toBe(0);
    await locked();
    await tryPin("246810");
    await expect(page.getByRole("heading", { name: "This device's data can't be opened" })).toBeVisible({
      timeout: 30_000,
    });
    await expect(page.getByRole("button", { name: "Back" })).toHaveCount(0);
    await screen(page, "lock-remote-gone");
    const name = execFileSync("psql", [databaseUrl(db), "-tAc", "SELECT name FROM home_accounts"]).toString().trim();
    await page.getByLabel("Your name here").fill(name);
    await page.getByRole("button", { name: "Look for my account" }).click();
    await page.getByRole("button", { name: "Erase and sign in again" }).click();
    await expect(page.getByRole("heading", { name: "Already have an account here?" })).toBeVisible({ timeout: 30_000 });
    expect(await keptMessages(page)).toBe(0);
    await context.close();
  } finally {
    await stop(server);
  }
});

/// Makes the engine worker's writes of the lock's kept proofs fail once
/// `__crashAuths` is set, as a tab closed right after a lock change was
/// written would leave it.
const AUTHS_CRASH = `
(() => {
  const put = IDBObjectStore.prototype.put;
  IDBObjectStore.prototype.put = function (value, key) {
    if (self.__crashAuths && key === "lock-auths@2") throw new Error("crashed after the lock changed");
    return put.call(this, value, key);
  };
})();
`;

test("a PIN changed while its proof wasn't kept never gives the home the old PIN's proof", async ({ browser }) => {
  test.setTimeout(240_000);
  const port = PORT + 15;
  const domain = "q.localhost";
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_q`;
  freshDatabase(db);
  const server = await startServer(db, domain, port);
  try {
    const { context, page } = await person(browser);
    await context.route(
      (url) => url.host === domain,
      (route) => route.continue({ url: route.request().url().replace(`http://${domain}/`, `${origin}/`) }),
    );
    await context.route(ENGINE_WORKER, async (route) => {
      const response = await route.fetch({ url: route.request().url().replace(`//${domain}:`, "//127.0.0.1:") });
      const headers = { ...response.headers() };
      delete headers["content-encoding"];
      delete headers["content-length"];
      headers["cache-control"] = "no-store";
      await route.fulfill({ status: response.status(), headers, body: AUTHS_CRASH + (await response.text()) });
    });
    await page.goto(setupLink(db, domain, origin));
    await page.getByLabel("Community name").fill("Gatehouse");
    await page.getByLabel("What should people call you?").fill("Gus");
    const instead = page.getByRole("button", { name: "Use a password instead" });
    if (await instead.isVisible()) await instead.click();
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Gatehouse" })).toBeVisible({ timeout: 30_000 });
    const settings = page.getByRole("dialog", { name: "Settings" });
    const engine = () => page.workers().find((w) => ENGINE_WORKER.test(w.url()))!;
    const crash = (on: boolean) =>
      engine().evaluate((on) => ((globalThis as { __crashAuths?: boolean }).__crashAuths = on), on);

    await settingsOf(page, "Devices");
    await settings.getByRole("button", { name: "Lock with a passkey…" }).click();
    await settings.getByRole("button", { name: "Lock with a passkey", exact: true }).click();
    await settings.getByRole("button", { name: "Add a PIN or password…" }).click();
    await settings.getByLabel("PIN or password").fill("246810");
    await settings.getByLabel("Again").fill("246810");
    await settings.getByRole("button", { name: "Add", exact: true }).click();
    await expect(settings.getByText(/^This device is locked with a passkey, with your PIN or password/)).toBeVisible({ timeout: 30_000 });
    // The PIN changes, proven by the passkey; the new PIN's proof isn't kept.
    await crash(true);
    await settings.getByRole("button", { name: "Change PIN or password…" }).click();
    await settings.getByRole("button", { name: "Use your passkey instead" }).click();
    await settings.getByLabel("New PIN or password").fill("112358");
    await settings.getByLabel("Again").fill("112358");
    await settings.getByRole("button", { name: "Change", exact: true }).click();
    await expect(settings.getByRole("alert")).toBeVisible({ timeout: 30_000 });
    await crash(false);
    await settings.getByRole("button", { name: "Cancel" }).click();
    // Remote wipe, proven by the passkey, needs the PIN's proof: the one
    // kept is the old PIN's, so it is refused rather than sent.
    await settings.getByRole("button", { name: "Turn on remote wipe…" }).click();
    await settings.getByRole("button", { name: "Use your passkey instead" }).click();
    await settings.getByRole("button", { name: "Turn on remote wipe", exact: true }).click();
    await expect(settings.getByRole("alert")).toHaveText("Unlock once in each of your ways, then try again.", {
      timeout: 30_000,
    });
    await context.close();
  } finally {
    await stop(server);
  }
});

test("an admin adds a bot by its card and a webhook; the bot answers a command and the webhook's post shows under its name", async ({ browser }) => {
  // A server of its own that takes bots.
  const port = PORT + 16;
  const domain = "w.localhost";
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_w`;
  freshDatabase(db);
  const server = await startServer(db, domain, port, { MOOSE_BOTS: "true" });
  const state = mkdtempSync(`${tmpdir()}/moose-bot-`);
  const program = "../target/debug/moose-bot";
  let bot: ChildProcess | null = null;
  try {
    const { context, page } = await person(browser);
    await page.goto(setupLink(db, domain, origin));
    await page.getByLabel("Community name").fill("Garden club");
    await page.getByLabel("What should people call you?").fill("Gil");
    const instead = page.getByRole("button", { name: "Use a password instead" });
    if (await instead.isVisible()) await instead.click();
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("button", { name: "general", exact: true })).toBeVisible({ timeout: 30_000 });

    // The bot's owner sets it up and runs it on their own machine.
    execFileSync(program, ["init", "--name", "Weather", "--state", state]);
    const card = execFileSync(program, ["card", "--command", "weather: Today's forecast", "--state", state]).toString().trim();
    bot = spawn(
      program,
      ["run", "--json", "--server", domain, "--gateway", `ws://127.0.0.1:${port}/v1/gateway`, "--state", state],
      { stdio: ["pipe", "pipe", "inherit"] },
    );
    const heard: { type: string; [key: string]: unknown }[] = [];
    createInterface({ input: bot.stdout! }).on("line", (line) => heard.push(JSON.parse(line)));

    // The admin adds it by its card to #general.
    await page.getByRole("button", { name: "Community settings" }).click();
    await page.getByRole("button", { name: "Bots", exact: true }).click();
    await page.getByRole("button", { name: "Add bot…" }).click();
    await page.getByLabel("Its card").fill(card);
    await page.getByRole("button", { name: "Read card" }).click();
    await page.getByRole("checkbox", { name: "#general" }).check();
    await screen(page, "bots-add");
    await page.getByRole("button", { name: "Add Weather" }).click();
    await expect(page.getByRole("list", { name: "Bots" })).toContainText("#general", { timeout: 30_000 });

    // A webhook asked for offline waits for the connection; its form can
    // still be put away, and the webhook is made once back online.
    await page.getByRole("button", { name: "Webhooks", exact: true }).click();
    // Playwright's Firefox and WebKit leave an open WebSocket connected.
    if (CHROMIUM) await context.setOffline(true);
    await page.getByRole("button", { name: "New webhook…" }).click();
    await page.getByLabel("Webhook name").fill("Nightly");
    await page.getByRole("button", { name: "Create webhook" }).click();
    if (CHROMIUM) {
      await expect(page.getByRole("button", { name: "Creating…" })).toBeVisible();
      await page.getByRole("button", { name: "Cancel" }).click();
    }
    await expect(page.getByLabel("Webhook name")).toHaveCount(0);
    await context.setOffline(false);
    await expect(page.getByLabel("URL of Nightly")).toBeVisible({ timeout: 30_000 });

    // And a webhook for #general, whose URL is shown once.
    await page.getByRole("button", { name: "New webhook…" }).click();
    await page.getByLabel("Webhook name").fill("Deploys");
    await page.getByRole("button", { name: "Create webhook" }).click();
    const url = page.getByLabel("URL of Deploys");
    await expect(url).toBeVisible({ timeout: 30_000 });
    const hook = (await url.inputValue()).replace(origin, `http://127.0.0.1:${port}`);
    await screen(page, "webhooks");
    await page.getByRole("button", { name: "Close" }).click();

    // The channel shows which bots read it.
    await expect(page.locator(".channel-header .channel-bots")).toContainText("Weather");

    // A command goes to the bot alone; its answer shows as a bot's.
    const box = page.getByRole("textbox", { name: "Message #general" });
    await box.fill("/wea");
    await expect(page.getByRole("list", { name: "Bot commands" })).toContainText("/weather");
    // Refused, and not lost, until the bot's program is in the channel.
    await expect(async () => {
      await send(page, "/weather paris");
      await expect(log(page)).toContainText("Used a command for Weather", { timeout: 2000 });
    }).toPass({ timeout: 45_000 });
    await expect.poll(() => heard.find((e) => e.type === "command")?.args, { timeout: 30_000 }).toBe("paris");
    const command = heard.find((e) => e.type === "command")!;
    expect(command).toMatchObject({ name: "weather", channelName: "general", senderName: "Gil" });
    await expect(log(page)).toContainText("Used a command for Weather");
    bot.stdin!.write(JSON.stringify({ op: "send", channel: command.channel, text: "Sunny in paris" }) + "\n");
    const answer = log(page).locator(".message", { hasText: "Sunny in paris" });
    await expect(answer).toBeVisible({ timeout: 30_000 });
    await expect(answer.locator(".badge")).toHaveText("Bot");

    // A post to the webhook is encrypted by the owner's app and shown
    // under the webhook's name.
    const posted = await fetch(hook, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ content: "Deploy finished" }),
    });
    expect(posted.status).toBe(204);
    const post = log(page).locator(".message", { hasText: "Deploy finished" });
    await expect(post).toBeVisible({ timeout: 30_000 });
    await expect(post).toContainText("Deploys");
    await expect(post).toContainText("relayed by Gil");
    await screen(page, "bot-and-webhook-messages");
    // The member whose app relayed it can't edit it: the words aren't theirs.
    await post.hover();
    await expect(post.getByRole("button", { name: "Reply", exact: true })).toBeVisible();
    await expect(post.getByRole("button", { name: "Edit message" })).toHaveCount(0);
    await box.press("ArrowUp");
    await expect(page.getByRole("textbox", { name: "Edit your message" })).toHaveCount(0);
    // A reply to it, and a search that finds it, name the webhook, not
    // the member whose app relayed it.
    await post.hover();
    await post.getByRole("button", { name: "Reply", exact: true }).click();
    const replying = page.getByRole("status").filter({ hasText: "Replying to" });
    await expect(replying).toContainText("Replying to Deploys");
    // Escape takes back whom it answers and keeps the words.
    await box.fill("Thanks");
    await box.press("Escape");
    await expect(replying).toHaveCount(0);
    await expect(box).toHaveValue("Thanks");
    await post.hover();
    await post.getByRole("button", { name: "Reply", exact: true }).click();
    await expect(replying).toContainText("Replying to Deploys");
    // The Enter that ends a word being composed, as in Japanese, sends nothing.
    await box.dispatchEvent("keydown", { key: "Enter", isComposing: true });
    await expect(box).toHaveValue("Thanks");
    await send(page, "Thanks");
    const thanks = log(page).locator(".message", { hasText: "Thanks" });
    await expect(thanks.locator(".replied")).toHaveText(/^Deploys/, { timeout: 30_000 });
    await page.getByRole("button", { name: "Search messages" }).click();
    const search = page.getByRole("dialog", { name: "Search Garden club" });
    await search.getByRole("searchbox", { name: "Search messages" }).fill("deploy");
    const match = search.getByRole("list", { name: "Matches" }).getByRole("listitem");
    await expect(match.locator(".meta strong")).toHaveText("Deploys", { timeout: 30_000 });
    await expect(match.locator(".meta")).toContainText("relayed by Gil");
    await search.getByRole("button", { name: "Close" }).click();
    await expect.poll(() => heard.some((e) => e.type === "message" && e.text === "Deploy finished"), { timeout: 30_000 }).toBe(true);

    // The audit log records both.
    await page.getByRole("button", { name: "Community settings" }).click();
    await page.getByRole("button", { name: "Audit log", exact: true }).click();
    await expect(page.getByRole("list", { name: "Audit log" })).toContainText("added the bot");
    await expect(page.getByRole("list", { name: "Audit log" })).toContainText("made the webhook");
    await context.close();
  } finally {
    bot?.stdin?.end();
    if (bot) await stop(bot);
    await stop(server);
    rmSync(state, { recursive: true, force: true });
  }
});

test.describe.serial("reading and writing in a busy channel", () => {
  // A server of its own, so the chain above keeps its messages to itself.
  const port = PORT + 17;
  const domain = "s.localhost";
  const origin = `http://${domain}:${port}`;
  const db = `${DB}_s`;
  let server: ChildProcess;
  let owner: Page;
  let reader: Page;
  const general = (page: Page) => page.getByRole("log", { name: "Messages in general" });
  const atEnd = (page: Page) =>
    general(page).evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight < 64);

  test.beforeAll(async () => {
    freshDatabase(db);
    server = await startServer(db, domain, port);
  });
  test.afterAll(async () => {
    await owner?.context().close();
    await reader?.context().close();
    await stop(server);
  });

  test("a new password must be long, uncommon and not the person's name", async ({ browser }) => {
    owner = (await person(browser)).page;
    await owner.goto(setupLink(db, domain, origin));
    await owner.getByLabel("Community name").fill("Reading room");
    await owner.getByLabel("What should people call you?").fill("Rosalind");
    const instead = owner.getByRole("button", { name: "Use a password instead" });
    if (await instead.isVisible()) await instead.click();
    const password = owner.getByLabel("Choose a password");
    const create = owner.getByRole("button", { name: "Create community" });
    for (const [weak, why] of [
      ["hunter2", "Use at least 12 characters"],
      ["password1234", "one of the most common passwords"],
      ["qwertyuiop!!", "one of the most common passwords"],
      ["1234567890!!", "one of the most common passwords"],
      ["rosalind-at-home", "Don't use your name"],
    ]) {
      await password.fill(weak);
      await expect(owner.locator("#new-password-hint")).toContainText(why);
      await create.click();
      await expect(owner.getByRole("alert")).toContainText(why);
    }
    await password.fill("correct horse battery");
    await expect(owner.locator("#new-password-hint")).toHaveText("Strong enough: long, and not a common password.");
    await create.click();
    await expect(general(owner).getByText("Say hello!")).toBeVisible({ timeout: 30_000 });
  });

  test("the message list keeps the reader's place as earlier and newer messages arrive", async ({ browser }) => {
    test.setTimeout(240_000);
    // More than a reload shows at first (50 kept messages), so earlier ones load.
    for (let i = 1; i <= 70; i++) await send(owner, `note ${i}`);
    await expect(general(owner).getByText("note 70", { exact: true })).toBeVisible({ timeout: 60_000 });
    await expect(owner.locator(".message.pending")).toHaveCount(0, { timeout: 60_000 });

    // Someone else joins to write while Rosalind reads back.
    await owner.getByRole("button", { name: "Invite people" }).click();
    const invite = await owner.getByLabel("Community invite link").inputValue();
    await owner.getByRole("button", { name: "Close" }).click();
    reader = (await person(browser)).page;
    await reader.goto(invite);
    await reader.getByLabel("What should people call you?").fill("Max");
    const instead = reader.getByRole("button", { name: "Use a password instead" });
    if (await instead.isVisible()) await instead.click();
    // A short name counts only as a word of its own: "maximum" isn't "Max".
    await reader.getByLabel("Choose a password").fill("maximum effort horses");
    await expect(reader.locator("#new-password-hint")).toHaveText("Strong enough: long, and not a common password.");
    await reader.getByRole("button", { name: "Join Reading room" }).click();
    await expect(general(reader).getByText("note 70", { exact: true })).toBeVisible({ timeout: 60_000 });

    await owner.reload();
    await expect(general(owner).getByText("note 70", { exact: true })).toBeVisible({ timeout: 60_000 });
    expect(await atEnd(owner)).toBe(true);
    // The list is as long as the whole history from the start: its top is
    // the first message, which loads once it is gone to.
    const wasFirst = general(owner).getByText("note 1", { exact: true });
    // Again where the list was still being put to its end, just loaded.
    await expect(async () => {
      await general(owner).evaluate((el) => (el.scrollTop = 0));
      await expect(wasFirst).toBeInViewport({ timeout: 5_000 });
    }).toPass({ timeout: 30_000 });
    expect(await atEnd(owner)).toBe(false);

    // A message arriving meanwhile doesn't move the list; a bar offers it.
    await send(reader, "anyone still reading?");
    const jump = owner.getByRole("button", { name: /1 new message · Jump to present/ });
    await expect(jump).toBeVisible({ timeout: 30_000 });
    await expect(wasFirst).toBeInViewport();
    await screen(owner, "jump-to-present");
    await jump.click();
    await expect(general(owner).getByText("anyone still reading?")).toBeInViewport();
    await expect(jump).toHaveCount(0);
  });

  test("search finds every message one just sent, whether the server has it yet or not", async () => {
    await owner.getByRole("button", { name: "general", exact: true }).click();
    const box = owner.getByRole("textbox", { name: "Message #general" });
    // Sent faster than the server takes them, so most still wait their
    // turn when search opens.
    for (let i = 0; i < 45; i++) {
      await box.fill(`kettle number ${i}`);
      await box.press("Enter");
    }
    await expect(general(owner).getByText("kettle number 44", { exact: true })).toBeVisible({ timeout: 30_000 });
    await owner.getByRole("button", { name: "Search messages" }).click();
    const search = owner.getByRole("dialog", { name: "Search Reading room" });
    await search.getByRole("searchbox", { name: "Search messages" }).fill("kettle");
    const status = search.getByRole("status");
    await expect(status).not.toHaveText(/Searching…|Finds messages/, { timeout: 30_000 });
    await expect(status).toHaveText(/^45 matches/, { timeout: 1 });
    await search.getByRole("button", { name: "Close" }).click();
  });

  test("a draft stays with its channel, and the keyboard moves between channels", async () => {
    await owner.getByRole("button", { name: "Create channel", exact: true }).click();
    await owner.getByLabel("Channel name").fill("notes");
    await owner.getByRole("button", { name: "Create channel" }).last().click();
    const notes = owner.getByRole("button", { name: "notes", exact: true });
    await expect(notes).toBeVisible({ timeout: 30_000 });
    await expect(owner).toHaveTitle("#general · Reading room – Moose");

    await box(owner).fill("half a thought about @Max");
    await notes.click();
    const notesBox = owner.getByRole("textbox", { name: "Message #notes" });
    await expect(notesBox).toHaveValue("");
    await notesBox.fill("for the notes channel");
    await owner.getByRole("button", { name: "general", exact: true }).click();
    await expect(box(owner)).toHaveValue("half a thought about @Max");

    // It is there after the app was closed, until it is emptied.
    await owner.waitForTimeout(1500);
    await owner.reload();
    await expect(box(owner)).toHaveValue("half a thought about @Max", { timeout: 30_000 });
    await notes.click();
    await expect(notesBox).toHaveValue("for the notes channel");
    await notesBox.fill("");
    await owner.waitForTimeout(500);
    await owner.reload();
    await notes.click({ timeout: 30_000 });
    await expect(notesBox).toHaveValue("");
    await notesBox.fill("for the notes channel");
    await owner.getByRole("button", { name: "general", exact: true }).click();

    // Ctrl+K finds a channel by a few of its letters.
    await owner.keyboard.press("Control+k");
    const switcher = owner.getByRole("dialog", { name: "Jump to a channel or conversation" });
    await expect(switcher).toBeVisible();
    await switcher.getByRole("combobox").fill("nts");
    await expect(switcher.getByRole("option").first()).toContainText("#notes");
    await screen(owner, "quick-switcher");
    await owner.keyboard.press("Enter");
    await expect(switcher).toHaveCount(0);
    await expect(notesBox).toHaveValue("for the notes channel");
    // Alt+Up and Alt+Down step through the channels in the list's order.
    await owner.keyboard.press("Alt+ArrowUp");
    await expect(box(owner)).toBeVisible();
    await owner.keyboard.press("Alt+ArrowDown");
    await expect(notesBox).toBeVisible();
    await owner.keyboard.press("Control+/");
    await expect(owner.getByRole("dialog", { name: "Keyboard shortcuts" })).toBeVisible();
    await screen(owner, "keyboard-shortcuts");
    await owner.keyboard.press("Escape");
    await expect(owner.getByRole("dialog", { name: "Keyboard shortcuts" })).toHaveCount(0);
  });

  test("a message that arrived just before the app ends is there when it opens with its server gone", async () => {
    await owner.getByRole("button", { name: "general", exact: true }).click();
    const at = owner.url();
    // The store of messages is busy until the page ends, so none is written.
    await holdShut(owner, "moose-history", "messages");
    // And what is written beside the account takes a second and a half.
    await gatewayOf(owner).evaluate(() => {
      const { put, get } = IDBObjectStore.prototype;
      IDBObjectStore.prototype.put = function (value, key) {
        if (typeof key === "string" && key.startsWith("unkept+")) {
          const until = performance.now() + 1500;
          const hold = () => {
            if (performance.now() < until) get.call(this, "lock").onsuccess = hold;
          };
          hold();
        }
        return put.call(this, value, key);
      };
    });
    // On a machine under load that is over two seconds with all around it:
    // then the page shows it before it is stored, and the server has it still.
    let early = false;
    const hears = (said: ConsoleMessage) => void (early ||= /shown before they are on the disk/.test(said.text()));
    owner.on("console", hears);
    await send(reader, "just before the end");
    await expect(general(owner).getByText("just before the end", { exact: true })).toBeVisible({ timeout: 30_000 });
    // The app ends the moment it shows it.
    await owner.goto("about:blank");
    owner.off("console", hears);
    await stop(server);
    await serveAppAlone(owner, origin);
    await owner.goto(at);
    await expect(general(owner)).toBeVisible({ timeout: 30_000 });
    if (!early) await expect(general(owner).getByText("just before the end", { exact: true })).toBeVisible({ timeout: 30_000 });
    await owner.context().unrouteAll();
    server = await startServer(db, domain, port);
    await owner.reload();
    await expect(general(owner).getByText("just before the end", { exact: true })).toBeVisible({ timeout: 60_000 });
  });

  test("messages that can't be stored don't stop sending, are said to be at risk, and are there once they can be", async () => {
    await owner.getByRole("button", { name: "general", exact: true }).click({ timeout: 30_000 });
    await gatewayOf(owner).evaluate(() => {
      const put = IDBObjectStore.prototype.put;
      IDBObjectStore.prototype.put = function (...args) {
        if (this.name === "messages") throw new DOMException("full", "QuotaExceededError");
        return put.apply(this, args);
      };
    });
    await send(reader, "to a full disk");
    await expect(general(owner).getByText("to a full disk", { exact: true })).toBeVisible({ timeout: 30_000 });
    const warning = owner.getByText("New messages can't be stored on this device right now.");
    await expect(warning).toBeVisible({ timeout: 30_000 });
    await send(owner, "from a full disk");
    await expect(general(reader).getByText("from a full disk", { exact: true })).toBeVisible({ timeout: 30_000 });
    await expect(owner.locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });

    // Opened again, with room again.
    await owner.reload();
    for (const text of ["to a full disk", "from a full disk"]) {
      await expect(general(owner).getByText(text, { exact: true })).toHaveCount(1, { timeout: 30_000 });
    }
    await expect(warning).toHaveCount(0);
  });

  test("the New line counts replies in threads but marks only the first unread message shown", async () => {
    await owner.getByRole("button", { name: "general", exact: true }).click();
    await send(reader, "probe top 0");
    await expect(general(owner).getByText("probe top 0", { exact: true })).toBeVisible({ timeout: 30_000 });
    await owner.getByRole("button", { name: "notes", exact: true }).click();
    // Read while shown: general is not unread once Rosalind leaves it.
    await expect(owner.getByRole("button", { name: "general", exact: true })).toBeVisible();
    await send(reader, "probe top 1");
    await expect(reader.locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });
    await act(general(reader).locator(".message", { hasText: "probe top 0" }), "Reply in thread");
    const reply = reader.getByRole("textbox", { name: "Reply in thread" });
    await reply.fill("probe reply 1");
    await reply.press("Enter");
    await reply.fill("probe reply 2");
    await reply.press("Enter");
    await expect(reader.locator(".message.pending")).toHaveCount(0, { timeout: 30_000 });
    // Replies change no label Rosalind can see until general opens, and
    // opening it fixes the count the New line starts from.
    await owner.waitForTimeout(3000);
    await owner.getByRole("button", { name: "general , unread", exact: true }).click();
    await expect(general(owner).getByText("probe top 1", { exact: true })).toBeVisible({ timeout: 30_000 });
    // Three unread (a message and two replies), of which the list shows one.
    await expect
      .poll(() => owner.evaluate(() => document.querySelector(".new-divider")?.nextElementSibling?.textContent ?? "NO DIVIDER"))
      .toContain("probe top 1");
  });

  test("an account its server lost is made again from the device with its lists, and an ended sign-in is renewed", async () => {
    const sql = (statement: string) => execFileSync("psql", [databaseUrl(db), "-tAc", statement]).toString();
    const password = "harbour lantern quiet 8";
    const name = (await reader.locator("footer.me").innerText()).match(/(\S+)@s\.localhost/)![1];
    const lists = () =>
      sql(`SELECT string_agg(item, ',' ORDER BY item) FROM vault_items WHERE name = '${name}' AND item NOT LIKE 'wrap/%'`).trim();
    const had = lists();
    const key = () => sql(`SELECT encode(identity_key, 'hex') FROM home_accounts WHERE name = '${name}'`).trim();
    const identity = key();
    // As after the server is put back to before the account was made.
    sql(`DELETE FROM home_accounts WHERE name = '${name}'`);
    await reader.reload();
    const banner = reader.getByRole("region", { name: "You're signed out" });
    await expect(banner.getByRole("button", { name: "Make it again…" })).toBeVisible({ timeout: 30_000 });
    // The same server: it wasn't started over.
    await expect(banner.getByRole("button", { name: "Start fresh…" })).toHaveCount(0);
    await banner.getByRole("button", { name: "Make it again…" }).click();
    await reader.getByRole("dialog").getByLabel("Choose a password").fill(password);
    await reader.getByRole("button", { name: "Make account" }).click();
    await dialogGone(reader);
    await expect(banner).toHaveCount(0);
    expect(key()).toBe(identity);
    for (const item of had.split(",")) expect(lists().split(",")).toContain(item);

    sql(`DELETE FROM account_sessions WHERE name = '${name}'`);
    await reader.reload();
    await banner.getByRole("button", { name: "Sign in again…" }).click({ timeout: 30_000 });
    await reader.getByRole("dialog").getByRole("textbox", { name: "Password" }).fill(password);
    await reader.getByRole("dialog").getByRole("button", { name: "Sign in", exact: true }).click();
    await dialogGone(reader);
    await expect(banner).toHaveCount(0);
    await send(reader, "probe after signing in again");
    await expect(general(owner).getByText("probe after signing in again", { exact: true })).toBeVisible({ timeout: 30_000 });

    // Lost again, and someone else took the name: the app shows the new one.
    sql(`DELETE FROM home_accounts WHERE name = '${name}'`);
    sql(`INSERT INTO identities (identity_key, document, version, recovery_key, address)
         SELECT decode(repeat('07', 32), 'hex'), document, version, recovery_key, '${name}@s.localhost'
         FROM identities WHERE identity_key <> decode('${identity}', 'hex') LIMIT 1`);
    sql(`INSERT INTO home_accounts (name, identity_key, user_handle)
         VALUES ('${name}', decode(repeat('07', 32), 'hex'), decode(repeat('07', 16), 'hex'))`);
    await reader.reload();
    await banner.getByRole("button", { name: "Make it again…" }).click({ timeout: 30_000 });
    await reader.getByRole("dialog").getByLabel("Choose a password").fill(password);
    await reader.getByRole("button", { name: "Make account" }).click();
    const told = reader.getByRole("dialog", { name: "Your account has a new name" });
    const address = await told.locator("strong").innerText();
    expect(address).toMatch(new RegExp(`^${name}\\d{4}@s\\.localhost$`));
    await told.getByRole("button", { name: "Done" }).click();
    await expect(reader.locator("footer.me")).toContainText(address);
    expect(sql(`SELECT name FROM home_accounts WHERE identity_key = decode('${identity}', 'hex')`).trim()).toBe(address.split("@")[0]);
  });
});

/// The stand-in below opens and reloads a device many times, and in WebKit one of
/// its databases then sometimes answers nothing until the browser ends
/// (`openedIn` in src/store.ts).
const KEY_STORES = "only the installed apps have a system's key store, and they are Chromium";

/// A system's key store for the pages of one context, as the desktop app's
/// bridge has it: `run` names the run of the app, and another `key` than the
/// one that sealed opens nothing, but for `old`, whose secrets it asks to
/// have sealed anew. `wrong` has it give another secret than it was given,
/// and `fail` is answered to every call instead. `free` is the room on the
/// disk, null for one that isn't told, and each `openKey` waits for `before`.
interface StandInStore {
  kind: string;
  run: string;
  key: number;
  old: number | null;
  wrong: boolean;
  fail: string | null;
  sealed: number;
  free: number | null;
  before: () => Promise<unknown>;
}

async function withKeyStore(context: BrowserContext): Promise<StandInStore> {
  const store: StandInStore = { kind: "keyring", run: "run-1", key: 1, old: null, wrong: false, fail: null, sealed: 0, free: 1e12, before: async () => {} };
  await context.exposeFunction("standInStore", async (call: string, bytes: number[]) => {
    if (call === "freeSpace") return store.free === null ? { error: "later" } : { bytes: store.free };
    if (store.fail) return { error: store.fail };
    if (call === "keyStore") return { kind: store.kind, run: store.run };
    if (call === "sealKey") {
      store.sealed++;
      return { blob: [store.key, ...bytes.map((b) => b ^ 0x5a)] };
    }
    await store.before();
    if (bytes[0] !== store.key && bytes[0] !== store.old) return { error: "lost" };
    return { secret: bytes.slice(1).map((b) => b ^ (store.wrong ? 0x5b : 0x5a)), again: bytes[0] === store.old };
  });
  await inDesktopApp(context, () => {
    const ask = (globalThis as unknown as { standInStore: (call: string, bytes: number[]) => Promise<Record<string, unknown>> }).standInStore;
    const call = (name: string) => async (bytes?: Uint8Array): Promise<any> =>
      Object.fromEntries(Object.entries(await ask(name, [...(bytes ?? [])])).map(([k, v]) => [k, Array.isArray(v) ? new Uint8Array(v as number[]) : v]));
    return { keyStore: call("keyStore"), sealKey: call("sealKey"), openKey: call("openKey"), freeSpace: call("freeSpace") };
  });
  return store;
}

/// The lock record of `page`'s device: how it opens, and the item in the
/// vault that opens it.
function lockOf(page: Page): Promise<{ ways: string[]; item: string | null; trial: boolean; keys: string[] } | null> {
  return page.evaluate(async () => {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      const opening = indexedDB.open("moose");
      opening.onsuccess = () => resolve(opening.result);
      opening.onerror = () => reject(opening.error);
    });
    const read = <T,>(run: (s: IDBObjectStore) => IDBRequest) =>
      new Promise<T>((resolve, reject) => {
        const asked = run(db.transaction("kv").objectStore("kv"));
        asked.onsuccess = () => resolve(asked.result as T);
        asked.onerror = () => reject(asked.error);
      });
    const lock = await read<{ ways: { kind: string; item?: string }[] } | undefined>((s) => s.get("lock"));
    const keys = await read<string[]>((s) => s.getAllKeys());
    db.close();
    return {
      ways: lock?.ways.map((w) => w.kind).sort() ?? [],
      item: lock?.ways.find((w) => w.kind === "account")?.item ?? null,
      trial: keys.includes("lock-try"),
      keys,
    };
  });
}

/// Starts the app of `page` again, as another run of it where `store` is given.
async function startAgain(page: Page, store?: StandInStore) {
  if (store) store.run = `run-${Number(store.run.slice(4)) + 1}`;
  if (await page.getByRole("dialog", { name: "Settings", exact: true }).isVisible()) await closeSettings(page);
  await dialogGone(page);
  await page.reload();
}

const quilting = (page: Page) => expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
const waysOf = (page: Page) => expect.poll(async () => (await lockOf(page))?.ways, { timeout: 30_000 });

test("in the apps the system's key store keeps a new device's key from its second run on, and the account's password opens it where the store is lost", async ({
  browser,
}) => {
  test.skip(WEBKIT, KEY_STORES);
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  // Made with a name and a password, and nothing else.
  const home = await oneHome(browser, 97, "ks", async (context) => void stores.push(await withKeyStore(context)));
  const { page, sql } = home;
  try {
    const store = stores[0];
    await send(page, "kept on this device");
    await expect(log(page).locator(".message:not(.pending)", { hasText: "kept on this device" })).toBeVisible({ timeout: 60_000 });
    const items = () => sql("SELECT count(*) FROM vault_items WHERE item LIKE 'device-key/%'");
    const recovery = (await keptAccount(page)).recovery as string;
    let devices: Locator;

    // What opens it is made and tried from the start, though nobody saved the
    // recovery key; a reload is the same run of the app, and moves nothing.
    await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);
    expect(items()).toBe("1");
    for (let i = 0; i < 2; i++) {
      await startAgain(page);
      await quilting(page);
      devices = await settingsOf(page, "Devices");
      await expect(devices.getByText("Keyring storage starts after you quit the app and open it again.")).toBeVisible({ timeout: 30_000 });
      await screen(page, "75-keys-wait");
      await closeSettings(page);
    }
    expect(await lockOf(page)).toMatchObject({ ways: [], trial: true });
    expect([store.sealed, items()]).toEqual([1, "1"]);

    // A store that gives another secret in the next run is given nothing.
    store.wrong = true;
    await startAgain(page, store);
    await quilting(page);
    await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(false);
    expect((await lockOf(page))?.ways).toEqual([]);
    store.wrong = false;
    await startAgain(page, store);
    await quilting(page);
    await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);

    // The run after the one that made it moves it, and nothing is ever asked.
    await startAgain(page, store);
    await quilting(page);
    await waysOf(page).toEqual(["account", "system"]);
    await expect.poll(async () => (await storeShape(page)).cryptoKeys, { timeout: 30_000 }).toEqual([]);
    expect((await lockOf(page))!.keys).toEqual(expect.not.arrayContaining(["account", "key", "lock-try"]));
    await startAgain(page, store);
    await quilting(page);
    await expect(log(page).getByText("kept on this device")).toBeVisible({ timeout: 30_000 });
    devices = await settingsOf(page, "Devices");
    await expect(devices.getByText("Your keyring keeps the key to what's stored here. A copy of the app's files can't be opened without it.")).toBeVisible({ timeout: 30_000 });
    // What a browser may delete is said on the website alone.
    await expect(devices.getByText("your browser may delete")).toHaveCount(0);
    await screen(page, "76-keys-kept");
    await phones(page, devices, "76-phone-keys-kept");
    await closeSettings(page);

    // Lost: said so, and only this account opens it.
    const lost = page.getByRole("heading", { name: "Your keyring can't open this device's data" });
    const open = async (name: string, password: string) => {
      await page.getByLabel("Your name here").fill(name);
      await page.getByLabel("Account password").fill(password);
      // Not without the account code.
      await expect(page.getByRole("button", { name: "Open", exact: true })).toBeDisabled();
      await signInCode(page, home.code);
      await page.getByRole("button", { name: "Open", exact: true }).click();
    };
    store.key = 2;
    await startAgain(page, store);
    await expect(lost).toBeVisible({ timeout: 30_000 });
    await screen(page, "77-keys-lost");
    await phones(page, page.locator("body"), "77-phone-keys-lost");
    await open("quinn", "not the password at all");
    await expect(page.getByRole("alert")).toContainText("That name and password don't match an account here.", { timeout: 30_000 });
    // The store back as it was opens it, with nothing deleted meanwhile.
    store.key = 1;
    await page.getByRole("button", { name: "Try your keyring again" }).click();
    await quilting(page);

    // Someone else's account opens nothing.
    await page.getByRole("button", { name: "Invite people" }).click();
    const invite = await page.getByLabel("Community invite link").inputValue();
    await page.getByRole("button", { name: "Close" }).click();
    const { context: elsewhere, page: wren } = await person(browser);
    await wren.goto(invite);
    await wren.getByLabel("What should people call you?").fill("Wren");
    await wren.getByLabel("Choose a password").fill("correct horse battery");
    await wren.getByRole("button", { name: "Join Quilting" }).click();
    await expect(box(wren)).toBeVisible({ timeout: 60_000 });
    await elsewhere.close();
    store.key = 2;
    await startAgain(page, store);
    await expect(lost).toBeVisible({ timeout: 30_000 });
    await open("wren", "correct horse battery");
    await expect(page.getByRole("alert")).toContainText("but it doesn't open this device", { timeout: 30_000 });

    // Its own does, as the device it was, and isn't told of as another's.
    const before = sql("SELECT count(*) FROM account_sessions WHERE name = 'quinn'");
    await open("quinn", "correct horse battery");
    await quilting(page);
    await expect(log(page).getByText("kept on this device")).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => sql("SELECT count(*) FROM account_sessions WHERE name = 'quinn'"), { timeout: 30_000 }).toBe(before);
    expect(sql("SELECT count(*) FROM account_notices WHERE name = 'quinn' AND kind = 'sign-in'")).toBe("1");
    await expect.poll(() => sql("SELECT count(*) FROM account_notices_seen"), { timeout: 30_000 }).toBe("1");
    await expect(page.getByRole("region", { name: "New sign-in" })).toHaveCount(0);
    expect(await devicesIn(await settingsOf(page, "Devices")).count()).toBe(1);
    // The store keeps a new secret, so nothing is asked again.
    await startAgain(page, store);
    await quilting(page);
    expect((await lockOf(page))?.ways).toEqual(["account", "system"]);
    // The recovery key nobody saved came through it all.
    expect(await readsKey(page)).toBe(recovery);

    // What opens it is put back where the vault lost it.
    const { item } = (await lockOf(page))!;
    const length = () => sql(`SELECT length(ciphertext) FROM vault_items WHERE item = '${item}'`);
    const full = length();
    sql(`DELETE FROM vault_items WHERE item = '${item}'`);
    await startAgain(page, store);
    await quilting(page);
    await expect.poll(length, { timeout: 30_000 }).toBe(full);

    // A password of the device's own opens it with the store lost and the
    // home gone.
    devices = await settingsOf(page, "Devices");
    await devices.getByRole("button", { name: "Set a device password…" }).click();
    for (const [password, says] of [
      ["482913", "A PIN has to be asked for each time the app opens. Use a password of at least 12 characters here."],
      ["too short", "Use at least 12 characters, or a PIN of at least 6 digits."],
      ["password12345", "That's one of the most common passwords. Choose one nobody would guess, such as a few unrelated words."],
    ]) {
      await devices.getByLabel("Device password").fill(password);
      await devices.getByLabel("Again").fill(password);
      await devices.getByRole("button", { name: "Set password" }).click();
      await expect(devices.getByRole("alert")).toHaveText(says, { timeout: 30_000 });
    }
    await screen(page, "78-keys-password");
    await devices.getByLabel("Device password").fill("seven quiet lanterns");
    await devices.getByLabel("Again").fill("seven quiet lanterns");
    await devices.getByRole("button", { name: "Set password" }).click();
    await expect(devices.getByRole("button", { name: "Change device password…" })).toBeVisible({ timeout: 30_000 });
    expect((await lockOf(page))?.ways).toEqual(["account", "pin", "system"]);
    await startAgain(page, store);
    await quilting(page);
    const gone = (url: URL) => url.pathname.startsWith("/v1/");
    await page.context().route(gone, (route) => route.abort());
    store.key = 3;
    await startAgain(page, store);
    await expect(lost).toBeVisible({ timeout: 30_000 });
    await open("quinn", "correct horse battery");
    await expect(page.getByRole("alert")).toContainText("Can't reach the server", { timeout: 30_000 });
    await page.getByRole("button", { name: "Use your device password instead" }).click();
    await page.getByLabel("Your device password").fill("seven quiet lanterns");
    await page.getByRole("button", { name: "Unlock" }).click();
    await expect(log(page).getByText("kept on this device")).toBeVisible({ timeout: 30_000 });
    await page.context().unroute(gone);

    // A store that asks to seal anew: the new one takes over only once it
    // opened in a run after the one that sealed it.
    const opens = async (key: number, old: number | null, run: boolean) => {
      Object.assign(store, { key, old });
      await startAgain(page, run ? store : undefined);
      await quilting(page);
    };
    await opens(4, 3, true);
    await opens(4, 3, false);
    await opens(3, null, false);
    await opens(4, 3, true);
    await opens(4, null, true);
  } finally {
    await home.end();
  }
});

test("a PIN asked for each time needs the system's key store too, can be set anew by the account's password, and the store's part can be stopped and used again", async ({
  browser,
}) => {
  test.skip(WEBKIT, KEY_STORES);
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 98, "kp", async (context) => void stores.push(await withKeyStore(context)));
  const { sql, signIn } = home;
  try {
    // A device that signed in with the password; no recovery key waits here.
    const page = await signIn();
    const store = stores[1];
    await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);
    await startAgain(page, store);
    await quilting(page);
    await waysOf(page).toEqual(["account", "system"]);
    const unlock = async (pin: string, label = "Your PIN") => {
      await page.getByLabel(label).fill(pin);
      await page.getByRole("button", { name: "Unlock" }).click();
    };

    let devices = await settingsOf(page, "Devices");
    await devices.getByLabel("Ask each time the app opens").click();
    await devices.getByLabel("PIN or device password", { exact: true }).fill("482913");
    await devices.getByLabel("Again").fill("482913");
    await screen(page, "79-keys-ask");
    await phones(page, devices, "79-phone-keys-ask");
    await devices.getByRole("button", { name: "Set", exact: true }).click();
    await expect(devices.getByLabel("Lock again after")).toBeVisible({ timeout: 30_000 });
    expect((await lockOf(page))?.ways).toEqual(["account", "system-pin"]);
    await screen(page, "80-keys-asked");
    await phones(page, devices, "80-phone-keys-asked");
    await startAgain(page, store);
    await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    await screen(page, "81-keys-locked");
    await unlock("000000");
    await expect(page.getByRole("alert")).toHaveText("That PIN isn't right.", { timeout: 30_000 });
    await unlock("482913");
    await quilting(page);

    // The PIN opens nothing without the store.
    store.key = 2;
    await startAgain(page, store);
    await expect(page.getByRole("heading", { name: "Your keyring can't open this device's data" })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByRole("button", { name: /^Use your PIN/ })).toHaveCount(0);
    await page.getByLabel("Your name here").fill("quinn");
    await page.getByLabel("Account password").fill("correct horse battery");
    await signInCode(page, home.code);
    await page.getByRole("button", { name: "Open", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Set a new PIN or password?" })).toBeVisible({ timeout: 30_000 });
    await screen(page, "82-keys-new-pin");
    await phones(page, page.locator("body"), "82-phone-keys-new-pin");
    await page.getByLabel("New PIN or password").fill("135791");
    await page.getByLabel("Again").fill("135791");
    await page.getByRole("button", { name: "Set", exact: true }).click();
    await quilting(page);
    await startAgain(page, store);
    await unlock("135791");
    await quilting(page);

    // Not asked any more only with the PIN.
    devices = await settingsOf(page, "Devices");
    await devices.getByLabel("Ask each time the app opens").click();
    await devices.getByLabel("Current PIN").fill("482913");
    await devices.getByRole("button", { name: "Stop asking" }).click();
    await expect(devices.getByRole("alert")).toHaveText("That isn't your current PIN or password.", { timeout: 30_000 });
    expect((await lockOf(page))?.ways).toEqual(["account", "system-pin"]);
    await devices.getByLabel("Current PIN").fill("135791");
    await devices.getByRole("button", { name: "Stop asking" }).click();
    await waysOf(page).toEqual(["account", "system"]);
    await startAgain(page, store);
    await quilting(page);

    // Stopped: the key lies beside the data as before, and the vault's secret
    // is emptied, not deleted. The other one is the first device's.
    const items = () => sql("SELECT count(*) || ' ' || min(length(ciphertext)) FROM vault_items WHERE item LIKE 'device-key/%'");
    const full = items();
    devices = await settingsOf(page, "Devices");
    await devices.getByRole("button", { name: "Stop using it… (keyring storage)" }).click();
    await devices.getByRole("button", { name: "Stop using it", exact: true }).click();
    await waysOf(page).toEqual(["device"]);
    await expect.poll(items, { timeout: 30_000 }).not.toBe(full);
    expect(items()).toMatch(/^2 /);
    await startAgain(page, store);
    await quilting(page);
    await startAgain(page, store);
    await quilting(page);
    expect((await lockOf(page))?.ways).toEqual(["device"]);

    // Used again only for someone who has the account's password.
    devices = await settingsOf(page, "Devices");
    await expect(devices.getByText("Enter your account password once")).toBeVisible({ timeout: 30_000 });
    await screen(page, "83-keys-use");
    await phones(page, devices, "83-phone-keys-use");
    await devices.getByRole("button", { name: "Use it… (keyring storage)" }).click();
    await devices.getByLabel("Account password").fill("not the password at all");
    await devices.getByRole("button", { name: "Use keyring storage", exact: true }).click();
    await expect(devices.getByRole("alert")).toHaveText("That isn't your account password.", { timeout: 30_000 });
    expect((await lockOf(page))?.trial).toBe(false);
    await devices.getByLabel("Account password").fill("correct horse battery");
    await devices.getByRole("button", { name: "Use keyring storage", exact: true }).click();
    await expect(devices.getByText("Keyring storage starts after you quit the app and open it again.")).toBeVisible({ timeout: 30_000 });
    // The emptied item is used again.
    expect(items()).toMatch(/^2 /);
    await startAgain(page, store);
    await quilting(page);
    await waysOf(page).toEqual(["account", "system"]);
    await startAgain(page, store);
    await quilting(page);

    // The keys changed here: the account's new password opens this device.
    const { item } = (await lockOf(page))!;
    const [first] = page.context().pages();
    const recovery = (await keptAccount(home.page)).recovery as string;
    const account = await settingsOf(first, "Recovery");
    await account.getByRole("button", { name: "Change keys…" }).click();
    const change = first.getByRole("dialog", { name: "Change keys" });
    await change.getByLabel("New password").fill("staple horse battery");
    await change.getByLabel("Recovery key").fill(recovery);
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(first.getByText("Your keys were changed.")).toBeVisible({ timeout: 60_000 });
    store.key = 3;
    await startAgain(page, store);
    await page.getByLabel("Your name here").fill("quinn");
    await page.getByLabel("Account password").fill("staple horse battery");
    await signInCode(page, await accountCode(first));
    await page.getByRole("button", { name: "Open", exact: true }).click();
    await quilting(page);
    expect((await lockOf(page))?.item).toBe(item);
  } finally {
    await home.end();
  }
});

test("on Windows the system's key store isn't offered, whatever it answers, and a device that uses it still opens", async ({ browser }) => {
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 29, "kw", async (context) => void stores.push(await withKeyStore(context)));
  const { page: used, origin, sql } = home;
  const context = await browser.newContext({
    userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36",
  });
  try {
    const page = await context.newPage();
    const store = await withKeyStore(context);
    store.kind = "windows";
    // The first device's, which isn't on Windows.
    const items = () => sql("SELECT count(*) FROM vault_items WHERE item LIKE 'device-key/%'");
    await expect.poll(items, { timeout: 30_000 }).toBe("1");
    await page.goto(origin);
    await page.getByLabel("Your name here").fill("quinn");
    await page.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(page, home.code);
    await screen(page, "89-windows-sign-in");
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await quilting(page);
    const nothingSaid = async (p: Page) => {
      const devices = await settingsOf(p, "Devices");
      await expect(devices.getByRole("button", { name: /^(Lock with a PIN or password|Change PIN or password)…$/ })).toBeVisible({ timeout: 30_000 });
      await expect(devices.getByText(/key storage|keeps the key|opens everything|account password once/i)).toHaveCount(0);
      await expect(devices.getByRole("button", { name: /^Use it/ })).toHaveCount(0);
      await expect(devices.getByRole("alert")).toHaveCount(0);
      return devices;
    };
    for (const fail of [null, null, "none", "later"]) {
      store.fail = fail;
      await startAgain(page, store);
      await quilting(page);
      await nothingSaid(page);
    }
    store.fail = null;
    expect(await lockOf(page)).toMatchObject({ ways: [], trial: false });
    expect([store.sealed, items()]).toEqual([0, "1"]);
    await screen(page, "90-windows-devices");

    // A PIN asked for each time works as it does without a store.
    const devices = page.getByRole("dialog", { name: "Settings", exact: true });
    await devices.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await screen(page, "91-windows-set-pin");
    await devices.getByLabel("PIN or password").fill("482913");
    await devices.getByLabel("Again").fill("482913");
    await devices.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(devices.getByLabel("Lock again after")).toBeVisible({ timeout: 30_000 });
    await startAgain(page, store);
    await expect(page.getByRole("heading", { name: "This device is locked" })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByText(/key storage|Windows/)).toHaveCount(0);
    await screen(page, "92-windows-locked");
    await page.getByRole("textbox").fill("482913");
    await page.getByRole("button", { name: "Unlock" }).click();
    await quilting(page);
    await nothingSaid(page);
    await screen(page, "93-windows-with-pin");
    expect((await lockOf(page))?.ways).toEqual(["pin"]);
    expect(store.sealed).toBe(0);

    // One that already uses it.
    const its = stores[0];
    await savesKey(used);
    await expect.poll(async () => (await lockOf(used))?.trial, { timeout: 30_000 }).toBe(true);
    await startAgain(used, its);
    await quilting(used);
    await waysOf(used).toEqual(["account", "system"]);
    its.kind = "windows";
    await startAgain(used, its);
    await quilting(used);
    const there = await settingsOf(used, "Devices");
    await expect(there.getByText("Windows keeps the key to what's stored here.")).toBeVisible({ timeout: 30_000 });
    its.key = 2;
    await startAgain(used, its);
    await expect(used.getByRole("heading", { name: "Windows can't open this device's data" })).toBeVisible({ timeout: 30_000 });
    await used.getByLabel("Your name here").fill("quinn");
    await used.getByLabel("Account password").fill("correct horse battery");
    await used.getByRole("button", { name: "Open", exact: true }).click();
    await quilting(used);
    await startAgain(used, its);
    await quilting(used);

    // Once it stops, it isn't offered again.
    const settings = await settingsOf(used, "Devices");
    await settings.getByRole("button", { name: "Stop using it… (Windows key storage)" }).click();
    await settings.getByRole("button", { name: "Stop using it", exact: true }).click();
    await waysOf(used).toEqual(["device"]);
    await startAgain(used, its);
    await quilting(used);
    await nothingSaid(used);
    expect((await lockOf(used))?.ways).toEqual(["device"]);
  } finally {
    await context.close();
    await home.end();
  }
});

test("a device linked by another one keeps its key as it was until the account's password is entered on it, and a PIN set before goes along", async ({ browser }) => {
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 99, "ky", async (context) => void stores.push(await withKeyStore(context)));
  const { page: laptop, origin, sql } = home;
  const { context, page } = await person(browser);
  try {
    const store = await withKeyStore(context);
    await page.goto(origin);
    await page.getByRole("button", { name: "Use a signed-in device" }).click();
    const link = page.getByLabel("Link to open on your signed-in device");
    await expect(link).toHaveValue(/#/, { timeout: 30_000 });
    await laptop.goto(await link.inputValue());
    const dialog = laptop.getByRole("dialog", { name: "Link a device" });
    const shown = page.locator(".link-code");
    await expect(shown).toHaveText(/^\d{6}$/, { timeout: 30_000 });
    await dialog.getByLabel("Code shown on the new device").fill((await shown.textContent())!);
    await dialog.getByRole("button", { name: "Link device" }).click();
    await expect(dialog.getByRole("status")).toHaveText("Now press Sign in on the new device.", { timeout: 30_000 });
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    await quilting(page);
    for (let i = 0; i < 2; i++) {
      await startAgain(page, store);
      await quilting(page);
    }
    let devices = await settingsOf(page, "Devices");
    await expect(devices.getByText("Enter your account password once")).toBeVisible({ timeout: 30_000 });
    expect(await lockOf(page)).toMatchObject({ ways: [], trial: false });
    expect(store.sealed).toBe(0);

    await devices.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await devices.getByLabel("PIN or password").fill("482913");
    await devices.getByLabel("Again").fill("482913");
    await devices.getByRole("button", { name: "Lock", exact: true }).click();
    await devices.getByRole("button", { name: "Use it… (keyring storage)" }).click();
    await devices.getByLabel("Account password").fill("correct horse battery");
    await devices.getByRole("button", { name: "Use keyring storage", exact: true }).click();
    await expect(devices.getByText("Keyring storage starts after you quit the app and open it again.")).toBeVisible({ timeout: 30_000 });
    for (let i = 0; i < 2; i++) {
      await startAgain(page, store);
      await page.getByLabel("Your PIN").fill("482913");
      await page.getByRole("button", { name: "Unlock" }).click();
      await quilting(page);
      await waysOf(page).toEqual(["account", "system-pin"]);
    }

    // With remote wipe the home's share is needed too, also by the account.
    devices = await settingsOf(page, "Devices");
    await devices.getByRole("button", { name: "Turn on remote wipe…" }).click();
    await devices.getByLabel("Current PIN").fill("482913");
    await devices.getByRole("button", { name: "Turn on remote wipe", exact: true }).click();
    await expect(devices.getByRole("button", { name: "Turn off remote wipe…" })).toBeVisible({ timeout: 30_000 });
    const byAccount = async () => {
      await page.getByLabel("Your name here").fill("quinn");
      await page.getByLabel("Account password").fill("correct horse battery");
      await signInCode(page, home.code);
      await page.getByRole("button", { name: "Open", exact: true }).click();
    };
    await startAgain(page, store);
    await page.getByLabel("Your PIN").fill("000000");
    await page.getByRole("button", { name: "Unlock" }).click();
    await expect(page.getByRole("alert")).toContainText("That PIN isn't right.", { timeout: 30_000 });
    await page.getByRole("button", { name: "Use your account password instead" }).click();
    await byAccount();
    await expect(page.getByRole("alert")).toContainText("1 wrong try was made on this device's lock", { timeout: 30_000 });
    await page.getByRole("button", { name: "Not now" }).click({ timeout: 30_000 });
    await quilting(page);
    await waysOf(page).toEqual(["account", "system-pin"]);

    // Taken off the account by the older device while closed, its secret goes
    // there too, and neither its PIN nor the account opens it.
    const item = (await lockOf(page))!.item!;
    const length = () => Number(sql(`SELECT length(ciphertext) FROM vault_items WHERE item = '${item}'`));
    const full = length();
    await page.goto("about:blank");
    await laptop.goto(origin);
    await quilting(laptop);
    const there = await settingsOf(laptop, "Devices");
    await devicesIn(there).last().getByRole("button", { name: /^Remove/ }).click();
    await removeLater(laptop);
    await expect(devicesIn(there)).toHaveCount(1, { timeout: 30_000 });
    await closeSettings(laptop);
    await savesKey(laptop);
    await expect.poll(async () => (await lockOf(laptop))?.trial, { timeout: 30_000 }).toBe(true);
    await startAgain(laptop, stores[0]);
    await quilting(laptop);
    await waysOf(laptop).toEqual(["account", "system"]);
    await expect.poll(length, { timeout: 30_000 }).toBeLessThan(full);
    await page.goto(origin);
    await page.getByRole("button", { name: "Use your account password instead" }).click();
    await byAccount();
    await expect(page.getByRole("alert")).toContainText("but it doesn't open this device", { timeout: 30_000 });
  } finally {
    await context.close();
    await home.end();
  }
});

test("an account without a password never leaves a device to the system's key store alone: the device needs a password of its own", async ({ browser }) => {
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 94, "kn", async (context) => {
    stores.push(await withKeyStore(context));
    stores[0].fail = "none";
  });
  const { page, sql } = home;
  try {
    const store = stores[0];
    sql("DELETE FROM vault_items WHERE item = 'wrap/password'");
    store.fail = null;
    await savesKey(page);
    await expect(page.getByRole("dialog", { name: "Save your recovery key" })).toHaveCount(0, { timeout: 30_000 });
    for (let i = 0; i < 2; i++) {
      await startAgain(page, store);
      await quilting(page);
    }
    let devices = await settingsOf(page, "Devices");
    await expect(devices.getByText("Set a device password to use keyring storage.")).toBeVisible({ timeout: 30_000 });
    expect(await lockOf(page)).toMatchObject({ ways: [], trial: false });
    expect(sql("SELECT count(*) FROM vault_items WHERE item LIKE 'device-key/%'")).toBe("0");

    // The device's own password is the way in that the store has beside it.
    await devices.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await devices.getByLabel("PIN or password").fill("seven quiet lanterns");
    await devices.getByLabel("Again").fill("seven quiet lanterns");
    await devices.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(devices.getByLabel("Lock again after")).toBeVisible({ timeout: 30_000 });
    const unlock = async () => {
      await page.getByRole("textbox", { name: /password$/ }).fill("seven quiet lanterns");
      await page.getByRole("button", { name: "Unlock" }).click();
      await quilting(page);
    };
    for (const tried of [true, false]) {
      await startAgain(page, store);
      await unlock();
      await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(tried);
    }
    await waysOf(page).toEqual(["pin"]);
    devices = await settingsOf(page, "Devices");
    await expect(devices.getByText("Signing in to your account can't open this device.")).toBeVisible({ timeout: 30_000 });
    await devices.getByLabel("Ask each time the app opens").click();
    await devices.getByLabel("Current device password").fill("seven quiet lanterns");
    await devices.getByRole("button", { name: "Stop asking" }).click();
    await waysOf(page).toEqual(["pin", "system"]);
    store.key = 2;
    await startAgain(page, store);
    await expect(page.getByRole("heading", { name: "Your keyring can't open this device's data" })).toBeVisible({ timeout: 30_000 });
    await unlock();
  } finally {
    await home.end();
  }
});

test("what opens another device stays in the vault until the person removed it or changed the keys", async ({ browser }) => {
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 92, "ko", async (context) => void stores.push(await withKeyStore(context)));
  const { signIn, sql, document, store: publish, keys } = home;
  try {
    const kept = async (at: number) => {
      const page = await signIn();
      await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);
      const { deviceSeed, identitySeed } = await keys(page);
      await startAgain(page, stores[at]);
      await quilting(page);
      await waysOf(page).toEqual(["account", "system"]);
      return { page, deviceSeed, identitySeed, item: (await lockOf(page))!.item! };
    };
    const phone = await kept(1);
    const laptop = await kept(2);
    const recovery = (await keptAccount(home.page)).recovery as string;
    await home.page.goto("about:blank");
    await phone.page.goto("about:blank");
    const length = (item: string) => Number(sql(`SELECT coalesce(max(length(ciphertext)), 0) FROM vault_items WHERE item = '${item}'`));
    const full = length(phone.item);

    // A document without the phone, which nobody said they removed.
    const wasm = await core();
    const left = wasm.without_device(phone.identitySeed, document(), wasm.public_key_of(phone.deviceSeed));
    publish(left, (JSON.parse(wasm.document_info(left)) as { version: number }).version);
    // The laptop sees to its own item first: once that is back, it has
    // looked at the others too, but for what it asks the home of them.
    sql(`DELETE FROM vault_items WHERE item = '${laptop.item}'`);
    await startAgain(laptop.page, stores[2]);
    await quilting(laptop.page);
    await expect.poll(() => length(laptop.item), { timeout: 30_000 }).toBe(full);
    await laptop.page.waitForTimeout(3_000);
    expect(length(phone.item)).toBe(full);

    const account = await settingsOf(laptop.page, "Recovery");
    await account.getByRole("button", { name: "Change keys…" }).click();
    const change = laptop.page.getByRole("dialog", { name: "Change keys" });
    await change.getByLabel("New password").fill("staple horse battery");
    await change.getByLabel("Recovery key").fill(recovery);
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(laptop.page.getByText("Your keys were changed.")).toBeVisible({ timeout: 60_000 });
    expect(length(phone.item)).toBeGreaterThan(0);
    expect(length(phone.item)).toBeLessThan(full);
    expect(length(laptop.item)).toBe(full);
  } finally {
    await home.end();
  }
});

test("a recovery key nobody saved goes to the system's key store only once this device saw the password open what the home keeps", async ({ browser }) => {
  test.setTimeout(240_000);
  const stores: StandInStore[] = [];
  // The device stays with its first run, whose store answers only later.
  const home = await oneHome(browser, 91, "ke", async (context) => {
    const store = await withKeyStore(context);
    if (stores.length === 0) store.fail = "later";
    stores.push(store);
  });
  const { page, signIn } = home;
  try {
    // Changed elsewhere, the password this device was given opens nothing.
    const other = await signIn();
    await changesPassword(other, "correct horse battery", "a horse from elsewhere");
    stores[0].fail = null;
    await startAgain(page, stores[0]);
    await quilting(page);
    const devices = await settingsOf(page, "Devices");
    await expect(devices.getByText("Enter your account password once")).toBeVisible({ timeout: 30_000 });
    expect((await lockOf(page))?.ways).toEqual([]);
    await devices.getByRole("button", { name: /^Use it/ }).click();
    await devices.getByLabel("Account password").fill("a horse from elsewhere");
    await devices.getByRole("button", { name: "Use keyring storage" }).click();
    await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);
    await startAgain(page, stores[0]);
    await quilting(page);
    await waysOf(page).toEqual(["account", "system"]);
  } finally {
    await home.end();
  }
});

/// Has each message of `page`'s history, or what else is in `store`, fail to
/// be written as `name` says, `times` times. Called again, that many more.
const failWrites = (page: Page, name: string, times: number, store = "messages") =>
  gatewayOf(page).evaluate(
    ([name, times, store]) => {
      const { put } = IDBObjectStore.prototype;
      const at = globalThis as unknown as { failsLeft?: number };
      const again = at.failsLeft !== undefined;
      at.failsLeft = times as number;
      if (again) return;
      // Its transaction says why it ended, as one the browser ended does.
      const ended = new WeakMap<IDBTransaction, DOMException>();
      const error = Object.getOwnPropertyDescriptor(IDBTransaction.prototype, "error")!;
      Object.defineProperty(IDBTransaction.prototype, "error", {
        get(this: IDBTransaction) {
          return ended.get(this) ?? error.get!.call(this);
        },
      });
      IDBObjectStore.prototype.put = function (value, key) {
        if (this.name === store && at.failsLeft!-- > 0) {
          const why = new DOMException("Not written.", name as string);
          ended.set(this.transaction, why);
          throw why;
        }
        return key === undefined ? put.call(this, value) : put.call(this, value, key);
      };
    },
    [name, times, store],
  );

test("a device moves its key to the system's key store, or gets a lock, only with room to write everything again, and says how much to free", async ({
  browser,
}) => {
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 24, "kr", async (context) => {
    stores.push(await withKeyStore(context));
    stores[0].free = 100_000_000;
  });
  const { page } = home;
  try {
    const store = stores[0];
    await send(page, "kept on this device");
    await expect(log(page).locator(".message:not(.pending)", { hasText: "kept on this device" })).toBeVisible({ timeout: 60_000 });
    await savesKey(page);
    const says = async (text: string) => {
      const devices = await settingsOf(page, "Devices");
      await expect(devices.getByText(text)).toBeVisible({ timeout: 30_000 });
      return devices;
    };
    const again = async () => {
      await startAgain(page, store);
      await quilting(page);
    };
    const short = "Free up about 0.2 GB on this device to use keyring storage, then quit the app and open it again.";
    for (let i = 0; i < 2; i++) {
      await again();
      await says(short);
    }
    expect(await lockOf(page)).toMatchObject({ ways: [], trial: false });
    expect(store.sealed).toBe(0);

    // A lock a person asks for writes as much.
    const devices = page.getByRole("dialog", { name: "Settings", exact: true });
    await screen(page, "84-keys-no-room");
    await devices.getByRole("button", { name: "Lock with a PIN or password…" }).click();
    await devices.getByLabel("PIN or password").fill("482913");
    await devices.getByLabel("Again").fill("482913");
    await devices.getByRole("button", { name: "Lock", exact: true }).click();
    await expect(devices.getByRole("alert")).toHaveText("Free up about 0.2 GB on this device first. Nothing was changed.", { timeout: 30_000 });
    expect((await lockOf(page))?.ways).toEqual([]);
    store.free = null;
    await again();
    await says("the app couldn't tell how much room this device has left");
    expect(await lockOf(page)).toMatchObject({ ways: [], trial: false });

    // With room what opens it is made, and the room is looked at again for
    // the move itself.
    store.free = 1e12;
    await again();
    await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);
    store.free = 100_000_000;
    await again();
    await says(short);
    expect(await lockOf(page)).toMatchObject({ ways: [], trial: true });

    // The disk fills up in the middle all the same: no message goes for it,
    // and the device opens with both keys until there is room to go on.
    store.free = 1e12;
    let fails: string | null = "meta";
    store.before = async () => {
      if (fails) await failWrites(page, "QuotaExceededError", 1e9, fails);
      fails = null;
    };
    await again();
    await waysOf(page).toEqual(["account", "system"]);
    // The account has moved then, and only the messages wait: cut short before
    // that on a disk this full, the app says so instead of opening.
    await expect.poll(async () => (await lockOf(page))?.keys.filter((k) => ["account", "desk"].includes(k)), { timeout: 30_000 }).toEqual([]);
    store.free = 10_000_000;
    const finds = async (text: string) => {
      await page.getByRole("button", { name: "Search messages" }).click();
      const search = page.getByRole("dialog", { name: "Search Quilting" });
      await search.getByRole("searchbox", { name: "Search messages" }).fill(text);
      await expect(search.getByRole("list", { name: "Matches" }).getByRole("listitem").filter({ hasText: text })).toBeVisible({ timeout: 30_000 });
      await search.getByRole("button", { name: "Close" }).click();
    };
    // As one leaves it that had a lock before.
    await page.evaluate(
      () =>
        new Promise<void>((done, fail) => {
          const opening = indexedDB.open("moose-history");
          opening.onerror = () => fail(opening.error);
          opening.onsuccess = () => {
            const tx = opening.result.transaction("meta", "readwrite");
            tx.objectStore("meta").put("the lock before", "generation");
            tx.oncomplete = () => (opening.result.close(), done());
          };
        }),
    );
    // Only this device has the message meanwhile.
    home.sql("CREATE TABLE aside AS SELECT * FROM messages WHERE NOT control; DELETE FROM messages WHERE NOT control");
    for (let i = 0; i < 2; i++) {
      await again();
      await expect(log(page).getByText("kept on this device")).toBeVisible({ timeout: 30_000 });
      await finds("kept on this device");
      expect((await lockOf(page))?.ways).toEqual(["account", "system"]);
      const settings = await says("Part of what's stored here still opens from a copy of the app's files.");
      await expect(settings.getByText(/Free up about 0\.\d GB on this device, then quit the app and open it again\./)).toBeVisible();
      await screen(page, "85-keys-unfinished");
      // What changes how it opens has to finish first.
      await settings.getByRole("button", { name: "Stop using it… (keyring storage)" }).click();
      await settings.getByRole("button", { name: "Stop using it", exact: true }).click();
      await expect(settings.getByRole("alert")).toHaveText(/^Free up about 0\.\d GB on this device, then quit the app and open it again\.$/, { timeout: 30_000 });
      expect((await lockOf(page))?.ways).toEqual(["account", "system"]);
    }
    home.sql("INSERT INTO messages SELECT * FROM aside; DROP TABLE aside");
    await closeSettings(page);
    // Nothing is sent with less than 50 MB free; with this it is, though the
    // move waits for more.
    store.free = 120_000_000;
    await expect(page.getByText(/^This device is full\./)).toHaveCount(0, { timeout: 30_000 });
    await send(page, "written meanwhile");
    await expect(log(page).locator(".message:not(.pending)", { hasText: "written meanwhile" })).toBeVisible({ timeout: 60_000 });
    // It fills up again as the next start goes on, and then has room.
    store.free = 1e12;
    fails = "messages";
    for (let i = 0; i < 2; i++) {
      await again();
      for (const text of ["kept on this device", "written meanwhile"]) {
        await expect(log(page).getByText(text)).toBeVisible({ timeout: 30_000 });
        await finds(text);
      }
      if (i === 0) await says("Part of what's stored here still opens from a copy of the app's files.");
    }
    await expect.poll(async () => (await storeShape(page)).cryptoKeys, { timeout: 30_000 }).toEqual([]);

    // Storage that doesn't open on a full disk: the messages are said to be
    // there only where they were seen.
    store.free = 10_000_000;
    const full = "This device is full, so the app can't open. Free up about 0.1 GB, then open the app again.";
    for (const [times, text] of [
      [1, `${full} Your messages are still here.`],
      [1e9, full],
    ] as const) {
      const failing = `{ let left = ${times}; const { open } = IDBFactory.prototype; IDBFactory.prototype.open = function (...a) { if (a[0] === "moose" && left-- > 0) throw new DOMException("Connection is closing.", "UnknownError"); return open.apply(this, a); }; }`;
      await page.context().route(ENGINE_WORKER, async (route) => {
        const response = await route.fetch({ url: route.request().url().replace(new URL(home.origin).hostname, "127.0.0.1") });
        await route.fulfill({ response, headers: { ...response.headers(), "cache-control": "no-store" }, body: `${failing}\n${await response.text()}` });
      });
      await startAgain(page, store);
      await expect(page.getByText(text, { exact: true })).toBeVisible({ timeout: 30_000 });
      await page.context().unroute(ENGINE_WORKER);
    }
    store.free = 1e12;
    await page.reload();
    await quilting(page);
  } finally {
    await home.end();
  }
});

test("the account's password goes on opening a device whose move to the system's key store was cut short as its keys changed, and one whose secret nobody has any more", async ({
  browser,
}) => {
  test.skip(WEBKIT, KEY_STORES);
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 26, "kc", async (context) => void stores.push(await withKeyStore(context)));
  const { signIn, sql } = home;
  try {
    const page = await signIn();
    const store = stores[1];
    const recovery = (await keptAccount(home.page)).recovery as string;
    await send(page, "kept on this device");
    await expect(log(page).locator(".message:not(.pending)", { hasText: "kept on this device" })).toBeVisible({ timeout: 60_000 });
    await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);
    let failed = false;
    store.before = async () => {
      if (!failed) await failWrites(page, "UnknownError", 1);
      failed = true;
    };
    await startAgain(page, store);
    await quilting(page);
    await waysOf(page).toEqual(["account", "system"]);
    const { item } = (await lockOf(page))!;
    const length = () => sql(`SELECT length(ciphertext) FROM vault_items WHERE item = '${item}'`);
    const full = length();

    const account = await settingsOf(page, "Recovery");
    await account.getByRole("button", { name: "Change keys…" }).click();
    const change = page.getByRole("dialog", { name: "Change keys" });
    await change.getByLabel("New password").fill("staple horse battery");
    await change.getByLabel("Recovery key").fill(recovery);
    await change.getByRole("button", { name: "Change keys" }).click();
    await expect(page.getByText("Your keys were changed.")).toBeVisible({ timeout: 60_000 });
    const changed = await accountCode(page);
    expect(length()).toBe(full);
    const opensByAccount = async () => {
      for (let i = 0; i < 2; i++) {
        await startAgain(page, store);
        await quilting(page);
      }
      store.key++;
      await startAgain(page, store);
      await page.getByLabel("Your name here").fill("quinn");
      await page.getByLabel("Account password").fill("staple horse battery");
      await signInCode(page, changed);
      await page.getByRole("button", { name: "Open", exact: true }).click();
      await quilting(page);
      await expect(log(page).getByText("kept on this device")).toBeVisible({ timeout: 30_000 });
    };
    await opensByAccount();

    // Neither this device nor the vault has its secret: it gets a new one.
    await startAgain(page, store);
    await quilting(page);
    await page.goto("about:blank");
    await page.goto(`${home.origin}/favicon.svg`);
    await page.evaluate(
      () =>
        new Promise<void>((done, fail) => {
          const opening = indexedDB.open("moose");
          opening.onerror = () => fail(opening.error);
          opening.onsuccess = () => {
            const tx = opening.result.transaction("kv", "readwrite");
            tx.objectStore("kv").delete("lock-recovery@2");
            tx.oncomplete = () => (opening.result.close(), done());
          };
        }),
    );
    const now = (await lockOf(page))!.item!;
    sql(`DELETE FROM vault_items WHERE item = '${now}'`);
    await page.goto(home.origin);
    await quilting(page);
    await expect.poll(() => sql("SELECT count(*) FROM vault_items WHERE item LIKE 'device-key/%' AND length(ciphertext) > 150"), { timeout: 30_000 }).not.toBe("0");
    await opensByAccount();
  } finally {
    await home.end();
  }
});

test("a system's key store that doesn't answer keeps no other way in from opening the device, and a forgotten account password is set anew elsewhere", async ({
  browser,
}) => {
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 28, "kh", async (context) => void stores.push(await withKeyStore(context)));
  const { signIn, origin, code } = home;
  const { context, page: elsewhere } = await person(browser);
  try {
    const page = await signIn();
    const store = stores[1];
    const recovery = (await keptAccount(home.page)).recovery as string;
    await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);
    await startAgain(page, store);
    await quilting(page);
    await waysOf(page).toEqual(["account", "system"]);
    const open = async (password: string) => {
      await page.getByLabel("Your name here").fill("quinn");
      await page.getByLabel("Account password").fill(password);
      await signInCode(page, code);
      await page.getByRole("button", { name: "Open", exact: true }).click();
    };

    let answer = () => {};
    const silent = () => void (store.before = () => new Promise<void>((resolve) => (answer = resolve)));
    const other = page.getByRole("button", { name: "Open another way" });
    const heading = page.getByRole("heading", { name: "Your keyring didn't open this device's data" });
    silent();
    await startAgain(page, store);
    await expect(page.getByText(/^Waiting for/)).toBeVisible({ timeout: 30_000 });
    await screen(page, "86-keys-slow");
    await other.click();
    await expect(heading).toBeVisible({ timeout: 30_000 });
    // Tried again, it can be left again.
    await page.getByRole("button", { name: "Try your keyring again" }).click();
    await other.click();
    await expect(page.getByLabel("Account password")).toBeEnabled({ timeout: 30_000 });
    await open("correct horse battery");
    await quilting(page);

    // It is waited for all the same, and opens the device once it answers.
    await startAgain(page, store);
    await other.click();
    await expect(heading).toBeVisible({ timeout: 30_000 });
    store.before = async () => {};
    answer();
    await quilting(page);

    // The way out for a forgotten password, as the screen gives it.
    store.key = 2;
    await startAgain(page, store);
    await expect(page.getByText(`Go to ${new URL(origin).host} in a browser and set a new password with your recovery key.`)).toBeVisible({ timeout: 30_000 });
    await screen(page, "87-keys-lost-password");
    await phones(page, page.locator("body"), "87-phone-keys-lost-password");
    await elsewhere.goto(origin);
    await elsewhere.getByLabel("Your name here").fill("quinn");
    await elsewhere.getByRole("button", { name: "Forgot your password?" }).click();
    await elsewhere.getByRole("button", { name: "Use your recovery key" }).click();
    await elsewhere.getByLabel("Recovery key").fill(recovery);
    await elsewhere.getByLabel("New password").fill("a horse of another colour");
    await elsewhere.getByRole("button", { name: "Sign in", exact: true }).click();
    await quilting(elsewhere);
    await open("a horse of another colour");
    await quilting(page);
    expect(await devicesIn(await settingsOf(page, "Devices")).count()).toBeGreaterThan(0);
  } finally {
    await context.close();
    await home.end();
  }
});

/// Closes what `page`'s app has open of its storage, as a browser does when
/// a write finds the disk full; opening it again fails while `shut`. From
/// the first call on, `dialled` counts the servers it connects to.
interface ClosedStorage {
  shut: boolean;
  fresh: WeakSet<IDBDatabase>;
  dialled: number;
}
const closeStorage = (page: Page, shut: boolean) =>
  gatewayOf(page).evaluate((shut) => {
    const at = globalThis as unknown as Partial<ClosedStorage>;
    at.shut = shut;
    at.fresh = new WeakSet();
    if (at.dialled !== undefined) return;
    at.dialled = 0;
    const { transaction } = IDBDatabase.prototype;
    IDBDatabase.prototype.transaction = function (...args) {
      if (!at.fresh!.has(this)) this.close();
      return transaction.apply(this, args);
    };
    const { open } = IDBFactory.prototype;
    IDBFactory.prototype.open = function (name, version) {
      const opening = open.call(this, at.shut ? `shut ${name}` : name, version);
      opening.addEventListener("success", () => at.fresh!.add(opening.result));
      if (at.shut) {
        opening.addEventListener("upgradeneeded", (event) => {
          event.stopImmediatePropagation();
          opening.transaction!.abort();
        });
      }
      return opening;
    };
    const Dial = globalThis.WebSocket;
    globalThis.WebSocket = class extends Dial {
      constructor(url: string | URL) {
        super(url);
        at.dialled!++;
      }
    };
  }, shut);
const openStorage = (page: Page) => gatewayOf(page).evaluate(() => void ((globalThis as unknown as ClosedStorage).shut = false));
const dialled = (page: Page) => gatewayOf(page).evaluate(() => (globalThis as unknown as ClosedStorage).dialled);

const FULL = "This device is full. Free up about 0.1 GB on it: until then nothing is sent or received. Copy what you haven't sent before you close the app.";
const CLOSED = "The app can't store anything on this device right now, so nothing is sent or received. It keeps trying. Copy what you haven't sent before you close the app.";

test("a message that can't be stored is said not to be sent, with why, and the app goes on by itself once its storage works", async ({ browser }) => {
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 30, "kd", async (context) => void stores.push(await withKeyStore(context)));
  const { page } = home;
  try {
    const store = stores[0];
    const kept = () => home.sql("SELECT count(*) FROM messages WHERE NOT control");
    const sent = (p: Page, text: string) => expect(log(p).locator(".message:not(.pending)", { hasText: text })).toBeVisible({ timeout: 60_000 });
    const offline = page.getByText("You're offline.", { exact: false });
    const notSent = (text: string) => log(page).locator(".message.failed", { hasText: text });
    await send(page, "before");
    await sent(page, "before");

    // Closed, and there again at once: nobody hears of it, in any tab.
    const other = await page.context().newPage();
    await other.goto(home.origin);
    await quilting(other);
    for (const [p, text] of [[page, "through one closing"], [other, "through another"]] as const) {
      await closeStorage(p, false);
      await send(p, text);
      await sent(p, text);
    }
    await other.close();
    await expect(page.getByText(CLOSED)).toHaveCount(0);

    // The disk is full, and what was open is closed.
    const before = kept();
    store.free = 10_000_000;
    await closeStorage(page, true);
    await send(page, "typed on a full disk");
    await expect(notSent("typed on a full disk")).toContainText("Not sent", { timeout: 30_000 });
    await expect(page.getByText(FULL)).toBeVisible();
    await screen(page, "88-storage-full");
    const dials = await dialled(page);
    await send(page, "and one more");
    await expect(notSent("and one more")).toContainText("Not sent");
    await page.waitForTimeout(12_000);
    await expect(offline).toHaveCount(0);
    expect(await dialled(page)).toBe(dials);
    expect(kept()).toBe(before);
    // Its storage doesn't open for another reason.
    store.free = 1e12;
    await expect(page.getByText(CLOSED)).toBeVisible({ timeout: 30_000 });

    await act(log(page).locator(".message", { hasText: "before" }), "Add reaction");
    await page.getByRole("dialog", { name: "Reaction" }).getByRole("button", { name: "party popper" }).click();
    await expect(page.getByText(`That wasn't done. ${CLOSED}`)).toBeVisible();

    // It works again: so does the app, which was never closed.
    await openStorage(page);
    await expect(page.getByText(CLOSED)).toHaveCount(0, { timeout: 30_000 });
    for (const text of ["typed on a full disk", "and one more"]) {
      await notSent(text).getByRole("button", { name: "Try again" }).click();
      await sent(page, text);
    }
    await send(page, "as before");
    await sent(page, "as before");

    // The words of an edit stay too, and what is typed after a write failed.
    await closeStorage(page, true);
    await act(log(page).locator(".message", { hasText: "as before" }), "Edit message");
    const editor = log(page).getByRole("textbox", { name: "Edit your message" });
    await editor.fill("as before, but better");
    await editor.press("Enter");
    await expect(page.getByText(CLOSED)).toBeVisible({ timeout: 30_000 });
    await expect(log(page).getByText("Your edit wasn't sent, because this device can't store it.", { exact: false })).toBeVisible();
    await expect(editor).toHaveValue("as before, but better");
    await openStorage(page);
    await expect(page.getByText(CLOSED)).toHaveCount(0, { timeout: 30_000 });
    await editor.press("Enter");
    await expect(log(page).locator(".message", { hasText: "as before, but better" })).toBeVisible({ timeout: 30_000 });

    await failWrites(page, "QuotaExceededError", 1e9, "kv");
    await send(page, "a write that failed");
    await expect(notSent("a write that failed")).toContainText("Not sent", { timeout: 30_000 });
    await expect(page.getByText("This device is full. Free up some space on it:", { exact: false })).toBeVisible();
    const said = page.getByText("Your message wasn't sent, because this device can't store it.", { exact: false });
    await expect(said).toBeVisible();
    await failWrites(page, "QuotaExceededError", 0, "kv");
    await expect(page.getByText("This device is full.", { exact: false })).toHaveCount(0, { timeout: 60_000 });
    await expect(said).toHaveCount(0);
    await notSent("a write that failed").getByRole("button", { name: "Try again" }).click();
    await sent(page, "a write that failed");

    await page.reload();
    await quilting(page);
    for (const text of ["through one closing", "typed on a full disk", "and one more", "as before, but better", "a write that failed"]) {
      await expect(log(page).getByText(text, { exact: true })).toHaveCount(1, { timeout: 30_000 });
    }

    // Deleted by the browser, which only Chromium's own tools do under an open
    // page: said, and not made anew behind the person.
    if (!CHROMIUM) return;
    await deleteStorage(page, home.origin);
    await send(page, "after it was deleted");
    await expect(page.getByText("What the app stored on this device was deleted, so nothing is sent or received.", { exact: false })).toBeVisible({ timeout: 30_000 });
    await expect(notSent("after it was deleted")).toContainText("Not sent");
    expect(await page.evaluate(async () => (await indexedDB.databases()).map((d) => d.name))).toEqual([]);
  } finally {
    await home.end();
  }
});

test("a device whose storage closes in the middle of its move goes on, and finishes at the next start", async ({ browser }) => {
  test.setTimeout(300_000);
  const stores: StandInStore[] = [];
  const home = await oneHome(browser, 32, "km", async (context) => void stores.push(await withKeyStore(context)));
  const { page } = home;
  try {
    const store = stores[0];
    await send(page, "from before the move");
    await savesKey(page);
    await expect.poll(async () => (await lockOf(page))?.trial, { timeout: 30_000 }).toBe(true);
    let first = true;
    store.before = async () => {
      if (!first) return;
      first = false;
      await closeStorage(page, false);
      await gatewayOf(page).evaluate(() => {
        const { put } = IDBObjectStore.prototype;
        let done = false;
        // Not a message kept just before the move began.
        let moving = false;
        IDBObjectStore.prototype.put = function (value, key) {
          if (this.name === "kv" && (value?.renewing || value?.rekeying)) moving = true;
          // Each one in this run.
          if (this.name === "messages" && moving) {
            if (!done) {
              (globalThis as unknown as ClosedStorage).fresh = new WeakSet();
              this.transaction.db.close();
            }
            done = true;
            throw new DOMException("Not written.", "UnknownError");
          }
          return key === undefined ? put.call(this, value) : put.call(this, value, key);
        };
      });
    };
    await startAgain(page, store);
    await quilting(page);
    await waysOf(page).toEqual(["account", "system"]);
    for (const text of ["right after", "and later"]) {
      await send(page, text);
      await expect(log(page).locator(".message:not(.pending)", { hasText: text })).toBeVisible({ timeout: 60_000 });
    }
    expect((await storeShape(page)).cryptoKeys).not.toEqual([]);
    await startAgain(page, store);
    await quilting(page);
    for (const text of ["from before the move", "right after", "and later"]) {
      await expect(log(page).getByText(text, { exact: true })).toHaveCount(1, { timeout: 30_000 });
    }
    await expect.poll(async () => (await storeShape(page)).cryptoKeys, { timeout: 30_000 }).toEqual([]);
  } finally {
    await home.end();
  }
});

// -- Statuses between real accounts ----------------------------------------------

/// Has `context` reach the server at `origin` at its domain alone too, as an
/// address names it.
async function atItsDomain(context: BrowserContext, origin: string) {
  const { hostname } = new URL(origin);
  await context.route(
    (url) => url.host === hostname,
    (route) => route.continue({ url: route.request().url().replace(`http://${hostname}/`, `${origin}/`) }),
  );
}

const goesTo = (page: Page, place: RegExp) =>
  page.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: place }).click({ timeout: 30_000 });
const chatsOn = (page: Page) => page.getByRole("navigation", { name: "Conversations" });

/// Makes `asker` a friend of the person on `page`, whose `address` is given,
/// and opens the chat of the two on both pages.
async function befriend(asker: Page, page: Page, address: string, names: { asker: string; other: string }) {
  await goesTo(asker, /^Home/);
  await asker.getByLabel("Add a friend by their address").fill(address);
  await asker.getByRole("button", { name: "Send request" }).click();
  await goesTo(page, /^Home/);
  await chatsOn(page).getByRole("button", { name: /^Friends/ }).click();
  await page.getByRole("region", { name: "Friend requests" }).getByRole("button", { name: "Accept" }).click({ timeout: 30_000 });
  await page.getByRole("region", { name: "Your friends" }).getByRole("button", { name: "Message" }).click({ timeout: 60_000 });
  await expect(page.getByRole("log", { name: `Messages in ${names.asker}` }).getByText("Say hello!")).toBeVisible({ timeout: 60_000 });
  await page.getByRole("textbox", { name: `Message ${names.asker}` }).fill("hello there");
  await page.getByRole("textbox", { name: `Message ${names.asker}` }).press("Enter");
  await chatsOn(asker).getByRole("button", { name: new RegExp(`^${names.other}`) }).click({ timeout: 60_000 });
  await expect(asker.getByRole("log", { name: `Messages in ${names.other}` }).getByText("hello there")).toBeVisible({ timeout: 30_000 });
}

/// Quinn about to move home, with a friend, Cora, whose home is the server
/// Quinn leaves, where they talked, and who is in the next one's community
/// too.
async function friendLeftBehind(browser: Browser, ports: number, names: [string, string]) {
  const origins = names.map((name, i) => `http://${name}.localhost:${PORT + ports + i}`);
  const { context, page: cora } = await person(browser);
  const contexts = [context];
  for (const origin of origins) await atItsDomain(context, origin);
  const before = async (page: Page, invite: string) => {
    for (const origin of origins) await atItsDomain(page.context(), origin);
    await goesTo(page, /^Quilting/);
    await page.getByRole("button", { name: "Invite people" }).click();
    await cora.goto(await page.getByLabel("Community invite link").inputValue());
    await page.keyboard.press("Escape");
    await cora.getByLabel("What should people call you?").fill("Cora");
    await cora.getByLabel("Choose a password").fill("correct horse battery");
    await cora.getByRole("button", { name: "Join Quilting" }).click();
    await expect(cora.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await cora.getByRole("navigation", { name: "Servers" }).getByRole("button", { name: "Add a server" }).click();
    const add = cora.getByRole("dialog", { name: "Add a server" });
    await add.getByLabel("Invite link").fill(invite);
    await add.getByRole("button", { name: "Continue" }).click();
    await cora.getByRole("dialog", { name: "Join Yarn" }).getByRole("button", { name: "Join Yarn" }).click();
    await expect(cora.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    await befriend(cora, page, `quinn@${names[0]}.localhost`, { asker: "Cora", other: "Quinn" });
  };
  const move = await startedMove(browser, ports, names, { before });
  /// Cora's page at the next server, up to choosing how to sign in there.
  const coraMoves = async () => {
    await (await settingsOf(cora, "Account")).getByRole("button", { name: "Move home…" }).click();
    const moving = await moveHome(cora.getByRole("dialog", { name: "Move home" }));
    await expect(moving.getByRole("heading", { name: `Make ${names[1]}.localhost your home` })).toBeVisible({ timeout: 30_000 });
    await moving.getByLabel("Choose a password").fill("correct horse battery staple");
    return moving;
  };
  const end = async () => {
    for (const c of contexts) await c.close();
    await move.end();
  };
  return { ...move, cora, coraMoves, contexts, origins, end };
}

/// That `page` lists one conversation with `name` in use, and `replaced`
/// replaced ones.
async function talksIn(page: Page, name: string, replaced: number) {
  const all = chatsOn(page).getByRole("button", { name: new RegExp(`^(${name}|chat|Conversation)\\b`) });
  const old = chatsOn(page).getByRole("button", { name: new RegExp(`^${name}(, [A-Z][a-z ]+)?, replaced`) });
  await expect(old).toHaveCount(replaced, { timeout: 120_000 });
  await expect(all).toHaveCount(replaced + 1, { timeout: 30_000 });
}

/// `from` writes `text` to `other` in the conversation in use, and `to`
/// reads it in theirs.
async function reaches(from: Page, other: string, to: Page, name: string, text: string) {
  const inUse = (page: Page, who: string) =>
    chatsOn(page).getByRole("button", { name: new RegExp(`^${who}(, (?!replaced)[A-Z][a-z ]+)?(, \\d+ unread messages?)?$`) });
  await inUse(from, other).click({ timeout: 60_000 });
  await from.getByRole("textbox", { name: `Message ${other}` }).fill(text);
  await from.getByRole("textbox", { name: `Message ${other}` }).press("Enter");
  await inUse(to, name).click({ timeout: 60_000 });
  await expect(to.getByRole("log", { name: `Messages in ${name}` }).getByText(text)).toBeVisible({ timeout: 90_000 });
}

test("a friend at the home an account left keeps the one conversation, until they move too", async ({ browser }) => {
  test.setTimeout(420_000);
  const { moving, serves, there, cora, coraMoves, end } = await friendLeftBehind(browser, 90, ["ra", "rb"]);
  try {
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    await expect.poll(serves, { timeout: 60_000 }).toBe(there);
    await goesTo(moving, /^Home/);
    await reaches(cora, "Quinn", moving, "Cora", "still here");
    await expect(moving.getByRole("log", { name: "Messages in Cora" }).getByText("hello there")).toBeVisible({ timeout: 60_000 });
    await reaches(moving, "Cora", cora, "Quinn", "me too");
    // The move is settled by now, on a page opened again too.
    await moving.reload();
    await goesTo(moving, /^Home/);
    await reaches(moving, "Cora", cora, "Quinn", "opened again");
    await talksIn(moving, "Cora", 0);
    await talksIn(cora, "Quinn", 0);

    // Cora moves as well: neither lives where it is hosted any more, so it
    // starts again at her new home, for both.
    const next = await coraMoves();
    await next.getByRole("button", { name: "Move here" }).click();
    await expect(next.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    await goesTo(next, /^Home/);
    await talksIn(next, "Quinn", 1);
    await talksIn(moving, "Cora", 1);
    await reaches(next, "Quinn", moving, "Cora", "from my new home");
    await reaches(moving, "Cora", next, "Quinn", "welcome");
  } finally {
    await end();
  }
});

test("a conversation started again while a friend's home was down replaces the one hosted there, on every device of theirs", async ({ browser }) => {
  test.setTimeout(420_000);
  const { moving, cora, stopFirst, startFirst, contexts, origins, end } = await friendLeftBehind(browser, 92, ["rc", "rd"]);
  try {
    await stopFirst();
    await moving.getByRole("button", { name: "Move here" }).click();
    await expect(moving.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
    await goesTo(moving, /^Home/);
    await talksIn(moving, "Cora", 1);
    await startFirst();
    await talksIn(cora, "Quinn", 1);
    await reaches(cora, "Quinn", moving, "Cora", "found you");
    await reaches(moving, "Cora", cora, "Quinn", "good");
    await chatsOn(cora).getByRole("button", { name: /^Quinn(, [A-Z][a-z ]+)?, replaced/ }).click();
    await expect(cora.getByRole("log", { name: "Messages in Quinn" }).getByText("hello there")).toBeVisible({ timeout: 30_000 });

    const { context, page: tablet } = await person(browser);
    contexts.push(context);
    for (const origin of origins) await atItsDomain(context, origin);
    await tablet.goto(origins[0]);
    await tablet.getByLabel("Your name here").fill("cora");
    await tablet.getByRole("textbox", { name: "Password" }).fill("correct horse battery");
    await signInCode(tablet, await keptCode(cora));
    await tablet.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(tablet.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    await goesTo(tablet, /^Home/);
    await talksIn(tablet, "Quinn", 1);
    await reaches(moving, "Cora", tablet, "Quinn", "there as well");
  } finally {
    await end();
  }
});

for (const lost of [false, true]) {
  test(`two friends who both leave a home that is down end up in one conversation${lost ? ", though that home takes their invites, which nobody reads there" : ""}`, async ({ browser }) => {
    test.setTimeout(420_000);
    const { page, moving, cora, coraMoves, stopFirst, startFirst, origins, end } = await friendLeftBehind(browser, 97, ["re", "rf"]);
    // Whose invite went to the home the other left.
    const sent = new Set<BrowserContext>();
    for (const context of [page.context(), cora.context()]) {
      await context.route(
        (url) => url.hostname === new URL(origins[0]).hostname && /^\/v1\/inbox\/[^/]+$/.test(url.pathname),
        (route) => {
          if (route.request().method() !== "POST") return route.fallback();
          sent.add(context);
          return lost ? route.fulfill({ status: 204, headers: { "access-control-allow-origin": "*" } }) : route.abort();
        },
      );
    }
    try {
      const next = await coraMoves();
      await stopFirst();
      // Neither hears of the other's move, so both start it again.
      for (const open of [moving, next]) {
        await open.getByRole("button", { name: "Move here" }).click();
        await expect(open.getByRole("heading", { name: "Yarn" })).toBeVisible({ timeout: 30_000 });
        await goesTo(open, /^Home/);
      }
      await expect.poll(() => sent.size, { timeout: 60_000 }).toBe(2);
      await talksIn(moving, "Cora", 1);
      await talksIn(next, "Quinn", 1);
      // The conversation it hosts says where each went.
      await startFirst();
      // That one, and one of the two started again.
      await talksIn(moving, "Cora", 2);
      await talksIn(next, "Quinn", 2);
      await reaches(next, "Quinn", moving, "Cora", "here too");
      await reaches(moving, "Cora", next, "Quinn", "small world");
    } finally {
      await end();
    }
  });
}

/// The panel at the foot of the list, opened for `then`.
async function inStatusPanel(page: Page, then: (panel: Locator) => Promise<void>) {
  await page.locator(".me-open").click();
  const panel = page.getByRole("dialog", { name: "Your status" });
  await then(panel);
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0);
}
const choosesStatus = (page: Page, name: RegExp) => inStatusPanel(page, (panel) => panel.getByRole("radio", { name }).check());
async function saysOfThemselves(page: Page, text: string) {
  await page.locator(".me-open").click();
  await page.getByRole("dialog", { name: "Your status" }).getByRole("button", { name: /^(Set a|Change your) status message/ }).click();
  const dialog = page.getByRole("dialog", { name: "Status message" });
  await dialog.getByLabel("What's going on?").fill(text);
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toHaveCount(0);
}
/// The state a page shows of its own account; and someone in its list of
/// members, by their address.
const ownMark = (page: Page, state: string) => expect(page.locator(`.me-open .status-mark.${state}`)).toBeVisible({ timeout: 30_000 });
const memberAt = (page: Page, address: string) => page.getByRole("complementary", { name: "Members" }).locator(`button[title="${address}"]`);

test("a status holds on every device of the account, the later choice wins, and each device sounds again once do not disturb ends on another", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, here, sql, signIn, end } = await oneHome(browser, 134, "sd", async (context) => {
    await context.addInitScript(() => {
      const shown: string[] = [];
      class Recorded {
        static permission = "granted";
        static requestPermission = () => Promise.resolve("granted");
        onclick: (() => void) | null = null;
        constructor(title: string) {
          shown.push(title);
        }
        close() {}
      }
      Object.assign(globalThis, { shownNotifications: shown, Notification: Recorded });
      document.hasFocus = () => false;
    });
    await cuttable(context);
  });
  const contexts: BrowserContext[] = [];
  try {
    const made = await joinsQuilting(browser, laptop, "Pete");
    contexts.push(made.context);
    const pete = made.page;
    const phone = await signIn();
    const settings = await settingsOf(phone, "Notifications");
    await settings.getByRole("checkbox", { name: /Show notifications/ }).check();
    await settings.getByRole("combobox").first().selectOption("all");
    await closeSettings(phone);
    const quinn = (state: string) => expect(memberAt(pete, here).locator(`.status-mark.${state}`)).toBeVisible({ timeout: 30_000 });
    const quiet = () => sql("SELECT count(*) FROM home_accounts WHERE quiet_until IS NOT NULL");

    await choosesStatus(phone, /^Away/);
    await ownMark(laptop, "away");
    await quinn("away");
    await choosesStatus(laptop, /^Do not disturb/);
    await ownMark(phone, "dnd");
    await quinn("dnd");
    await expect.poll(quiet).toBe("1");

    // Chosen on the phone out of reach, before the laptop's next choice: the
    // laptop's stands, though the phone's comes to the home after it.
    const VAULT = /\/v1\/account\/vault/;
    await phone.context().route(VAULT, (route) => route.abort());
    await gatewayOf(phone).evaluate(() => {
      const g = (globalThis as any).__gateway;
      g.offline = true;
      g.release();
    });
    await choosesStatus(phone, /^Away/);
    await ownMark(phone, "away");
    await phone.waitForTimeout(1_500);
    await choosesStatus(laptop, /^Online/);
    await quinn("online");
    await choosesStatus(laptop, /^Do not disturb/);
    await quinn("dnd");
    await phone.context().unroute(VAULT);
    await gatewayOf(phone).evaluate(() => void ((globalThis as any).__gateway.offline = false));
    await expect(phone.locator(".me-open .status-mark.dnd")).toBeVisible({ timeout: 90_000 });
    await phone.waitForTimeout(5_000);
    await ownMark(laptop, "dnd");
    await quinn("dnd");
    await expect.poll(quiet, { timeout: 60_000 }).toBe("1");

    // Nothing notifies on the phone, until the laptop ends it.
    const shown = () => phone.evaluate(() => (globalThis as unknown as { shownNotifications: string[] }).shownNotifications.length);
    await send(pete, "while it is quiet");
    await expect(log(phone).getByText("while it is quiet")).toBeVisible({ timeout: 30_000 });
    await phone.waitForTimeout(1_000);
    expect(await shown()).toBe(0);
    await choosesStatus(laptop, /^Online/);
    await ownMark(phone, "online");
    await quinn("online");
    await expect.poll(quiet).toBe("0");
    await send(pete, "and now it sounds");
    await expect.poll(shown, { timeout: 30_000 }).toBe(1);
    // What the service worker goes by with the app closed.
    const covered = () =>
      phone.evaluate(
        () =>
          new Promise<unknown>((done) => {
            const opening = indexedDB.open("moose-push");
            opening.onsuccess = () => {
              const read = opening.result.transaction("names").objectStore("names").get("quiet");
              read.onsuccess = () => {
                opening.result.close();
                done(read.result ?? null);
              };
            };
          }),
      );
    await expect.poll(covered).toBe(null);
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("an account isn't away while one of its devices is used, and is once none of them is", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: laptop, here, signIn, end } = await oneHome(browser, 120, "si");
  const contexts: BrowserContext[] = [];
  try {
    const made = await joinsQuilting(browser, laptop, "Pete");
    contexts.push(made.context);
    const tablet = await signIn();
    const quinn = memberAt(made.page, here);
    await expect(quinn.locator(".status-mark.online")).toBeVisible({ timeout: 30_000 });
    // The laptop is left, and says so at its next look, 20 seconds apart.
    await laptop.clock.setSystemTime(Date.now() + 11 * 60_000);
    for (let i = 0; i < 9; i++) {
      await tablet.mouse.move(300, 300 + i);
      await tablet.waitForTimeout(5_000);
      await expect(quinn.locator(".status-mark.online")).toBeVisible();
    }
    await tablet.clock.setSystemTime(Date.now() + 11 * 60_000);
    await expect(quinn.locator(".status-mark.away")).toBeVisible({ timeout: 45_000 });
    await laptop.mouse.move(300, 300);
    await expect(quinn.locator(".status-mark.online")).toBeVisible({ timeout: 30_000 });
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("only the owner of a server's community is told how its machine is doing", async ({ browser }) => {
  test.setTimeout(180_000);
  // What install.sh writes beside the server.
  const at = (ago: number) => new Date(Date.now() - ago * 60_000).toISOString().replace(/\.\d+/, "");
  const file = `${tmpdir()}/moose-host-state-${process.pid}`;
  writeFileSync(file, `format: 1\nwritten: ${at(1)}\nruns: 0.11.0\nbackup: ${at(60)}\nbackup-failed: ${at(2)} disk-full\ndisk-used-percent: 40\n`);
  process.env.MOOSE_HOST_STATE = file;
  const home = await oneHome(browser, 124, "hs").finally(() => delete process.env.MOOSE_HOST_STATE);
  const { page: owner, end } = home;
  const contexts: BrowserContext[] = [];
  try {
    const line = (page: Page) => page.getByRole("region", { name: "Your server" });
    // Asked at a sign-in; that of the setup came before the community.
    await owner.reload();
    await expect(line(owner)).toContainText("The last backup of your server failed: its disk is full.", { timeout: 30_000 });
    const made = await joinsQuilting(browser, owner, "Pete");
    contexts.push(made.context);
    await send(made.page, "hello");
    await arrived(made.page, "hello");
    // Signed in again as a member, and asked nothing.
    await made.page.reload();
    await arrived(made.page, "hello");
    await made.page.waitForTimeout(3_000);
    await expect(line(made.page)).toHaveCount(0);
    await line(owner).getByRole("button", { name: "OK", exact: true }).click();
    await owner.reload();
    await arrived(owner, "hello");
    await expect(line(owner)).toHaveCount(0);
    writeFileSync(file, `format: 1\nwritten: ${at(1)}\nruns: 0.11.0\nbackup: ${at(60)}\nupdates: on\nupdate-stuck: ${at(2)}\n`);
    await owner.reload();
    await expect(line(owner)).toContainText("didn't work, so 0.11.0 runs on.", { timeout: 30_000 });
    await expect(line(owner).locator("code")).toHaveText("sudo moose update");
  } finally {
    for (const context of contexts) await context.close();
    await end();
    rmSync(file);
  }
});

test("someone blocked sees no status in a shared community and offline in their chat, and both again once unblocked", async ({ browser }) => {
  test.setTimeout(240_000);
  const { page: quinn, here, origin, end } = await oneHome(browser, 135, "sb", (context) => atItsDomain(context, `http://sb.localhost:${PORT + 135}`));
  const contexts: BrowserContext[] = [];
  try {
    const made = await joinsQuilting(browser, quinn, "Pete");
    contexts.push(made.context);
    const pete = made.page;
    await atItsDomain(made.context, origin);
    await choosesStatus(quinn, /^Do not disturb/);
    await saysOfThemselves(quinn, "Out sailing");
    const there = memberAt(pete, here);
    await expect(there.locator(".status-mark.dnd")).toBeVisible({ timeout: 30_000 });
    await expect(there.getByText("Out sailing")).toBeVisible({ timeout: 30_000 });
    await befriend(pete, quinn, here, { asker: "Pete", other: "Quinn" });
    const inChat = pete.locator(".peer-status");
    await expect(inChat).toContainText("Do not disturb", { timeout: 30_000 });
    await expect(inChat).toContainText("Out sailing");

    await goesTo(quinn, /^Quilting/);
    const petes = memberAt(quinn, here.replace("quinn@", "pete@"));
    await petes.click();
    await quinn.getByRole("button", { name: "Block…" }).click();
    await agree(quinn);
    await expect(quinn.getByRole("button", { name: "Unblock" })).toBeVisible({ timeout: 30_000 });
    await quinn.keyboard.press("Escape");
    await expect(inChat).toHaveText("Offline", { timeout: 30_000 });
    // Said while Pete is blocked: it never comes to him.
    await saysOfThemselves(quinn, "Away from Pete");
    await inStatusPanel(quinn, async (panel) => {
      await expect(panel.getByText("Your status isn't shown in Quilting: someone you blocked is there.")).toBeVisible({ timeout: 30_000 });
    });
    await goesTo(pete, /^Quilting/);
    await expect(there.locator(".status-mark.online")).toBeVisible({ timeout: 30_000 });
    await expect(there.locator(".member-status")).toHaveCount(0);
    await pete.reload();
    await expect(there.locator(".status-mark.online")).toBeVisible({ timeout: 30_000 });
    await pete.waitForTimeout(3_000);
    await expect(there.locator(".member-status")).toHaveCount(0);

    await petes.click();
    await quinn.getByRole("button", { name: "Unblock" }).click();
    await expect(there.locator(".status-mark.dnd")).toBeVisible({ timeout: 30_000 });
    await expect(there.getByText("Away from Pete")).toBeVisible({ timeout: 30_000 });
    await goesTo(pete, /^Home/);
    await chatsOn(pete).getByRole("button", { name: /^Quinn/ }).click();
    await expect(inChat).toContainText("Do not disturb", { timeout: 30_000 });
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

// -- From 0.17.2 (rollback.spec.ts has the rest) -----------------------------------

// E2E_OLD_APP: the web app of 0.17.2, built. MOOSE_OLD_SERVER: its server.
test("a server of 0.17.2 is updated with a device closed, which reads all that was said before, during and after", async ({ browser }) => {
  test.skip(!process.env.MOOSE_OLD_SERVER || !process.env.E2E_OLD_APP, "needs the server and the web app of 0.17.2");
  test.setTimeout(240_000);
  const s = { port: PORT + 143, domain: "uc.localhost", db: `${DB}_uc` };
  const origin = `http://${s.domain}:${s.port}`;
  freshDatabase(s.db);
  let server = await startServer(s.db, s.domain, s.port, { MOOSE_WEB_DIR: process.env.E2E_OLD_APP! }, process.env.MOOSE_OLD_SERVER!);
  const contexts: BrowserContext[] = [];
  try {
    const { context, page } = await person(browser);
    contexts.push(context);
    await page.goto(setupLink(s.db, s.domain, origin, process.env.MOOSE_OLD_SERVER!));
    await page.getByLabel("Community name").fill("Quilting");
    await page.getByLabel("What should people call you?").fill("Quinn");
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Create community" }).click();
    await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    const ruth = await joinsQuilting(browser, page, "Ruth", process.env.E2E_OLD_APP);
    contexts.push(ruth.context);
    await says(ruth.page, "first of all");
    await says(page, "from before the update");
    await page.goto("about:blank");
    await says(ruth.page, "just before");

    await stop(server);
    server = await startServer(s.db, s.domain, s.port);
    await ruth.context.unrouteAll();
    await ruth.page.reload();
    await goesTo(ruth.page, /^Quilting/);
    await says(ruth.page, "during");
    await ruth.page.goto("about:blank");
    await page.goto(origin);
    await goesTo(page, /^Quilting/);
    for (const text of ["first of all", "from before the update", "just before", "during"]) await arrived(page, text);
    await says(page, "from after the update");
    await ruth.page.goto(origin);
    await goesTo(ruth.page, /^Quilting/);
    await arrived(ruth.page, "from after the update");
    await says(ruth.page, "at last");
    await arrived(page, "at last");
  } finally {
    for (const context of contexts) await context.close();
    await stop(server);
  }
});

// -- What a server lets through ----------------------------------------------

/// The fields of a protocol message, by number: numbers and bytes.
function fieldsOf(message: Buffer): Map<number, bigint | Buffer> {
  const fields = new Map<number, bigint | Buffer>();
  let at = 0;
  const varint = () => {
    let value = 0n;
    for (let shift = 0n; ; shift += 7n) {
      const byte = message[at++];
      value |= BigInt(byte & 127) << shift;
      if (byte < 128) return value;
    }
  };
  while (at < message.length) {
    const tag = Number(varint());
    if (tag % 8 === 0) fields.set(tag >> 3, varint());
    else {
      const length = Number(varint());
      fields.set(tag >> 3, message.subarray(at, (at += length)));
    }
  }
  return fields;
}

/// A protocol message of these fields, in their order.
function messageOf(...fields: [number, bigint | Buffer][]): Buffer {
  const varint = (value: bigint) => {
    const bytes: number[] = [];
    for (; value > 127n; value >>= 7n) bytes.push(Number(value & 127n) | 128);
    return Buffer.from([...bytes, Number(value)]);
  };
  return Buffer.concat(
    fields.flatMap(([n, value]) => (typeof value === "bigint" ? [varint(BigInt(n * 8)), varint(value)] : [varint(BigInt(n * 8 + 2)), varint(BigInt(value.length)), value])),
  );
}

/// Has everyone see `channel`, signed with `seed`, in the log of the stopped
/// server that `sql` asks: as one that doesn't keep the community's rules
/// takes it from a member who can't see the channel.
function letIn(sql: (query: string) => string, seed: string, channel: bigint) {
  const key = createPrivateKey({ key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), Buffer.from(seed, "base64url")]), format: "der", type: "pkcs8" });
  const author = createPublicKey(key).export({ format: "der", type: "spki" }).subarray(-32);
  const [last, hash] = sql("SELECT sequence, encode(hash, 'hex') FROM governance_log WHERE space = 0 ORDER BY sequence DESC LIMIT 1").split("|");
  const sequence = BigInt(last) + 1n;
  const VIEW = 1n << 16n;
  const overwrite = messageOf([1, channel], [3, 0n], [5, VIEW]);
  const body = messageOf([1, sequence], [2, Buffer.from(hash, "hex")], [3, author], [4, BigInt(Math.floor(Date.now() / 1000))], [23, overwrite]);
  const entry = messageOf([1, body], [2, sign(null, Buffer.concat([Buffer.from("moose.v1 community-entry\0"), body]), key)]);
  sql(`INSERT INTO governance_log (space, sequence, hash, entry) VALUES (0, ${sequence}, '\\x${createHash("sha256").update(body).digest("hex")}', '\\x${entry.toString("hex")}')`);
}

test("the first invite ends after 7 days, and a channel made private is never seen or read by others", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, sql, end } = await oneHome(browser, 150, "pc");
  const contexts: BrowserContext[] = [];
  try {
    // The link offered at once ends; the one that doesn't is an option.
    await page.getByRole("button", { name: "Invite people" }).click();
    const dialog = page.getByRole("dialog", { name: "Invite people" });
    const first = await dialog.getByLabel("Community invite link").inputValue();
    await expect(dialog.getByLabel("Link that doesn't expire")).toHaveCount(0);
    await screen(page, "110-invite");
    await dialog.getByRole("button", { name: "Options" }).click();
    expect(await dialog.getByLabel("Link that doesn't expire").inputValue()).not.toBe(first);
    await screen(page, "111-invite-options");
    await page.setViewportSize({ width: 390, height: 800 });
    await screen(page, "111-invite-options-phone");
    await page.setViewportSize({ width: 1280, height: 720 });
    await dialog.getByRole("button", { name: "Close" }).click();
    // Opened again the same day, it offers the same one.
    const entries = sql("SELECT count(*) FROM governance_log");
    await page.getByRole("button", { name: "Invite people" }).click();
    expect(await dialog.getByLabel("Community invite link").inputValue()).toBe(first);
    await dialog.getByRole("button", { name: "Close" }).click();
    expect(sql("SELECT count(*) FROM governance_log")).toBe(entries);
    await page.getByRole("button", { name: "Community settings" }).click();
    await page.getByRole("button", { name: "Invites", exact: true }).click();
    const links = page.getByRole("dialog", { name: "Community settings" }).locator("ul.links > li");
    await expect(links).toHaveCount(2);
    await expect(links.filter({ hasText: "doesn't expire" })).toHaveCount(1);
    await page.getByRole("button", { name: "Close" }).click();

    const eve = await joinsQuilting(browser, page, "Eve");
    contexts.push(eve.context);
    const channels = (p: Page) => p.getByRole("navigation", { name: "Channels" });
    await eve.page.evaluate(() => {
      const seen: string[] = [];
      Object.assign(globalThis, { seen });
      new MutationObserver(() => /hush|New private/.test(document.body.textContent!) && seen.push(document.body.textContent!)).observe(document.body, { subtree: true, childList: true, characterData: true });
    });
    await page.getByRole("button", { name: "Create category" }).click();
    await page.getByLabel("Category name").fill("Projects");
    await page.getByRole("button", { name: "Create category" }).last().click();
    await page.getByRole("button", { name: "Create channel in Projects" }).click();
    await page.getByLabel("Channel name").fill("hush");
    await page.getByRole("checkbox", { name: /^Private/ }).check();
    await screen(page, "112-create-private");
    await page.setViewportSize({ width: 390, height: 800 });
    await screen(page, "112-create-private-phone");
    await page.setViewportSize({ width: 1280, height: 720 });
    await page.getByRole("button", { name: "Create channel" }).last().click();
    const projects = channels(page).locator("section", { has: page.getByRole("heading", { name: "Projects" }) });
    await projects.getByRole("button", { name: "hush", exact: true }).click({ timeout: 30_000 });
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(channels(page).getByRole("heading", { name: /New private channel/ })).toHaveCount(0);
    const field = page.getByRole("textbox", { name: "Message #hush" });
    await field.fill("between us");
    await field.press("Enter");
    await expect(page.getByRole("log").locator(".message:not(.pending)", { hasText: "between us" })).toBeVisible({ timeout: 30_000 });
    // What comes after it has come to Eve, and the channel never did.
    await page.getByRole("button", { name: "Create channel", exact: true }).click();
    await page.getByLabel("Channel name").fill("later");
    await page.getByRole("button", { name: "Create channel" }).last().click();
    await expect(channels(eve.page).getByRole("button", { name: "later", exact: true })).toBeVisible({ timeout: 30_000 });
    // One whose making stopped once it was there, moved by hand after that.
    const engine = page.workers().find((w) => ENGINE_WORKER.test(w.url()))!;
    const entry = (action: object, n: number) =>
      engine.evaluate((data) => void self.dispatchEvent(new MessageEvent("message", { data })), { id: 900_000 + n, request: { op: "act", action } });
    const count = () => Number(sql("SELECT max(sequence) FROM governance_log WHERE space = 0"));
    const made = async (action: object) => {
      const before = count();
      await entry(action, before);
      await expect.poll(count, { timeout: 30_000 }).toBe(before + 1);
      return before + 1;
    };
    const room = await made({ kind: "createCategory", name: "New private channel 0000" });
    await made({ kind: "setOverwrite", category: room, role: 0, allow: 0, deny: Number(P.viewChannel) });
    await made({ kind: "createChannel", name: "hushed", voice: false, category: room });
    const moves = async (to: string) => {
      await page.getByRole("button", { name: "Edit #hushed" }).click();
      const settings = page.getByRole("dialog");
      await settings.getByLabel("Category").selectOption({ label: to });
      const before = count();
      await settings.getByRole("button", { name: "Save" }).click();
      await expect.poll(count, { timeout: 30_000 }).toBeGreaterThan(before);
      await page.waitForTimeout(2_000);
      await settings.getByRole("button", { name: "Close" }).click();
    };
    // Out of the category it was closed through, once it is closed by itself.
    await moves("None");
    await moves("Projects");
    await page.getByRole("button", { name: "Create channel", exact: true }).click();
    await page.getByLabel("Channel name").fill("last");
    await page.getByRole("button", { name: "Create channel" }).last().click();
    await expect(channels(eve.page).getByRole("button", { name: "last", exact: true })).toBeVisible({ timeout: 30_000 });
    // Of the category made by hand here, empty to her, she may see the name for a moment.
    expect((await eve.page.evaluate(() => (globalThis as unknown as { seen: string[] }).seen)).filter((text) => /hush/.test(text))).toEqual([]);

    await expect(page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /Eve/ })).toHaveCount(0);
    await channels(page).getByRole("button", { name: "general", exact: true }).click();

    // Someone who manages channels and roles, and is no administrator, sees the one they make.
    await page.getByRole("button", { name: "Community settings" }).click();
    await page.getByRole("button", { name: "Roles", exact: true }).click();
    await page.getByRole("button", { name: "New role…" }).click();
    await page.getByLabel("New role name").fill("Keepers");
    await page.getByRole("button", { name: "Create", exact: true }).click();
    await page.getByRole("button", { name: "Keepers" }).click();
    for (const name of ["Manage roles", "Manage channels"]) await page.getByRole("checkbox", { name }).check();
    await page.getByRole("button", { name: "Close" }).click();
    await page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /Eve/ }).click();
    await page.getByRole("checkbox", { name: "Keepers" }).check();
    await page.getByRole("button", { name: "Close" }).click();
    await eve.page.getByRole("button", { name: "Create channel", exact: true }).click({ timeout: 30_000 });
    await eve.page.getByLabel("Channel name").fill("nook");
    await eve.page.getByRole("checkbox", { name: /^Private/ }).check();
    await eve.page.getByRole("button", { name: "Create channel" }).last().click();
    for (const p of [eve.page, page]) await expect(channels(p).getByRole("button", { name: "nook", exact: true })).toBeVisible({ timeout: 30_000 });
    await expect(eve.page.getByRole("dialog")).toHaveCount(0);
  } finally {
    for (const context of contexts) await context.close();
    await end();
  }
});

test("in channels a server let someone open, words wait and a call is left, until the person goes on or takes them out", async ({ browser }) => {
  test.skip(WEBKIT, CALLS);
  test.setTimeout(240_000);
  const livekit = LIVEKIT_PORT + 43;
  const calls = await startLiveKit(livekit, PORT + 142);
  const contexts: BrowserContext[] = [];
  let done = async () => {};
  try {
    const { page, sql, keys, restart, end } = await oneHome(browser, 142, "op", undefined, {
      MOOSE_LIVEKIT_URL: `ws://127.0.0.1:${livekit}`,
      MOOSE_LIVEKIT_API_URL: `http://127.0.0.1:${livekit}`,
      MOOSE_LIVEKIT_API_KEY: "moose",
      MOOSE_LIVEKIT_API_SECRET: "e2e-livekit-secret-of-at-least-32-characters",
    });
    done = end;
    const mallory = await joinsQuilting(browser, page, "Mallory");
    contexts.push(mallory.context);
    const channels = (p: Page) => p.getByRole("navigation", { name: "Channels" });
    const close = () => page.getByRole("button", { name: "Close" }).click();

    // Mallory manages roles, and sees neither #plans, #attic nor the call.
    await page.getByRole("button", { name: "Community settings" }).click();
    await page.getByRole("button", { name: "Roles", exact: true }).click();
    await page.getByRole("button", { name: "New role…" }).click();
    await page.getByLabel("New role name").fill("Keepers");
    await page.getByRole("button", { name: "Create", exact: true }).click();
    await page.getByRole("button", { name: "Keepers" }).click();
    await page.getByRole("checkbox", { name: "Manage roles" }).check();
    await close();
    await page.getByRole("complementary", { name: "Members" }).getByRole("button", { name: /Mallory/ }).click();
    await page.getByRole("checkbox", { name: "Keepers" }).check();
    await close();
    const setPrivate = async (name: string) => {
      await page.getByRole("button", { name: `Edit ${name}` }).click();
      await page.getByRole("button", { name: "Permissions", exact: true }).click();
      await page.getByRole("checkbox", { name: /Private channel/ }).check();
      await close();
    };
    for (const name of ["plans", "attic"]) {
      await page.getByRole("button", { name: "Create channel", exact: true }).click();
      await page.getByLabel("Channel name").fill(name);
      await page.getByRole("button", { name: "Create channel" }).last().click();
      await expect(channels(page).getByRole("button", { name, exact: true })).toBeVisible({ timeout: 30_000 });
      await setPrivate(`#${name}`);
    }
    await setPrivate("General");
    const theirs = channels(mallory.page);
    await expect(theirs.getByRole("button", { name: "general", exact: true })).toBeVisible();
    for (const name of ["plans", "attic", "Join General"]) await expect(theirs.getByRole("button", { name, exact: true })).toHaveCount(0, { timeout: 30_000 });

    // The channels made, by their place in the log: #general, the call's, and the two.
    const made = sql("SELECT sequence, encode(entry, 'hex') FROM governance_log WHERE space = 0 ORDER BY sequence")
      .split("\n")
      .map((line) => line.split("|"))
      .filter(([, entry]) => fieldsOf(fieldsOf(Buffer.from(entry, "hex")).get(1) as Buffer).has(15))
      .map(([sequence]) => BigInt(sequence));
    expect(made).toHaveLength(4);
    const { identitySeed } = await keys(mallory.page);
    await restart(() => made.slice(1).forEach((channel) => letIn(sql, identitySeed, channel)));
    await expect(theirs.getByRole("button", { name: "Join General", exact: true })).toBeVisible({ timeout: 60_000 });

    const inside = (p: Page, name: string) => p.getByRole("log", { name: `Messages in ${name}` });
    const writes = async (name: string, text: string) => {
      await channels(page).getByRole("button", { name, exact: true }).click();
      await page.getByRole("textbox", { name: `Message #${name}` }).fill(text);
      await page.getByRole("textbox", { name: `Message #${name}` }).press("Enter");
    };
    const waits = (name: string, text: string) => inside(page, name).locator(".message.pending", { hasText: text });
    const sent = (p: Page, name: string, text: string) => inside(p, name).locator(".message:not(.pending)", { hasText: text });
    const notice = page.locator(".notice.answered");
    await theirs.getByRole("button", { name: "plans", exact: true }).click();
    await writes("plans", "for the few");
    await expect(notice).toContainText(
      "Mallory let people into #plans, a channel Mallory couldn't see. What you write here waits, so they don't get to read it. Mallory can see it now. Everyone who joins will see it too. Take out everyone who shouldn't see it, or send anyway.",
      { timeout: 30_000 },
    );
    await expect(waits("plans", "for the few")).toBeVisible();
    // Elsewhere all goes on; what waits still does.
    await channels(page).getByRole("button", { name: "general", exact: true }).click();
    await says(page, "for all");
    await channels(page).getByRole("button", { name: "plans", exact: true }).click();
    await expect(waits("plans", "for the few")).toBeVisible();
    await expect(inside(mallory.page, "plans").getByText("for the few")).toHaveCount(0);
    await screen(page, "132-opened-by-a-server");
    await page.getByRole("button", { name: "Send anyway" }).click();
    await expect(sent(mallory.page, "plans", "for the few")).toBeVisible({ timeout: 30_000 });
    await expect(sent(page, "plans", "for the few")).toBeVisible();
    await expect(notice).toHaveCount(0);

    // The owner takes her out: what waited goes out, and not to her.
    await theirs.getByRole("button", { name: "attic", exact: true }).click();
    await writes("attic", "not for her");
    await expect(waits("attic", "not for her")).toBeVisible();
    await page.getByRole("button", { name: "Who can see it…" }).click();
    await page.getByRole("checkbox", { name: /Private channel/ }).check();
    await close();
    await expect(sent(page, "attic", "not for her")).toBeVisible({ timeout: 30_000 });
    await expect(notice).toHaveCount(0);
    await expect(theirs.getByRole("button", { name: "attic", exact: true })).toHaveCount(0, { timeout: 30_000 });
    await expect(mallory.page.getByText("not for her")).toHaveCount(0);

    // In a call she hears nobody until they let her.
    const bar = page.getByRole("region", { name: "Call" });
    const speaks = (p: Page, name: string) => p.getByRole("list", { name: "In General" }).locator("li.speaking", { hasText: name });
    await page.getByRole("button", { name: "Join General", exact: true }).click();
    await expect(bar).toContainText("Connected", { timeout: 30_000 });
    // It came where Mallory pressed on #attic just now: a press within half a
    // second of that is dropped as the second of a double one (ui/presses.ts).
    await mallory.page.waitForTimeout(1_000);
    await mallory.page.getByRole("button", { name: "Join General", exact: true }).click();
    await expect(bar).toContainText("Mallory let people into General, a channel Mallory couldn't see. Your voice doesn't go to them. Mallory can see it now.", { timeout: 30_000 });
    const hers = mallory.page.getByRole("region", { name: "Call" });
    await expect(hers).toContainText("Connected", { timeout: 30_000 });
    await expect(hers).toContainText("You can't hear Quinn yet.", { timeout: 30_000 });
    await expect(speaks(mallory.page, "Quinn")).toHaveCount(0);
    await expect(speaks(page, "Mallory")).toHaveCount(0);
    await screen(page, "133-call-with-who-was-let-in");
    await bar.getByRole("button", { name: "Let them hear you" }).click();
    await expect(hers).not.toContainText("You can't hear", { timeout: 30_000 });
    // Each hears the other: this shows only where a browser decrypted it.
    await expect(speaks(mallory.page, "Quinn")).toBeVisible({ timeout: 30_000 });
    await expect(speaks(page, "Mallory")).toBeVisible({ timeout: 30_000 });
  } finally {
    for (const context of contexts) await context.close();
    await done();
    await stop(calls);
  }
});

test("a change made as the connection drops is made once, or said not to be where another came first", async ({ browser }) => {
  test.setTimeout(180_000);
  const { page, sql, signIn, end } = await oneHome(browser, 146, "ch", cuttable);
  try {
    const other = await signIn();
    const entries = () => Number(sql("SELECT count(*) FROM governance_log"));
    const channel = (p: Page, name: string) => p.getByRole("navigation", { name: "Channels" }).getByRole("button", { name, exact: true });
    const renames = async (p: Page, from: string, to: string) => {
      await p.getByRole("button", { name: `Edit #${from}` }).click();
      await p.getByLabel("Channel name").fill(to);
      await p.getByRole("button", { name: "Save" }).click();
    };
    /// Renames with what is sent (mute) or answered (deaf) lost, and drops
    /// the connection then.
    const drops = async (how: "mute" | "deaf", from: string, to: string) => {
      const before = entries();
      await gatewayOf(page).evaluate((how) => void ((globalThis as any).__gateway[how] = true), how);
      await renames(page, from, to);
      if (how === "deaf") await expect.poll(entries).toBe(before + 1);
      else await page.waitForTimeout(500);
      await gatewayOf(page).evaluate(() => {
        const g = (globalThis as any).__gateway;
        g.offline = true;
        g.mute = g.deaf = false;
        g.release();
      });
    };
    const back = () => gatewayOf(page).evaluate(() => void ((globalThis as any).__gateway.offline = false));
    const lost = page.getByText("This wasn't saved");
    await expect(channel(other, "general")).toBeVisible();

    // It never left, and then: the server made it, and the answer was lost.
    for (const [how, from, to] of [["mute", "general", "knitting"], ["deaf", "knitting", "sewing"]] as const) {
      const before = entries();
      await drops(how, from, to);
      expect(entries()).toBe(before + (how === "deaf" ? 1 : 0));
      await back();
      await expect(channel(other, to)).toBeVisible({ timeout: 60_000 });
      await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
      await expect(channel(page, to)).toBeVisible({ timeout: 60_000 });
      await page.waitForTimeout(1500);
      expect(entries()).toBe(before + 1);
      await expect(lost).toHaveCount(0);
    }

    // Somebody renamed it meanwhile. What asks about a sign-in goes before.
    await page.getByRole("button", { name: "Yes", exact: true }).click();
    const before = entries();
    await drops("mute", "sewing", "weaving");
    await renames(other, "sewing", "lace");
    await expect.poll(entries).toBe(before + 1);
    await back();
    await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
    const said = page.getByText("This wasn't saved: your change to a channel. It was changed since. Check how things are now, then try again.");
    await expect(said).toBeVisible({ timeout: 60_000 });
    await expect(channel(page, "lace")).toBeVisible();
    await screen(page, "134-change-lost");
    expect(entries()).toBe(before + 1);
    // Until it is read, also by an app started anew.
    await page.reload();
    await expect(said).toBeVisible({ timeout: 30_000 });
    await page.getByRole("button", { name: "OK", exact: true }).click();
    await expect(lost).toHaveCount(0);
    await page.reload();
    await expect(channel(page, "lace")).toBeVisible({ timeout: 30_000 });
    await expect(lost).toHaveCount(0);
  } finally {
    await end();
  }
});

/// Makes each of `others` a friend of `page`, whose `address` is given, with
/// a chat of the two, and has `page` verify them.
async function verifiedFriends(page: Page, address: string, others: Record<string, Page>) {
  await goesTo(page, /^Home/);
  await chatsOn(page).getByRole("button", { name: /^Friends/ }).click();
  for (const [name, other] of Object.entries(others)) {
    // The invite it was asked for before.
    await other.keyboard.press("Escape");
    await expect(other.getByRole("dialog")).toHaveCount(0);
    await goesTo(other, /^Home/);
    await other.getByLabel("Add a friend by their address").fill(address);
    await other.getByRole("button", { name: "Send request" }).click();
    await page.getByRole("region", { name: "Friend requests" }).getByRole("listitem").filter({ hasText: name }).getByRole("button", { name: "Accept" }).click({ timeout: 60_000 });
    const row = page.getByRole("region", { name: "Your friends" }).getByRole("listitem").filter({ hasText: name });
    await expect(row.getByRole("button", { name: "Message" })).toBeVisible({ timeout: 60_000 });
    await row.getByRole("button", { name: `Verify ${name}` }).click();
    const check = page.getByRole("dialog", { name: `Verify ${name}` });
    await check.getByRole("button", { name: "Mark as verified" }).click();
    await expect(row.getByText(", verified")).toHaveCount(1);
    await page.keyboard.press("Escape");
    await expect(check).toHaveCount(0);
  }
}

test("most of the friends someone chose give their account back after 7 days, and nobody else can take it so", async ({ browser }) => {
  test.setTimeout(900_000);
  const home = await homeAndRooks(browser, 150, "fr", true);
  const { page: quinn, origin, ruth, sql, restart } = home;
  const domain = new URL(origin).hostname;
  const contexts: BrowserContext[] = [];
  const origins = [origin, `http://${home.rooks}`];
  const joins = async (name: string) => {
    const invite = await inviteFrom(quinn);
    const { context, page } = await person(browser);
    contexts.push(context);
    context.setDefaultTimeout(60_000);
    for (const o of origins) await atItsDomain(context, o);
    await page.goto(invite);
    await page.getByLabel("What should people call you?").fill(name);
    await page.getByLabel("Choose a password").fill("correct horse battery");
    await page.getByRole("button", { name: "Join Quilting" }).click();
    await expect(box(page)).toBeVisible({ timeout: 60_000 });
    return page;
  };
  try {
    for (const page of [quinn, ruth]) {
      page.context().setDefaultTimeout(60_000);
      for (const o of origins) await atItsDomain(page.context(), o);
    }
    const mira = await joins("Mira");
    const [ann, ben, cho] = [await joins("Ann"), await joins("Ben"), await joins("Cho")];
    const address = `mira@${domain}`;
    await verifiedFriends(mira, address, { Quinn: quinn, Ann: ann, Ben: ben, Cho: cho, Ruth: ruth });

    // Choosing: nobody who runs the server, and not three.
    const account = await settingsOf(mira, "Recovery");
    const choosing = mira.getByRole("dialog", { name: "Friends who can get you back in" });
    const choose = async (key: string | null, names = ["Ann", "Ben", "Cho", "Ruth"]) => {
      for (const name of names) await choosing.getByRole("checkbox", { name: new RegExp(`^${name}`) }).check();
      if (key) await choosing.getByLabel("Recovery key").fill(key);
      await choosing.getByRole("button", { name: "Choose", exact: true }).click();
      await expect(choosing).toHaveCount(0, { timeout: 30_000 });
    };
    await account.getByRole("button", { name: "Choose friends who can get you back in…" }).click();
    await expect(choosing.getByText(`Don't choose anyone who runs ${domain}.`)).toBeVisible();
    await expect(choosing.getByRole("checkbox", { name: /^Quinn/ })).toBeDisabled();
    await expect(choosing.getByText("Runs your server")).toBeVisible();
    await expect(choosing.getByText("Only I have access")).toHaveCount(0);
    for (const name of ["Ann", "Ben", "Cho"]) await choosing.getByRole("checkbox", { name: new RegExp(`^${name}`) }).check();
    await expect(choosing.getByRole("button", { name: "Choose", exact: true })).toBeDisabled();
    await choosing.getByRole("checkbox", { name: /^Ruth/ }).check();
    await expect(choosing.getByText("3 of these 4 must agree.")).toBeVisible();
    await expect(choosing.getByText(`Most of them use ${domain}.`)).toBeVisible();
    await screen(mira, "150-choose-friends");
    await phones(mira, choosing, "150-choose-friends");
    await choose(null);
    await account.locator("summary", { hasText: "Ruth" }).click({ timeout: 30_000 });
    await expect(account.getByRole("list", { name: "Friends who can get you back in" }).getByRole("listitem")).toHaveCount(4, { timeout: 30_000 });
    await screen(mira, "151-friends-chosen");

    // A new recovery key ends that, and they are chosen again in the same go.
    await account.getByRole("button", { name: "Replace recovery key…" }).click();
    await mira.getByRole("dialog", { name: "New recovery key" }).getByRole("button", { name: "Make a new key" }).click();
    await expect(mira.getByRole("dialog", { name: "Save your recovery key" })).toBeVisible({ timeout: 30_000 });
    const key = await savesKey(mira);
    await expect(choosing).toBeVisible({ timeout: 30_000 });
    expect(sql("SELECT count(*) FROM helper_sets")).toBe("0");
    await choose(key);
    expect(sql("SELECT count(*) FROM helper_slots")).toBe("4");
    await closeSettings(mira);

    // A new device asks; a device of the account stops it.
    const { context, page: fresh } = await person(browser);
    contexts.push(context);
    context.setDefaultTimeout(60_000);
    await fresh.goto(origin);
    const asks = async (page = fresh) => {
      await page.getByLabel("Your name here").fill("mira");
      await page.getByRole("button", { name: "Ask your friends" }).click();
      const code = (await page.getByLabel("Your code").textContent({ timeout: 30_000 }))!.trim();
      expect(code).toMatch(/^([0-9A-Z]{4}-){5}[0-9A-Z]{4}$/);
      return code;
    };
    await fresh.getByRole("button", { name: "Forgot your password?" }).click({ timeout: 30_000 });
    await fresh.getByRole("button", { name: "Ask your friends" }).click();
    let code = await asks();
    await screen(fresh, "152-ask-friends");
    const helps = async (page: Page) => {
      await goesTo(page, /^Home/);
      await chatsOn(page).getByRole("button", { name: /^Friends/ }).click();
      await page.getByRole("button", { name: "Help Mira get back in" }).click();
      return page.getByRole("dialog", { name: "Help Mira get back in" });
    };
    const help = await helps(ann);
    await screen(ann, "153-how-they-asked");
    await help.getByRole("button", { name: "They wrote to me" }).click();
    await expect(help.getByText("Then don't help yet.")).toBeVisible();
    await help.getByRole("button", { name: "OK" }).click();
    await helps(ann);
    await help.getByRole("button", { name: "We talked, and I knew their voice" }).click();
    await help.getByLabel("Code").fill("AAAA-BBBB-CCCC-DDDD-EEEE-FFFF");
    await help.getByRole("button", { name: "It's Mira" }).click();
    await expect(help.getByText("No device asks with that code.")).toBeVisible({ timeout: 30_000 });
    // Typed as it was heard.
    const saysYes = async (page: Page, dialog: Locator) => {
      await dialog.getByLabel("Code").fill(code.toLowerCase().replaceAll("-", " "));
      await dialog.getByRole("button", { name: "It's Mira" }).click();
      await expect(dialog).toContainText("You said that it's Mira.", { timeout: 30_000 });
      await dialog.getByRole("button", { name: "Done" }).click();
      await expect(page.getByRole("dialog")).toHaveCount(0);
    };
    await saysYes(ann, help);
    const asked = mira.getByRole("region", { name: "Your account was asked for" });
    await expect(asked.getByText("Not you? Stop it.")).toBeVisible({ timeout: 30_000 });
    await screen(mira, "154-friends-asked");
    await asked.getByRole("button", { name: "Stop it" }).click();
    await expect(asked).toHaveCount(0, { timeout: 30_000 });
    await fresh.reload();
    await expect(fresh.getByText("This has ended")).toBeVisible({ timeout: 30_000 });

    // Again, with Mira's phone lost: nobody stops it. Ann is told in the chat
    // of the two, as Mira is.
    await fresh.getByRole("button", { name: "Start again" }).click();
    code = await asks();
    await goesTo(mira, /^Home/);
    await chatsOn(mira).getByRole("button", { name: /^Ann/ }).click();
    await expect(mira.getByRole("log").getByText("Someone who says they're you asked me for help").first()).toBeVisible({ timeout: 30_000 });
    const again = await helps(ann);
    await again.getByRole("button", { name: "Mira has a new code" }).click();
    await again.getByRole("button", { name: "We met" }).click();
    await saysYes(ann, again);
    // It stands with Ann until it is handed out, and can be taken back.
    const stands = ann.getByRole("region", { name: "Helping Mira" });
    await expect(stands.getByText("You're helping Mira get back in.")).toBeVisible({ timeout: 30_000 });
    await screen(ann, "162-helping");
    await stands.getByRole("button", { name: "Take it back" }).click();
    await expect(stands).toHaveCount(0, { timeout: 30_000 });
    // It stands no more here before the home hears of it.
    await expect.poll(() => sql("SELECT count(*) FROM helper_answers"), { timeout: 30_000 }).toBe("0");
    const once = await helps(ann);
    await once.getByRole("button", { name: "We met" }).click();
    await saysYes(ann, once);
    // Each yes is told of once.
    await expect(mira.getByRole("log").getByText("Someone who says they're you asked me for help")).toHaveCount(3, { timeout: 30_000 });

    // Whoever has the phone writes to Ben, whose app hears nothing of what
    // Mira's home makes of his yes: it stands, and Mira is told.
    const writes = async (to: string, text: string) => {
      await goesTo(mira, /^Home/);
      await chatsOn(mira).getByRole("button", { name: new RegExp(`^${to}`) }).click();
      await mira.getByRole("textbox", { name: `Message ${to}` }).fill(text);
      await mira.getByRole("textbox", { name: `Message ${to}` }).press("Enter");
      await expect(mira.getByRole("log").getByText(text)).toBeVisible({ timeout: 30_000 });
    };
    const isTold = async (by: string) => {
      await goesTo(mira, /^Home/);
      await chatsOn(mira).getByRole("button", { name: new RegExp(`^${by}`) }).click();
      await expect(mira.getByRole("log").getByText("Someone who says they're you asked me for help").first()).toBeVisible({ timeout: 60_000 });
    };
    const yesesOf = () => sql("SELECT count(*) FROM helper_answers");
    await writes("Ben", "please help me");
    await goesTo(ben, /^Home/);
    await chatsOn(ben).getByRole("button", { name: /^Mira/ }).click();
    await expect(ben.getByRole("log").getByText("please help me")).toBeVisible({ timeout: 60_000 });
    const bens = await helps(ben);
    await bens.getByRole("button", { name: "We met" }).click();
    await bens.getByLabel("Code").fill(code);
    await bens.getByRole("button", { name: "It's Mira" }).click();
    await expect(bens.getByText("Someone who can write to you isn't locked out")).toBeVisible({ timeout: 30_000 });
    await screen(ben, "155-wrote-to-you");
    const reached = (route: Route) => route.request().url().replace(/\/\/[a-z]+\.localhost(:\d+)?/, `//127.0.0.1:${new URL(origin).port}`);
    const lost = async (route: Route) => {
      await route.fetch({ url: reached(route) });
      await route.abort();
    };
    await ben.context().route("**/v1/helpers/yes", lost);
    await bens.getByRole("button", { name: "Help all the same" }).click();
    await expect(bens.getByText("You said that it's Mira.")).toBeVisible({ timeout: 60_000 });
    expect(yesesOf()).toBe("2");
    await isTold("Ben");
    await ben.context().unroute("**/v1/helpers/yes", lost);

    // A home that puts another device's key in the place of this one's; and a
    // yes that doesn't reach it at first.
    // Somebody who was told the code asks too, and comes first by id.
    const theirs = "id = decode(repeat('00', 32), 'hex')";
    sql(`INSERT INTO helper_requests (name, id, set_id, key, site, wide, asked_at)
         SELECT name, decode(repeat('00', 32), 'hex'), set_id, sha256('theirs'), site, wide, asked_at FROM helper_requests WHERE state = 'waiting'`);
    const swapped = async (route: Route) => {
      const answer = await route.fetch({ url: reached(route) });
      const said = (await answer.json()) as { found: { requests: { key: string }[] } };
      for (const r of said.found.requests) r.key = Buffer.alloc(32, 7).toString("base64url");
      return route.fulfill({ response: answer, json: said });
    };
    const ruths = await helps(ruth);
    await ruths.getByRole("button", { name: "We met" }).click();
    await ruth.context().route("**/v1/helpers/look", swapped);
    await ruths.getByLabel("Code").fill(code);
    await ruths.getByRole("button", { name: "It's Mira" }).click();
    await expect(ruths.getByText("No device asks with that code.")).toBeVisible({ timeout: 30_000 });
    await ruth.context().unroute("**/v1/helpers/look", swapped);
    const cut = (route: Route) => route.abort();
    await ruth.context().route("**/v1/helpers/yes", cut);
    await saysYes(ruth, ruths);
    expect(yesesOf()).toBe("2");
    await isTold("Ruth");
    await ruth.context().unroute("**/v1/helpers/yes", cut);
    await ruth.reload();
    await expect.poll(yesesOf, { timeout: 60_000 }).toBe("3");
    expect(sql(`SELECT state FROM helper_requests WHERE ${theirs}`)).toBe("asked");
    await fresh.reload();
    await expect(fresh.getByText("3 of the 3 you need said yes.")).toBeVisible({ timeout: 30_000 });
    await screen(fresh, "156-friends-said-yes");

    // A home that says that the time is over gets nothing of the friends'
    // apps, which wait by themselves.
    const homesTimeIsOver = () => sql("UPDATE helper_requests SET waits_from = waits_from - interval '8 days', asked_at = asked_at - interval '8 days' WHERE state = 'waiting'");
    homesTimeIsOver();
    const passed = () => sql("SELECT count(*) FROM helper_answers WHERE passed IS NOT NULL");
    for (const page of [ben, ruth]) {
      await page.reload();
      await goesTo(page, /^Home/);
    }
    // Ann's app is closed for the week, in which Mira's phone writes to her.
    await ann.goto("about:blank");
    await writes("Ann", "that isn't me");
    expect(passed()).toBe("0");
    const later = async (page: Page) => {
      type Entry = { id: string; addedAt: number; yesAt: number; since: number; toldAt: number };
      if (page.url() === "about:blank") await page.goto(origin);
      const list = (await keptAccount(page)).helpers as Entry[];
      const week = 8 * 86_400_000;
      const set = list.map((e) => (e.yesAt ? { ...e, addedAt: e.addedAt + 1, yesAt: e.yesAt - week, since: e.since - week, toldAt: e.toldAt - week } : e));
      await changeKept(page, { set: { helpers: set } });
    };
    const doubts = (page: Page) => page.getByRole("region", { name: "Helping Mira" });
    await later(ann);
    await expect(doubts(ann).getByText("Mira's account wrote to you")).toBeVisible({ timeout: 60_000 });
    await screen(ann, "158-they-wrote");
    expect(passed()).toBe("0");
    await doubts(ann).getByRole("button", { name: "Go on" }).click();
    await expect.poll(passed, { timeout: 60_000 }).toBe("1");
    await later(ben);
    await doubts(ben).getByRole("button", { name: "Go on" }).click({ timeout: 60_000 });
    await expect.poll(passed, { timeout: 60_000 }).toBe("2");
    // Two of three aren't enough.
    await fresh.reload();
    await expect(fresh.getByText("3 of the 3 you need said yes.")).toBeVisible({ timeout: 30_000 });
    // The server of Ruth's chat with Mira is down: nobody knows what is there.
    await restart(async () => {
      await later(ruth);
      await expect(doubts(ruth).getByText("the app can't read your chat with Mira")).toBeVisible({ timeout: 120_000 });
      await screen(ruth, "159-chat-not-read");
      expect(passed()).toBe("2");
    });
    await expect.poll(passed, { timeout: 120_000 }).toBe("3");

    // From here on nothing is left to stop: the phone is told so, before the
    // new device looks.
    await expect(fresh.getByRole("button", { name: "Stop asking" })).toBeVisible({ timeout: 30_000 });
    await expect(fresh.getByRole("button", { name: "Sign in another way" })).toBeVisible();
    const known = mira.getByRole("region", { name: "Your recovery key may be known" });
    // It may still wait before it tries that server again.
    await expect(known.getByRole("button", { name: "Make a new key" })).toBeVisible({ timeout: 90_000 });
    await expect(asked).toHaveCount(0);
    await expect(known.getByText("Ann, Ben, and Ruth said yes to a new device")).toBeVisible({ timeout: 30_000 });
    await screen(mira, "161-key-may-be-known");
    // Whoever hasn't the key any more hears what is left to do.
    await known.getByRole("button", { name: "Make a new key" }).click();
    const makes = mira.getByRole("dialog", { name: "New recovery key" });
    await screen(mira, "163-have-you-the-key");
    await makes.getByRole("button", { name: "I don't have it" }).click();
    const lostKey = mira.getByRole("dialog", { name: "Without your recovery key" });
    await expect(lostKey.getByText("If it's gone, ask your friends yourself.")).toBeVisible();
    await screen(mira, "164-without-the-key");
    await phones(mira, lostKey, "164-without-the-key");
    await lostKey.getByRole("button", { name: "OK" }).click();
    await fresh.reload();
    await expect(fresh.getByLabel("New password")).toBeVisible({ timeout: 30_000 });
    await mira.reload();
    await expect(known).toBeVisible({ timeout: 30_000 });
    await fresh.getByLabel("New password").fill("staple battery horse");
    await screen(fresh, "157-account-given-back");
    await fresh.getByRole("button", { name: "Get my account back" }).click();
    const shown = fresh.getByRole("dialog", { name: "Save your recovery key" });
    await expect(shown).toBeVisible({ timeout: 90_000 });
    const next = await savesKey(fresh);
    expect(next).not.toBe(key);

    // The phone is signed out, and what friends gave back opens nothing.
    await expect(mira.getByRole("heading", { name: "Quilting", exact: true })).toHaveCount(0, { timeout: 60_000 });
    expect(sql("SELECT count(*) FROM account_sessions WHERE name = 'mira'")).toBe("1");
    expect(sql("SELECT count(*) FROM helper_sets")).toBe("0");
    const { context: thiefs, page: thief } = await person(browser);
    contexts.push(thiefs);
    await thief.goto(origin);
    await thief.getByRole("button", { name: "Forgot your password?" }).click({ timeout: 30_000 });
    await thief.getByRole("button", { name: "Use your recovery key" }).click();
    await thief.getByLabel("Your name here").fill("mira");
    await thief.getByLabel("Recovery key").fill(key);
    await thief.getByLabel("New password").fill("another long password");
    await thief.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(thief.getByText("don't match an account here")).toBeVisible({ timeout: 30_000 });

    // Chosen again where the key is at hand, and once more after new keys.
    const anew = fresh.getByRole("dialog", { name: "Friends who can get you back in" });
    const chooses = async (typed: string | null) => {
      for (const name of ["Ann", "Ben", "Cho", "Ruth"]) await anew.getByRole("checkbox", { name: new RegExp(`^${name}`) }).check({ timeout: 30_000 });
      if (typed) await anew.getByLabel("Recovery key").fill(typed);
      await anew.getByRole("button", { name: "Choose", exact: true }).click();
      await expect(anew).toHaveCount(0, { timeout: 30_000 });
      expect(sql("SELECT count(*) FROM helper_slots")).toBe("4");
    };
    await chooses(next);
    await (await settingsOf(fresh, "Recovery")).getByRole("button", { name: "Change keys…" }).click();
    const changing = fresh.getByRole("dialog", { name: "Change keys" });
    await changing.getByLabel("Recovery key").fill(next);
    await changing.getByLabel("New password").fill("horse staple battery");
    await changing.getByRole("button", { name: "Change keys" }).click();
    await expect(anew).toBeVisible({ timeout: 60_000 });
    expect(sql("SELECT count(*) FROM helper_sets")).toBe("0");
    await chooses(null);

    // Once more, with the new device stopped after it replaced the recovery
    // key and before the account has new keys.
    const { context: lasts, page: last } = await person(browser);
    contexts.push(lasts);
    lasts.setDefaultTimeout(60_000);
    await last.goto(origin);
    await last.getByRole("button", { name: "Forgot your password?" }).click({ timeout: 30_000 });
    await last.getByRole("button", { name: "Ask your friends" }).click();
    code = await asks(last);
    const three = [ann, ben, cho];
    for (const page of three) {
      const dialog = await helps(page);
      await dialog.getByRole("button", { name: "We met" }).click();
      // Mira's keys are new, which a friend's app hears of in the community,
      // and follows as this opens or is asked. A chat that isn't here yet
      // with the new keys is said to be unread.
      const said = dialog.getByText("You said that it's Mira.");
      const unsure = dialog.getByRole("button", { name: "Help all the same" });
      await expect(async () => {
        if (!(await said.or(unsure).first().isVisible())) {
          await dialog.getByLabel("Code").fill(code, { timeout: 5_000 });
          await dialog.getByRole("button", { name: "It's Mira" }).click({ timeout: 5_000 });
          await expect(said.or(unsure).first()).toBeVisible({ timeout: 15_000 });
        }
        if (await unsure.isVisible()) await unsure.click({ timeout: 5_000 });
        await expect(said).toBeVisible({ timeout: 15_000 });
      }).toPass({ timeout: 120_000 });
      await dialog.getByRole("button", { name: "Done" }).click();
    }
    homesTimeIsOver();
    for (const page of three) await later(page);
    for (const page of [ann, ben]) await doubts(page).getByRole("button", { name: "Go on" }).click({ timeout: 60_000 });
    await expect.poll(passed, { timeout: 60_000 }).toBe("3");
    const before = () => sql("SELECT encode(document, 'hex') FROM identities WHERE address LIKE 'mira@%' ORDER BY version DESC LIMIT 1");
    const held = before();
    await last.reload();
    await last.context().route("**/v1/account/rotate/**", cut);
    await last.getByLabel("New password").fill("battery staple horse");
    await last.getByRole("button", { name: "Get my account back" }).click();
    const unfinished = last.getByRole("region", { name: "Finish getting back in" });
    await expect(unfinished).toBeVisible({ timeout: 90_000 });
    // Replaced already: what the friends gave back opens nothing more.
    expect(before()).not.toBe(held);
    await last.reload();
    await last.context().unroute("**/v1/account/rotate/**", cut);
    await expect(unfinished).toBeVisible({ timeout: 60_000 });
    await screen(last, "160-finish");
    await unfinished.getByRole("button", { name: "Finish" }).click();
    const finishing = last.getByRole("dialog", { name: "Finish getting back in" });
    await finishing.getByRole("textbox", { name: "Password" }).fill("horse battery staple");
    await finishing.getByRole("button", { name: "Finish" }).click();
    await expect(last.getByRole("dialog", { name: "Save your recovery key" })).toBeVisible({ timeout: 90_000 });
    await savesKey(last);
    await expect(unfinished).toHaveCount(0);
    expect(sql("SELECT count(*) FROM account_sessions WHERE name = 'mira'")).toBe("1");
  } finally {
    for (const context of contexts) await context.close();
    await home.end();
  }
});

test("a stricter choice holds on every device: strangers can't ask to be friends, and notifications tell nothing", async ({ browser }) => {
  test.setTimeout(240_000);
  // An address of the server names no port.
  const s = { domain: "strict.localhost", port: PORT + 171 };
  const reach = async (context: BrowserContext) => {
    await context.route(
      (url) => url.host === s.domain,
      (route) => route.continue({ url: route.request().url().replace(`http://${s.domain}/`, `http://${s.domain}:${s.port}/`) }),
    );
  };
  const { page: laptop, origin, here, signIn, sql, end } = await oneHome(browser, 171, "strict", reach, { MOOSE_OPEN_SIGNUP: "true" });
  const other = await person(browser);
  try {
    await laptop.getByRole("button", { name: "Invite people" }).click();
    const invite = await laptop.getByLabel("Community invite link", { exact: true }).inputValue();
    await laptop.getByRole("button", { name: "Close" }).click();
    const phone = await signIn();
    const privacy = await settingsOf(laptop, "Privacy and security");
    for (const name of ["No friend requests from strangers", "Hide text and sender in notifications"]) {
      await privacy.getByRole("checkbox", { name }).click();
      await expect(privacy.getByRole("checkbox", { name })).toBeChecked();
    }
    const there = await settingsOf(phone, "Privacy and security");
    await expect(there.getByRole("checkbox", { name: "No friend requests from strangers" })).toBeChecked({ timeout: 30_000 });
    await expect(there.getByRole("checkbox", { name: "Hide text and sender in notifications" })).toBeChecked();
    await closeSettings(phone);

    await reach(other.context);
    await other.page.goto(origin);
    await other.page.getByRole("button", { name: "Create an account" }).click();
    await other.page.getByLabel("What should people call you?").fill("Sam");
    await other.page.getByLabel("Choose a password").fill("battery staple horse");
    await other.page.getByRole("button", { name: "Create account" }).click();
    await other.page.getByLabel("Add a friend by their address").fill(here, { timeout: 30_000 });
    await other.page.getByRole("button", { name: "Send request" }).click();
    await expect.poll(() => sql("SELECT count(*) FROM inbox_items"), { timeout: 30_000 }).not.toBe("0");
    await goesTo(phone, /^Home/);
    await chatsOn(phone).getByRole("button", { name: /^Friends/ }).click();
    const requests = phone.getByRole("region", { name: "Friend requests" });
    await phone.waitForTimeout(5_000);
    await expect(requests).toHaveCount(0);

    // In one community they aren't strangers any more.
    await other.page.goto(invite);
    await other.page.getByRole("button", { name: /^Join/ }).first().click({ timeout: 30_000 });
    await goesTo(other.page, /^Quilting/);
    await expect(other.page.getByRole("textbox", { name: "Message #general" })).toBeVisible({ timeout: 30_000 });
    await expect(requests).toContainText("Sam", { timeout: 30_000 });

    await phone.evaluate(() => {
      const shown: { title: string; body?: string }[] = [];
      class Recorded {
        static permission = "granted";
        static requestPermission = () => Promise.resolve("granted");
        constructor(title: string, options?: { body?: string }) {
          shown.push({ title, body: options?.body });
        }
        close() {}
      }
      Object.assign(globalThis, { shownNotifications: shown, Notification: Recorded });
    });
    await (await settingsOf(phone, "Notifications")).getByRole("checkbox", { name: "Show notifications" }).check();
    await closeSettings(phone);
    await phone.evaluate(() => {
      document.hasFocus = () => false;
      window.dispatchEvent(new Event("blur"));
    });
    const box = other.page.getByRole("textbox", { name: "Message #general" });
    await box.pressSequentially("@qu");
    await box.press("Enter");
    await box.pressSequentially("a secret plan");
    await box.press("Enter");
    const shown = () => phone.evaluate(() => (globalThis as unknown as { shownNotifications: unknown[] }).shownNotifications);
    await expect.poll(shown, { timeout: 30_000 }).toEqual([{ title: "Moose", body: "Something new arrived." }]);
  } finally {
    await other.context.close();
    await end();
  }
});

test("the person is told when too few of the friends who can get them back in are left", async ({ browser }) => {
  const { page, end } = await oneHome(browser, 160, "tf");
  try {
    const friends = await page.evaluate(() => [1, 2, 3, 4].map((n) => btoa(String.fromCharCode(...new Uint8Array(32).fill(n))).replace(/=+$/, "")));
    const all = friends.map((identity, i) => ({ identity, name: ["Ann", "Ben", "Cho", "Dan"][i], address: `f${i}@far.localhost` }));
    await page.context().route("**/v1/account/helpers", (route) =>
      route.fulfill({ json: { set: "S", needed: 3, slots: [0, 1, 2, 3].map((slot) => [slot, null]), drops_at: null, gives_at: null, given: [] } }),
    );
    const told = page.getByRole("region", { name: "Who can get you back in" });
    const left = async (n: number, addedAt: number) => {
      const on = all.map((f, i) => ({ ...f, addedAt, ...(i < n ? {} : { removedAt: addedAt + 1 }) }));
      await changeKept(page, {
        set: { friends: on, verified: all.map(({ identity }) => ({ identity, addedAt })), helpers: [{ id: "set", addedAt, set: "S", friends: all }] },
      });
      await expect(page.getByRole("heading", { name: "Quilting" })).toBeVisible({ timeout: 30_000 });
    };
    const at = Date.now();
    await left(3, at);
    await expect(told).toContainText("3 of the 4 friends who can get you back in can still help.", { timeout: 30_000 });
    await expect(told).not.toContainText("too few");
    await left(2, at + 10);
    await expect(told).toContainText("2 of the 4 friends who can get you back in can still help. That's too few: 3 must agree. Choose again.", { timeout: 30_000 });
    await screen(page, "165-too-few-friends");
    await left(4, at + 20);
    await expect(told).toHaveCount(0, { timeout: 30_000 });
  } finally {
    await end();
  }
});

test("what happened to the account is told by the home's first answer, though its connection isn't back", async ({ browser }) => {
  const { page, origin, sql, restart, end } = await oneHome(browser, 178, "nd", cuttable);
  try {
    await page.goto(origin);
    await expect(page.getByRole("heading", { name: "Quilting", exact: true })).toBeVisible({ timeout: 30_000 });
    // The first look also shows the home this device's key, after which the
    // app asks what happened anyway.
    const looks = async () => {
      await expect((await settingsOf(page, "Devices")).getByText("· This device")).toBeVisible();
      await page.keyboard.press("Escape");
    };
    await looks();
    await gatewayOf(page).evaluate(() => void ((self as unknown as { __gateway: { offline: boolean } }).__gateway.offline = true));
    await restart(() => void sql("INSERT INTO account_notices (name, kind, session) SELECT name, 'passkey-added', '' FROM home_accounts"));
    // One answer that is lost doesn't end the asking.
    let lost = 0;
    await page.context().route("**/v1/account/notices", (route) => (lost++ ? route.continue() : route.abort()));
    // Asks the home for the account's sign-ins, if nothing else did.
    await looks();
    await expect.poll(() => lost, { timeout: 10_000 }).toBeGreaterThan(0);
    await looks();
    await expect(page.getByRole("region", { name: "New passkey" })).toBeVisible({ timeout: 10_000 });
  } finally {
    await end();
  }
});

/// How the last part of getting an account back is disturbed at one of its
/// requests: the page is opened again before the server has it, or after,
/// with the answer lost; that alone; the server refuses it; or nothing gets
/// through from there on. "keys": no request for new keys does, until the page
/// is opened again.
type Disturbed = "reload" | "taken, reload" | "taken" | "cut" | "503" | "429" | "down" | "keys";
const UNFINISHED = "Finish getting back in";

/// Rounds of an account that friends give back to a new device, without the
/// friends: the test passes on what their apps would. `round` disturbs the
/// device's `at`th request from the new password on, and then goes on as a
/// person would, by what the page shows, and gives what that said.
async function comesBack(browser: Browser, port: number, name: string) {
  const home = await oneHome(browser, port, name);
  const { origin, here, sql } = home;
  const wasm = await core();
  // An account's old keys keep a document of their own.
  const document = () => Buffer.from(sql("SELECT encode(document, 'hex') FROM identities JOIN home_accounts USING (identity_key) WHERE name = 'quinn'"), "hex").toString("base64url");
  const seedOf = (n: number) => Buffer.alloc(32, n).toString("base64url");
  let identitySeed = (await home.keys(home.page)).identitySeed;
  let recovery = await savesKey(home.page);
  let current: BrowserContext | null = null;
  let nth = 0;
  const round = async (how: Disturbed, at: string) => {
    const password = `staple battery horse ${++nth}`;
    const { context, page } = await person(browser);
    const before = JSON.parse(wasm.document_info(document())) as { identity: string; recovery: string };
    let given: object | null = null;
    let asked: { token: string; key: string; asked: number } | null = null;
    await context.route("**/v1/helpers/ask", (route) => {
      asked = route.request().postDataJSON() as typeof asked;
      return route.fulfill({ json: { ended: false, yes: given ? 3 : 0, needed: 3, ready_at: 1, given } });
    });
    await page.goto(origin);
    await page.getByRole("button", { name: "Forgot your password?" }).click({ timeout: 30_000 });
    await page.getByRole("button", { name: "Ask your friends" }).click();
    await page.getByLabel("Your name here").fill("quinn");
    await page.getByRole("button", { name: "Ask your friends" }).click();
    const code = (await page.getByLabel("Your code").textContent({ timeout: 30_000 }))!.trim();
    const { token, key } = asked!;
    const id = createHash("sha256").update("moose.v1 helper-request").update(Buffer.from(token, "base64url")).digest("base64url");
    const seeds = [2, 3, 4, 5].map(seedOf);
    const made = JSON.parse(wasm.helper_set(identitySeed, here, JSON.stringify(seeds.map(wasm.public_key_of)), recovery)) as { set: string; slots: { share: string }[]; boxes: string };
    const tie = wasm.helper_tie(code, here, id, key, asked!.asked)!;
    const shares = [0, 1, 2].map((i) => [i, wasm.helper_pass(seeds[i], before.identity, here, made.set, i, made.slots[i].share, tie, key)]);
    given = { set: made.set, shares, boxes: made.boxes };
    await page.reload();
    const chosen = page.getByLabel("New password");
    await expect(chosen).toBeVisible({ timeout: 30_000 });

    let away = false;
    let reloads = false;
    const paths: string[] = [];
    const counted = (url: URL) => /^\/(v1|\.well-known)\//.test(url.pathname) && !/helpers\/ask|gateway|\/client-config/.test(url.pathname);
    await context.route(counted, async (route) => {
      const request = route.request();
      const kind = `${request.method()} ${new URL(request.url()).pathname.replace(/\/word\/.*/, "/word")}`;
      paths.push(kind);
      const n = `${paths.filter((p) => p === kind).length} ${kind}`;
      if (away && how === "down") return route.abort();
      // Nothing gets further before the page is opened again, however long
      // that takes on a busy machine: what is asked meanwhile ends with it.
      if (reloads) return;
      if (how === "keys" && at && /rotate/.test(kind)) return route.abort();
      if (n !== at) return route.fallback();
      if (how === "503") return route.fulfill({ status: 503, body: "" });
      if (how === "429") return route.fulfill({ status: 429, headers: { "retry-after": "1" }, json: { code: "RATE_LIMITED", message: "Too many tries. Wait a moment." } });
      if (how === "down") away = true;
      if (how === "taken" || how === "taken, reload") await route.fetch({ url: request.url().replace(/\/\/[a-z]+\.localhost:/, "//127.0.0.1:") }).catch(() => undefined);
      if (how === "reload" || how === "taken, reload") return void (reloads = true);
      return route.abort();
    });
    const said: string[] = [];
    const says = (what: string) => {
      if (said.at(-1) !== what) said.push(what);
    };
    const unfinished = page.getByRole("region", { name: UNFINISHED });
    const finishing = page.getByRole("dialog", { name: UNFINISHED });
    const shown = page.getByRole("dialog", { name: "Save your recovery key" });
    const heading = page.getByRole("heading", { name: "Quilting", exact: true });
    const isNew = () => (JSON.parse(wasm.document_info(document())) as { identity: string }).identity !== before.identity;
    const press = async (field: Locator, button: Locator) => {
      if (!(await button.isEnabled({ timeout: 2_000 }).catch(() => false)) && (await field.inputValue({ timeout: 2_000 }).catch(() => password)) === password) return;
      await field.fill(password, { timeout: 2_000 });
      await button.click({ timeout: 2_000 });
    };
    const until = Date.now() + 150_000;
    let since = 0;
    for (;;) {
      if (Date.now() > until) {
        const text = await page.locator("body").innerText();
        throw new Error(`stuck after ${how} at ${at} : ${said.join(" | ")}\n${paths.join("\n")}\n${text.slice(0, 1500)}`);
      }
      if (reloads) {
        says("(opened again)");
        await page.reload({ waitUntil: "commit" });
        reloads = false;
        await page.waitForLoadState();
      }
      const alerts = (await page.getByRole("alert").allInnerTexts()).join(" ");
      if (alerts) says(alerts);
      // As told, or as someone would.
      if (/Slow down|Too many/.test(alerts)) await page.waitForTimeout(Number(/in (\d+) second/.exec(alerts)?.[1] ?? 3) * 1000 + 1500);
      if (away && (said.length > 0 || Date.now() - (since ||= Date.now()) > 15_000)) {
        // Nothing gets through any more; the page is opened again like that.
        await page.reload();
        await page.waitForTimeout(3_000);
        says(`(away) ${(await page.locator("body").innerText()).replace(/\s+/g, " ").slice(0, 160)}`);
        away = false;
        at = "";
        continue;
      }
      if (how === "keys" && at && (await unfinished.isVisible())) {
        at = "";
        await page.reload();
        await unfinished.waitFor({ timeout: 60_000 }).catch(async () => {
          throw new Error(`not asked to finish: ${await page.locator("body").innerText()}`);
        });
      }
      if (await shown.isVisible()) break;
      if (await finishing.isVisible()) await press(finishing.getByRole("textbox", { name: "Password" }), finishing.getByRole("button", { name: "Finish" })).catch(() => undefined);
      else if (await unfinished.isVisible()) {
        says(UNFINISHED);
        await unfinished.getByRole("button", { name: "Finish" }).click({ timeout: 2_000 }).catch(() => undefined);
      } else if (await chosen.isVisible()) await press(chosen, page.getByRole("button", { name: "Get my account back" })).catch(() => undefined);
      else if ((await heading.isVisible()) && isNew()) break;
      await page.waitForTimeout(500);
    }
    await context.unroute(counted);
    const next = await savesKey(page);
    const after = JSON.parse(wasm.document_info(document())) as { identity: string; recovery: string };
    expect(after.identity, `${how} at ${at}`).not.toBe(before.identity);
    expect(after.recovery).toBe(wasm.recovery_public(next));
    expect(after.recovery).not.toBe(before.recovery);
    await expect(unfinished).toHaveCount(0);
    // Nothing is left of what friends passed on.
    await page.reload();
    await expect(heading).toBeVisible({ timeout: 30_000 });
    await expect(unfinished).toHaveCount(0);
    expect(sql("SELECT count(*) FROM account_sessions")).toBe("1");
    expect(
      await page.evaluate(
        () =>
          new Promise<number>((resolve) => {
            const opening = indexedDB.open("moose");
            opening.onsuccess = () => {
              const asking = opening.result.transaction("kv").objectStore("kv").count("asking");
              asking.onsuccess = () => (opening.result.close(), resolve(asking.result));
            };
          }),
      ),
      `${how} at ${at}: what friends passed on is still kept`,
    ).toBe(0);
    identitySeed = (await home.keys(page)).identitySeed;
    recovery = next;
    await current?.close();
    current = context;
    return { said };
  };
  return { ...home, round, end: async () => (await current?.close(), await home.end()) };
}

// What each round disturbs, and what the page then says. Two tests, which can
// run side by side.
for (const [when, port, name, rounds] of [
  [
    "before the account has its new recovery key",
    162,
    "cb",
    [
      // Asked to slow down, it does so by itself. First, as each round is a
      // few sign-ins more from one network.
      ["429", "1 POST /v1/account/password/change/start", null],
      // Not signed in yet; signed in; with the new password.
      ["reload", "1 POST /v1/account/recovery/login/start"],
      ["taken, reload", "1 POST /v1/account/recovery/login/finish"],
      ["taken, reload", "1 POST /v1/account/password/change/finish"],
      ["503", "1 POST /v1/account/password/change/finish"],
    ],
  ],
  [
    "once the account is here",
    239,
    "cc",
    [
      // The account is here; with a new recovery key; with new keys.
      ["reload", "1 PUT /v1/account/session/proof", UNFINISHED],
      ["keys", "all", UNFINISHED],
      ["taken, reload", "1 POST /v1/account/rotate/finish"],
      ["taken", "1 POST /v1/account/rotate/finish"],
      ["down", "1 POST /v1/account/rotate/start", UNFINISHED],
    ],
  ],
] as [string, number, string, [Disturbed, string, (string | null)?][]][]) {
  test(`the way back goes on from wherever it stopped ${when}: opened again, cut off or refused`, async ({ browser }) => {
    test.setTimeout(420_000);
    const c = await comesBack(browser, port, name);
    try {
      for (const [how, at, said] of rounds) {
        const round = await c.round(how, at);
        if (said === null) expect(round.said).toEqual([]);
        else if (said) expect(round.said.join(" "), `${how} at ${at}`).toContain(said);
      }
    } finally {
      await c.end();
    }
  });
}
