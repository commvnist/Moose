// The check of a server's website in the real app: through Chromium's own
// network, against a server over HTTPS and releases that stand in for
// GitHub's, in the window people use.

import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { gzipSync } from "node:zlib";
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
      session.fromPartition("updates").webRequest.onBeforeRequest({ urls: ["https://github.com/*"] }, (_, answer) =>
        answer({ redirectURL: `${github}tag/v0.10.0` }),
      );
      const checks = session.fromPartition("webcheck");
      checks.webRequest.onBeforeRequest({ urls: ["https://github.com/*"] }, ({ url }, answer) =>
        answer({ redirectURL: `${origin}/releases/${url.slice(`${github}download/v`.length)}` }),
      );
      checks.setCertificateVerifyProc((_, trust) => trust(0));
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
  await expect(said).toContainText("It could send something else to someone else.");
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

test("an answer that breaks off, is too long or never comes is neither a match nor a change", async () => {
  const huge = gzipSync(Buffer.alloc(21 * 1024 * 1024));
  const cut: Change = (at, reply) => (at === "/icon.png" ? "cut" : reply);
  const long: Change = (at, reply, packed) => {
    const headers = reply.headers.filter(([n]) => n !== "Content-Encoding");
    return at === "/icon.png" && packed ? { ...reply, headers: [...headers, ["Content-Encoding", "gzip"]], body: huge } : reply;
  };
  for (const how of [cut, long]) {
    change = how;
    await expect(await check()).toContainText("didn't answer everything it was asked");
  }
  // Half a minute, made short.
  await app.evaluate(() => {
    const wait = globalThis.setTimeout;
    globalThis.setTimeout = ((run: () => void, ms: number) => wait(run, Math.min(ms, 1000))) as typeof setTimeout;
  });
  change = (at, reply) => (at === "/icon.png" ? "hang" : reply);
  await expect(await check()).toContainText("didn't answer everything it was asked");
  change = () => undefined;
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
