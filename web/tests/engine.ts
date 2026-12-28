// What a test needs of a browser in each engine it can run in: E2E_ENGINE
// names Firefox or WebKit; without it the tests drive Chromium.

import { test, webkit, type Browser, type BrowserContext, type ConsoleMessage, type Page, type Route } from "@playwright/test";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ENGINE, PREFERENCES } from "../playwright.config";

export const CHROMIUM = ENGINE === "chromium";
export const FIREFOX = ENGINE === "firefox";
export const WEBKIT = ENGINE === "webkit";
/// Playwright refuses to give Firefox a phone's page; the window's size and
/// the touch screen remain.
export const MOBILE = !FIREFOX;
/// Why no test can call in WebKit: Playwright's build for Linux lets no page
/// have a microphone, and lacks RTCRtpScriptTransform, which Safari has and
/// calls are encrypted by.
export const CALLS = "WebKit built for Linux has no microphone and can't encrypt a call";
export const RECORDS = "WebKit built for Linux records nothing";
/// The browser a test starts itself with switches of Chromium's.
export const started = (args: string[]) => (CHROMIUM ? { args } : { firefoxUserPrefs: PREFERENCES });

/// Answers a page's request by sending it on to `to`, as a server would:
/// WebKit's Playwright can't answer with a redirect.
export const sendOn = (route: Route, to: string) =>
  route.fulfill({ contentType: "text/html", body: `<script>location.replace(${JSON.stringify(to)} + location.hash)</script>` });

/// Lets pages read the clipboard; Firefox's setting does.
export const readsClipboard = async (context: BrowserContext) => {
  if (!FIREFOX) await context.grantPermissions(CHROMIUM ? ["clipboard-read", "clipboard-write"] : ["clipboard-read"]);
};

/// Safari, in which every engine's page takes itself for one that deletes what
/// isn't visited.
export const SAFARI = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

/// For a test of what the browser's caches keep over a page's end: Playwright's
/// contexts are private windows, whose caches WebKit empties with each page.
export const lasting = test.extend({
  context: async ({ context, browser }, use) => {
    if (!WEBKIT) return use(context);
    const its = await lastingContext(browser);
    await use(its);
    await its.close();
  },
});
/// One such, for a test that needs several.
export async function lastingContext(browser: Browser): Promise<BrowserContext> {
  if (!WEBKIT) return browser.newContext();
  const folder = mkdtempSync(join(tmpdir(), "lasting-"));
  const its = await webkit.launchPersistentContext(folder);
  its.on("close", () => rmSync(folder, { recursive: true, force: true }));
  return its;
}

/// Only WebKit's pages say that the browser deletes what isn't visited: put
/// off here, for a test that measures a page without a notice.
export const putsOffWebKitsNotice = async (context: BrowserContext) => {
  if (WEBKIT)
    await context.addInitScript(() => {
      try {
        const put = JSON.parse(localStorage.getItem("moose.notices") ?? "{}");
        if (!put["forgets-unvisited"]) localStorage.setItem("moose.notices", JSON.stringify({ ...put, "forgets-unvisited": { until: 8e15, times: 1 } }));
      } catch {
        // A page without storage.
      }
    });
};

/// For tests of what any browser shows: WebKit's pages say besides that it
/// deletes what isn't visited, going by the browser's name.
export const NAMED = WEBKIT ? { userAgent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36" } : {};

/// What a message in the console says. Playwright's Firefox gives an error in
/// one as "Error" alone.
export async function saidIn(message: ConsoleMessage): Promise<string> {
  if (!FIREFOX) return message.text();
  const parts = message.args().map((arg) => arg.evaluate((a) => (a instanceof Error ? `${a.name}: ${a.message}` : String(a))));
  // Its page may be gone.
  return Promise.all(parts).then((said) => said.join(" "), () => message.text());
}

/// Gives `page` a passkey authenticator of its own, with or without the PRF
/// extension.
export async function passkeys(page: Page, prf = true) {
  if (CHROMIUM) {
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("WebAuthn.enable");
    await cdp.send("WebAuthn.addVirtualAuthenticator", {
      options: {
        protocol: "ctap2",
        ctap2Version: "ctap2_1",
        transport: "internal",
        hasResidentKey: true,
        hasUserVerification: true,
        isUserVerified: true,
        automaticPresenceSimulation: true,
        hasPrf: prf,
      },
    });
    return;
  }
  // Playwright's authenticator works in every engine but knows no PRF: an
  // output is made here from the passkey's id and the salt, the same each time.
  await page.context().credentials.install();
  await page.context().addInitScript((prf) => {
    const ours = globalThis as typeof globalThis & { __prf?: true };
    if (ours.__prf || !navigator.credentials) return;
    ours.__prf = true;
    // WebKit built for Linux has no such interface at all.
    if (typeof PublicKeyCredential === "undefined") Object.assign(globalThis, { PublicKeyCredential: class {} });
    type Asked = { publicKey?: { extensions?: { prf?: { eval?: { first: BufferSource } } } } };
    type Made = (PublicKeyCredential & { getClientExtensionResults: () => unknown }) | null;
    const container = navigator.credentials as unknown as Record<"create" | "get", (asked?: Asked) => Promise<Made>>;
    for (const call of ["create", "get"] as const) {
      const plain = container[call].bind(container);
      container[call] = async (asked) => {
        const made = await plain(asked);
        const salt = asked?.publicKey?.extensions?.prf?.eval?.first;
        if (!made || !salt) return made;
        const input = new Blob([made.rawId, salt]);
        const first = await crypto.subtle.digest("SHA-256", await input.arrayBuffer());
        made.getClientExtensionResults = () => ({ prf: { ...(call === "create" ? { enabled: prf } : {}), ...(prf ? { results: { first } } : {}) } });
        return made;
      };
    }
  }, prf);
  // What was added stands from the next page on.
  if (page.url() !== "about:blank") await page.reload();
}

/// Deletes what `page`'s site has in IndexedDB, or all it stored, as a
/// browser does by itself or when asked to, not as the app does.
export async function deleteStorage(page: Page, origin: string, all = false) {
  if (CHROMIUM) {
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Storage.clearDataForOrigin", { origin, storageTypes: all ? "indexeddb,cache_storage,service_workers,file_systems" : "indexeddb" });
    await cdp.detach();
    return;
  }
  const other = await page.context().newPage();
  await other.route(`${origin}/deleting`, (route) => route.fulfill({ contentType: "text/html", body: "deleting" }));
  await other.goto(`${origin}/deleting`);
  await other.evaluate(async (all) => {
    const names = (await indexedDB.databases()).map((d) => d.name!);
    await Promise.all(names.map((name) => new Promise<void>((done, fail) => {
      const asked = indexedDB.deleteDatabase(name);
      asked.onsuccess = () => done();
      asked.onerror = () => fail(asked.error);
    })));
    if (!all) return;
    for (const name of await caches.keys()) await caches.delete(name);
    for (const worker of (await navigator.serviceWorker?.getRegistrations()) ?? []) await worker.unregister();
    const files = (await navigator.storage.getDirectory()) as FileSystemDirectoryHandle & { keys(): AsyncIterable<string> };
    for await (const name of files.keys()) await files.removeEntry(name, { recursive: true });
  }, all);
  await other.close();
}
