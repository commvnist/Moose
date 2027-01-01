// The service worker (sw/sw.js) over releases, in a real browser: what each
// one keeps, on a server that has only the files of the release it serves.

import { test, expect, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { fileURLToPath } from "node:url";
import { createServer as createVite, type ViteDevServer } from "vite";
import { CHROMIUM } from "./engine";

const read = (p: string) => readFileSync(new URL(p, import.meta.url), "utf8");
const NOW = read("../sw/sw.js");
/// As 0.10.0 has it, which keeps every file at once.
const OLD = read("./data/sw-0.10.0.js");
/// What only a call needs.
const CALL = ["livekit-client.esm", "callWorker", "noiseWorklet"];

let server: Server;
let origin: string;
/// The release served: its name, its worker, and whether its files for calls
/// arrive, or are waited for without end. `shut`: its page is the empty one a
/// private server gives strangers.
let serves: { name: string; worker: string; calls: boolean | "never"; shut?: boolean };
let asked: string[];

const filesOf = (name: string) => ["index", "engine", ...CALL].map((file) => `assets/${file}-${name}.js`);

test.beforeAll(async () => {
  server = createServer((request, response) => {
    const path = request.url!.slice(1);
    asked.push(path);
    const files = filesOf(serves.name);
    const say = (type: string, body: string) => response.writeHead(200, { "content-type": type, "cache-control": "no-store" }).end(body);
    if (path === "" && serves.shut) say("text/html", "");
    else if (path === "") say("text/html", `<title>a tab</title><script type="module" src="/${files[0]}"></script>`);
    else if (path === "sw.js") say("text/javascript", serves.worker.replace("__RELEASE__", JSON.stringify(serves.name)).replace("__ASSETS__", JSON.stringify(files)));
    else if (serves.calls === "never" && CALL.some((c) => path.includes(c))) return;
    else if (files.includes(path) && (serves.calls || !CALL.some((c) => path.includes(c)))) say("text/javascript", `// ${path}`);
    else if (/\.(svg|png)$/.test(path)) say("image/png", "");
    else response.writeHead(404, { "cache-control": "no-store" }).end();
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  origin = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
});
test.afterAll(() => server.close());
test.describe.configure({ mode: "serial" });

/// Has the server serve another release, and waits until its worker is in
/// charge of the tab.
async function release(page: Page, name: string, worker: string) {
  serves = { name, worker, calls: true };
  asked = [];
  if (page.url() !== origin) await page.goto(origin);
  await page.evaluate(async (name) => {
    const registration = await navigator.serviceWorker.register("/sw.js");
    await registration.update();
    const inCharge = () =>
      new Promise<string[]>((done) => {
        const channel = new MessageChannel();
        channel.port1.onmessage = (event) => done(event.data);
        // One that gives way meanwhile may never answer.
        setTimeout(() => done([]), 1_000);
        const worker = navigator.serviceWorker.controller;
        if (!worker) return done([]);
        worker.postMessage("assets", [channel.port2]);
      });
    // The worker before is asked nothing while another waits, as each question
    // may have Chromium forget that the other asked to be let in (sw/sw.js).
    while (registration.installing || registration.waiting || !(await inCharge()).some((a) => a.includes(`-${name}.`))) {
      // As the app does: one that asked while the other was busy may wait on.
      registration.waiting?.postMessage("enter");
      await new Promise((done) => setTimeout(done, 200));
    }
  }, name);
}
/// The files of release `name` the open tab still gets.
const gets = (page: Page, name: string) =>
  page.evaluate(async (files) => {
    const got = await Promise.all(files.map(async (file) => ((await fetch(`/${file}`)).ok ? [file.replace(/^assets\/|-[^-]*$/g, "")] : [])));
    return got.flat();
  }, filesOf(name));
const rest = (page: Page) => page.evaluate(() => navigator.serviceWorker.controller!.postMessage("rest"));

test("a tab of 0.10.0 left open through the update still has what a call needs", async ({ browser }) => {
  const context = await browser.newContext({ serviceWorkers: "allow" });
  const page = await context.newPage();
  await release(page, "old", OLD);
  await release(page, "new", NOW);
  expect(await gets(page, "old")).toEqual(["index", "engine", ...CALL]);
  await context.close();
});

test("what only a call needs is fetched once the app is quiet, and is there for a tab left open through the next update", async ({ browser }) => {
  const context = await browser.newContext({ serviceWorkers: "allow" });
  const page = await context.newPage();
  await release(page, "one", NOW);
  const calls = () => asked.filter((path) => CALL.some((c) => path.includes(c))).length;
  expect(calls(), "the app opens without them").toBe(0);
  // Cut off: none of them counts as kept, and they are asked for again.
  serves.calls = false;
  await rest(page);
  await expect.poll(calls).toBeGreaterThan(0);
  serves.calls = true;
  const unfinished = () => page.evaluate(async () => !!(await (await caches.open("moose-one")).match("/unfinished")));
  expect(await unfinished()).toBe(true);
  await expect
    .poll(async () => {
      await rest(page);
      return unfinished();
    })
    .toBe(false);
  // The same release's worker again, its bytes changed.
  await release(page, "one", `${NOW}\n// the same release\n`);
  expect(await unfinished()).toBe(false);
  await rest(page);
  expect(calls(), "what is kept isn't asked for again").toBe(0);
  await release(page, "two", NOW);
  expect(await gets(page, "one")).toEqual(["index", "engine", ...CALL]);
  // This one's weren't kept in time: the app itself still is.
  await release(page, "three", NOW);
  expect(await gets(page, "two")).toEqual(["index", "engine"]);
  await context.close();
});

test("a file asked for again, with a time after its name, comes from what is kept, of the release before too", async ({ browser }) => {
  const context = await browser.newContext({ serviceWorkers: "allow" });
  const page = await context.newPage();
  await release(page, "first", NOW);
  await release(page, "second", NOW);
  asked = [];
  const again = (name: string) => page.evaluate(async (file) => (await (await fetch(`/${file}?1`)).text()).trim(), filesOf(name)[1]);
  for (const name of ["first", "second"]) expect(await again(name)).toBe(`// ${filesOf(name)[1]}`);
  expect(asked).toEqual([]);
  await context.close();
});

test("files for calls that never arrive don't keep the next release out", async ({ browser }) => {
  const context = await browser.newContext({ serviceWorkers: "allow" });
  const page = await context.newPage();
  await release(page, "slow", NOW.replace(/(LATE_WAIT_MS = )[\d_]+/, "$13_000"));
  serves.calls = "never";
  await rest(page);
  await expect.poll(() => asked.filter((path) => CALL.some((c) => path.includes(c))).length).toBeGreaterThan(0);
  const late = new Promise((done) => setTimeout(() => done("still waits"), 20_000));
  expect(await Promise.race([release(page, "next", NOW).then(() => "in charge"), late])).toBe("in charge");
  await context.close();
});

test("a tab still opening as the next release takes over gets the files of its own", async ({ browser }) => {
  const context = await browser.newContext({ serviceWorkers: "allow" });
  const page = await context.newPage();
  await release(page, "opening", NOW);
  // A browser lists a tab only once its page is there: until then the next
  // release sees none.
  const unlisted = `const all = Clients.prototype.matchAll;
Clients.prototype.matchAll = function (...given) { return self.unlisted ? Promise.resolve([]) : all.apply(this, given); };
addEventListener("activate", () => { self.unlisted = true; });
`;
  await release(page, "taking", unlisted + NOW);
  // It answers before it has put the caches in order.
  await expect.poll(() => page.evaluate(() => navigator.serviceWorker.controller!.state)).toBe("activated");
  expect(await gets(page, "opening")).toEqual(["index", "engine"]);
  // They go with the release after next.
  await release(page, "after", NOW);
  await expect.poll(() => page.evaluate(() => caches.keys())).toEqual(["moose-taking", "moose-after"]);
  await context.close();
});

test("a new release that wasn't let in at its install asks once more, of a worker that runs", async ({ browser }) => {
  test.skip(!CHROMIUM, "only Chromium forgets that a worker asked, and what it does is played here");
  const context = await browser.newContext({ serviceWorkers: "allow" });
  const page = await context.newPage();
  // It notes that it runs before it answers, as the one after asks only once.
  const notes = `addEventListener("message", (event) => {
  if (event.data !== "assets") return;
  event.stopImmediatePropagation();
  event.waitUntil(caches.open("runs").then(() => event.ports[0].postMessage(ASSETS)));
});
${NOW}`;
  await release(page, "before", notes);
  await page.evaluate(() => caches.delete("runs"));
  // As Chromium does: the first time is forgotten, and only the second counts
  // after it, where the worker before runs.
  const forgets = `let times = 0;
const real = self.skipWaiting.bind(self);
self.skipWaiting = async () => { if (++times === 2 && (await caches.has("runs"))) return real(); };
${NOW}`;
  serves = { name: "after", worker: forgets, calls: true };
  const letIn = await page.evaluate(async () => {
    const registration = (await navigator.serviceWorker.getRegistration())!;
    const changed = new Promise((done) => navigator.serviceWorker.addEventListener("controllerchange", () => done("in charge")));
    void registration.update();
    const asks = setInterval(() => registration.waiting?.postMessage("enter"), 200);
    const late = new Promise((done) => setTimeout(() => done("still waits"), 15_000));
    return Promise.race([changed, late]).finally(() => clearInterval(asks));
  });
  expect(letIn).toBe("in charge");
  await context.close();
});

/// The storage of a worker that stalls: from the start, or once told to. Told
/// "slow", it takes 4 seconds.
const stalls = (worker: string, from: "start" | "told") => `let stalled = ${from === "start"}, slow = false;
addEventListener("message", (event) => { slow = event.data === "slow"; if (slow || event.data === "stall") stalled = true; });
for (const what of ["keys", "open", "match"]) {
  const real = CacheStorage.prototype[what];
  CacheStorage.prototype[what] = function (...given) { return stalled && !self.installs ? new Promise((done) => { if (slow) setTimeout(() => done(real.apply(this, given)), 4_000); }) : real.apply(this, given); };
}
addEventListener("install", (event) => { self.installs = true; });
addEventListener("activate", () => { self.installs = false; });
${worker}`;

test("the app opens where the browser's storage stalls, with the server up, and while the next release takes over", async ({ browser }) => {
  const context = await browser.newContext({ serviceWorkers: "allow" });
  const page = await context.newPage();
  await release(page, "fine", stalls(NOW, "told"));
  await page.evaluate(() => navigator.serviceWorker.controller!.postMessage("stall"));
  // Its answer to a page comes from the network; its script does after a wait.
  await page.reload({ timeout: 15_000 });
  expect(await page.title()).toBe("a tab");
  // Slow, with a server that doesn't know this browser: the kept page comes.
  await page.evaluate(() => navigator.serviceWorker.controller!.postMessage("slow"));
  serves.shut = true;
  await page.reload({ timeout: 30_000 });
  expect(await page.title()).toBe("a tab");
  serves.shut = false;
  // The next one's stalls as it takes over, and no page is answered meanwhile.
  await release(page, "next", stalls(NOW, "start"));
  await page.reload({ timeout: 15_000 });
  expect(await page.title()).toBe("a tab");
  await context.close();
});

test("a tab whose files for calls are gone knows that another release is there, and nothing else passes for one", async ({ page }) => {
  const vite: ViteDevServer = await createVite({
    root: fileURLToPath(new URL("..", import.meta.url)),
    configFile: false,
    logLevel: "error",
    cacheDir: fileURLToPath(new URL("../node_modules/.vite-offline", import.meta.url)),
    server: { host: "127.0.0.1", port: 0, hmr: false },
  });
  await vite.listen();
  try {
    const at = vite.resolvedUrls!.local[0];
    let answer: { status: number; body: string } | null = null;
    await page.route(`${at}blank`, (route) => route.fulfill({ contentType: "text/html", body: "<title>a tab</title>" }));
    await page.goto(`${at}blank`);
    await page.route(at, (route) => (answer ? route.fulfill({ ...answer, contentType: "text/html" }) : route.abort()));
    const replaced = (next: typeof answer) => {
      answer = next;
      return page.evaluate(async (from) => (await import(from)).replaced("assets/index-one.js"), "/src/offline.ts");
    };
    const names = (file: string) => `<script type="module" src="/assets/${file}"></script>`;
    expect(await replaced({ status: 200, body: names("index-two.js") })).toBe(true);
    expect(await replaced({ status: 200, body: names("index-one.js") })).toBe(false);
    expect(await replaced({ status: 200, body: "" })).toBe(false);
    expect(await replaced({ status: 502, body: names("index-two.js") })).toBe(false);
    expect(await replaced(null)).toBe(false);
  } finally {
    await vite.close();
  }
});
