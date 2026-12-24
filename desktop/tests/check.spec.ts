// The check of a server's website in the real app: through Chromium's own
// network, against a server over HTTPS and releases that stand in for
// GitHub's, in the window people use.

import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { brotliCompressSync, gzipSync } from "node:zlib";
import { _electron as electron, expect, test, type ElectronApplication, type Page } from "@playwright/test";
import { keys, release, serve, webFiles, type Change } from "./website.js";

const signing = keys();
const web = webFiles("0.10.0");
const releases = { "0.10.0": release(signing, { version: "0.10.0", web, previous: "0.9.2" }), "0.9.2": release(signing, { version: "0.9.2", web: null }) };
/// What the server does to its replies, set by each test.
let change: Change = () => undefined;
let site: Awaited<ReturnType<typeof serve>>;
let app: ElectronApplication;
let page: Page;

test.beforeAll(async () => {
  site = await serve(signing.tls, web, (...reply) => change(...reply), releases);
  app = await electron.launch({
    args: ["."],
    cwd: path.resolve(import.meta.dirname, ".."),
    env: { ...process.env, XDG_CONFIG_HOME: mkdtempSync(path.join(tmpdir(), "moose-check-")) } as Record<string, string>,
  });
  await (await app.firstWindow()).waitForURL("moose-app://**");
  await app.evaluate(
    ({ session }, { origin, signers }) => {
      // GitHub's pages, the test's certificate, and the test's key.
      const github = "https://github.com/commvnist/Moose/releases/";
      const updates = session.fromPartition("updates");
      updates.webRequest.onBeforeRequest({ urls: ["https://github.com/*"] }, ({ url }, answer) => {
        const file = url.startsWith(`${github}download/v`) && url.slice(`${github}download/v`.length);
        answer({ redirectURL: file ? `${origin}/releases/${file}` : `${github}tag/v0.10.0` });
      });
      for (const its of [updates, session.fromPartition("webcheck")]) its.setCertificateVerifyProc((_, trust) => trust(0));
      const files = process.getBuiltinModule("node:fs").promises;
      const read = files.readFile;
      files.readFile = ((file: string, ...rest: []) => (String(file).endsWith("release-signers") ? Promise.resolve(signers) : read(file, ...rest))) as typeof read;
      process.getBuiltinModule("node:module").syncBuiltinESMExports();
    },
    { origin: site.origin, signers: signing.signers },
  );
  const opened = app.waitForEvent("window");
  await app.evaluate(({ Menu }) => {
    const file = Menu.getApplicationMenu()!.items.find((i) => i.label === "File")!;
    file.submenu!.items.find((i) => i.label === "Check a Server's Website…")!.click();
  });
  page = await opened;
  await expect(page.getByRole("heading", { name: "Check a server's website" })).toBeVisible();
});

test.afterAll(async () => {
  await app?.close();
  site?.stop();
  signing.remove();
});

async function check(typed = site.origin) {
  await page.getByLabel("Server").fill(typed);
  await page.getByRole("button", { name: "Check" }).click();
  await expect(page.getByRole("button", { name: "Check", exact: true })).toBeEnabled({ timeout: 60_000 });
  return page.getByRole("status");
}

test("an untouched server matches, asked as a browser would", async () => {
  change = () => undefined;
  const said = await check(new URL(site.origin).host);
  await expect(said).toContainText(`${new URL(site.origin).host} sent this computer exactly the code of Moose 0.10.0, released on 20 Jan 2027 and signed by the project.`);
  await expect(said).toContainText("A server can recognise this check and answer it differently, or send something else to someone else.");
  const ways = new Set(site.asked.filter((a) => a.path === "/sw.js").map((a) => a.headers["accept-encoding"]));
  expect([...ways].sort()).toEqual(["gzip, deflate, br, zstd", "identity"]);
  for (const { headers } of site.asked) {
    expect(headers["user-agent"]).toMatch(/^Mozilla\/5\.0 \([^)]+\) AppleWebKit\/537\.36 \(KHTML, like Gecko\) Chrome\/\d+\.0\.0\.0 Safari\/537\.36$/);
    expect(headers.cookie).toBeUndefined();
  }
  // Nothing that names the app or how it asks.
  expect(JSON.stringify(site.asked).toLowerCase()).not.toMatch(/electron|moose/);
});

test("a change is named, also one in the compressed copy or a header alone", async () => {
  change = (at, reply, packed) => (at === "/assets/index-0100.js" && packed ? { ...reply, body: gzipSync("evil()") } : reply);
  const said = await check();
  await expect(said).toContainText("The website was changed");
  await expect(said.getByRole("listitem")).toHaveText(["/assets/index-0100.js"]);
  await expect(said).toContainText("don't type your password or recovery key on that website");

  change = (at, reply) => (at === "/join" ? { ...reply, headers: [...reply.headers, ["Content-Security-Policy", "script-src *"]] } : reply);
  await expect((await check()).getByRole("listitem")).toHaveText(["/join"]);
  // A redirect counts, also one that leads to the right file.
  change = (at, reply) => {
    if (at === "/sw.js") return { status: 302, headers: [["Location", "/moved"]], body: "" };
    const headers = reply.headers.filter(([n]) => !/^content-(type|encoding)$/i.test(n));
    return at === "/moved" ? { ...reply, headers: [...headers, ["Content-Type", "text/javascript"]], body: web["sw.js"] } : reply;
  };
  await expect((await check()).getByRole("listitem")).toHaveText(["/sw.js"]);
});

test("an answer that breaks off or never comes is neither a match nor a change, one that is too long is a change", async () => {
  const huge = gzipSync(Buffer.alloc(21 * 1024 * 1024));
  const cut: Change = (at, reply) => (at === "/icon.png" ? "cut" : reply);
  const long: Change = (at, reply, packed) => {
    const headers = reply.headers.filter(([n]) => n !== "Content-Encoding");
    return at === "/icon.png" && packed ? { ...reply, headers: [...headers, ["Content-Encoding", "gzip"]], body: huge } : reply;
  };
  change = cut;
  await expect(await check()).toContainText("didn't answer everything it was asked");
  await expect(page.getByRole("status")).toContainText("a server can cause it on purpose");
  // No file of a release is so long.
  change = long;
  await expect((await check()).getByRole("listitem")).toHaveText(["/icon.png"]);
  // Half a minute, made short.
  await app.evaluate(() => {
    const wait = globalThis.setTimeout;
    globalThis.setTimeout = ((run: () => void, ms: number) => wait(run, Math.min(ms, 1000))) as typeof setTimeout;
  });
  change = (at, reply) => (at === "/icon.png" ? "hang" : reply);
  await expect(await check()).toContainText("didn't answer everything it was asked");
  // A slow one that goes on is waited for, longer than that.
  change = (at, reply, packed) => (at === "/icon.png" && !packed ? "slow" : reply);
  await expect(await check()).toContainText("The website is the released one");
  change = () => undefined;
});

test("a whole check ends in time, also where the server goes on for ever", async () => {
  change = (at, reply, packed) => (at === "/icon.png" ? "endless" : at === "/sw.js" && packed ? { ...reply, status: 404 } : reply);
  // A quarter of an hour, made short.
  await app.evaluate(() => {
    const whole = AbortSignal.timeout;
    AbortSignal.timeout = (ms) => ((AbortSignal.timeout = whole), whole.call(AbortSignal, ms / 300));
  });
  const began = Date.now();
  // What differs is said all the same.
  await expect((await check()).getByRole("listitem")).toHaveText(["/sw.js"]);
  expect(Date.now() - began).toBeGreaterThan(2500);
  expect(Date.now() - began).toBeLessThan(8000);
  change = () => undefined;
});

test("what a server sends isn't kept, so that it can't fill the memory", async () => {
  const long = Buffer.alloc(19 * 1024 * 1024);
  const packed = gzipSync(long);
  change = (at, reply, takes) => {
    const headers = reply.headers.filter(([n]) => n !== "Content-Encoding");
    return takes ? { ...reply, headers: [...headers, ["Content-Encoding", "gzip"]], body: packed } : { ...reply, headers, body: long };
  };
  await app.evaluate(() => {
    const at = globalThis as unknown as { most: number; first: number; watch: NodeJS.Timeout };
    at.first = at.most = process.memoryUsage().rss;
    at.watch = setInterval(() => (at.most = Math.max(at.most, process.memoryUsage().rss)), 10);
  });
  // Without the app itself, no more than it and the page would be asked for.
  const all = change;
  change = (at, reply, takes, headers) => (at === "/assets/index-0100.js" ? reply : all(at, reply, takes, headers));
  await expect(await check()).toContainText("The website was changed");
  const grown = await app.evaluate(() => {
    const at = globalThis as unknown as { most: number; first: number; watch: NodeJS.Timeout };
    clearInterval(at.watch);
    return (at.most - at.first) / 1024 / 1024;
  });
  expect(grown).toBeLessThan(150);
  change = () => undefined;
});

test("a server can't have the app report to another address", async () => {
  test.setTimeout(120_000);
  const other = await serve(signing.tls, web);
  const told = { group: "g", max_age: 9999, endpoints: [{ url: `${other.origin}/reports` }] };
  const log = { report_to: "g", max_age: 9999, success_fraction: 1, failure_fraction: 1 };
  change = (_, reply) => ({ ...reply, headers: [...reply.headers, ["Report-To", JSON.stringify(told)], ["NEL", JSON.stringify(log)]] });
  await expect(await check()).toContainText("The website is the released one");
  // Chromium sends such reports a minute later.
  await new Promise((done) => setTimeout(done, 75_000));
  expect(other.asked.map((a) => a.path)).toEqual([]);
  other.stop();
  change = () => undefined;
});

test("files sent as Brotli are unpacked as a page's, and compared", async () => {
  let sent = web["assets/index-0100.js"];
  change = (at, reply, _packed, headers) =>
    at === "/assets/index-0100.js" && String(headers["accept-encoding"]).includes("br")
      ? { ...reply, headers: [...reply.headers.filter(([n]) => n !== "Content-Encoding"), ["Content-Encoding", "br"]], body: brotliCompressSync(sent) }
      : reply;
  await expect(await check()).toContainText("sent this computer exactly the code of Moose 0.10.0");
  sent = Buffer.from("evil()");
  await expect((await check()).getByRole("listitem")).toHaveText(["/assets/index-0100.js"]);
  change = () => undefined;
});

test("a private server's link with its door is checked past the blank page, and an error page is told", async () => {
  const door = "0123456789abcdef0123456789abcdef";
  change = (at, reply, _packed, headers) =>
    headers.cookie === `__Host-way=${door}` ? reply : { status: at === "/" ? 200 : 404, headers: [], body: "" };
  await expect(await check()).toContainText("sent a blank page");
  await expect(await check(`${site.origin}/${door}/`)).toContainText("The website is the released one");
  // The door of the server that a link to /join is for goes to that one alone.
  await expect(await check(`${site.origin}/join?server=friend.example#code!${door}`)).toContainText("sent a blank page");
  // Not kept from one check to the next.
  await expect(await check()).toContainText("sent a blank page");
  change = (at, reply) => (at === "/invite" ? { ...reply, status: 503 } : reply);
  const said = await check();
  await expect(said).toContainText("The server sent an error page");
  await expect(said.getByRole("listitem")).toHaveText(["/invite"]);
  change = () => undefined;
});

test("the check asks as a page that Chromium itself loads", async () => {
  const paths = ["/", "/assets/a.css", "/assets/a.js", "/assets/b.js", "/assets/f.woff2", "/icon.png", "/assets/x.wasm", "/assets/worker-1.js", "/sw.js"];
  const files: Record<string, string> = {
    "/": '<!doctype html><link rel="stylesheet" href="/assets/a.css"><script type="module" src="/assets/a.js"></script><img src="/icon.png"><p style="font-family:F">x',
    "/assets/a.css": "@font-face{font-family:F;src:url(/assets/f.woff2)}",
    "/assets/a.js": 'import("/assets/b.js");new Worker("/assets/worker-1.js",{type:"module"});fetch("/assets/x.wasm");navigator.serviceWorker.register("/sw.js");',
  };
  const { createSecureServer } = await import("node:http2");
  const asked: { path: string; headers: string[] }[] = [];
  const server = createSecureServer(signing.tls, (request, response) => {
    const headers = request.rawHeaders.flatMap((name, i) => (i % 2 || name.startsWith(":") ? [] : [`${name}: ${request.rawHeaders[i + 1]}`]));
    asked.push({ path: request.url, headers });
    const type = { css: "text/css", js: "text/javascript", png: "image/png" }[request.url.split(".")[1] ?? ""] ?? "text/html";
    response.writeHead(200, { "content-type": type, "referrer-policy": "no-referrer" }).end(files[request.url] ?? "");
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const origin = `https://localhost:${(server.address() as { port: number }).port}`;
  const loaded = async (expected: number) => {
    await expect.poll(() => new Set(asked.map((a) => a.path)).size, { timeout: 15_000 }).toBeGreaterThanOrEqual(expected);
    return Object.fromEntries(asked.splice(0).map(({ path, headers }) => [path, headers]));
  };
  const { visit, brands } = await import("../src/visitor.js");
  const versions = await app.evaluate(({ BrowserWindow, session }, { origin, agent }) => {
    const its = session.fromPartition("visitor");
    its.setCertificateVerifyProc((_, trust) => trust(0));
    its.setUserAgent(agent, "en-US,en");
    const window = new BrowserWindow({ show: false, webPreferences: { session: its } });
    void window.loadURL(`${origin}/`);
    return { platform: process.platform, chrome: process.versions.chrome };
  }, { origin, agent: new Map(visit("https://a.example", "/", { platform: process.platform, chrome: await app.evaluate(() => process.versions.chrome), packed: true }).headers).get("User-Agent")! });
  const real = await loaded(paths.length);
  await app.evaluate(async ({ net, session }, { origin, requests }) => {
    const its = session.fromPartition("webcheck");
    for (const { path, headers, priority, incremental } of requests) {
      await new Promise((done, failed) => {
        const page = path === "/";
        const request = net.request({ url: origin + path, session: its, credentials: "include", cache: "no-store", redirect: "manual", ...(page ? {} : { origin }), priority, priorityIncremental: incremental });
        for (const [name, value] of headers) request.setHeader(name, value);
        request.on("response", (response) => (response.on("data", () => {}), response.on("end", () => done(null))));
        request.on("error", failed);
        request.end();
      });
    }
  }, { origin, requests: paths.map((path) => ({ path, ...visit(origin, path, { ...versions, packed: true }) })) });
  const ours = await loaded(paths.length);
  server.close();
  const version = Number(versions.chrome.split(".")[0]);
  for (const path of paths) {
    // What Electron alone does otherwise than Chrome: it names no Google
    // Chrome, and on a visit no brand at all.
    const chromium = ours[path].map((h) => h.replace(brands(version), brands(version, false))).filter((h) => path !== "/" || !h.startsWith("sec-ch-ua"));
    expect(chromium, path).toEqual(real[path]);
  }
});

test("a wrong address is said, and what the window is told is shown as text alone", async () => {
  await expect(await check("http://chat.example")).toContainText("That isn't a server's address");
  await app.evaluate(({ BrowserWindow }) => {
    const window = BrowserWindow.getAllWindows().find((w) => w.webContents.getURL().startsWith("moose-app://check/"))!;
    const evil = "<img src=x onerror=alert(1)>";
    window.webContents.ipc.removeHandler("check");
    window.webContents.ipc.handle("check", () => ({ kind: "changed", host: evil, version: evil, date: evil, newest: evil, what: Array(7).fill(evil) }));
  });
  const said = await check();
  await expect(said.getByRole("listitem")).toHaveCount(5);
  await expect(said).toContainText("And 2 more.");
  await expect(said).toContainText("<img src=x onerror=alert(1)> sent code");
  expect(await said.locator("img").count()).toBe(0);
});
