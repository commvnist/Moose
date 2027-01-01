// What Chromium leaves of the databases on a disk that is really full, and then
// has a little room: on a small disk of its own, which this fills.
//   fallocate -l 1G small.img && mkfs.ext4 -q -m 0 small.img
//   sudo mount -o loop small.img /mnt/small && sudo chown $USER /mnt/small
//   MOOSE_SMALL_DISK=/mnt/small npx playwright test full-disk.spec.ts
// `MOOSE_SMALL_ROUNDS`: how often each is done.
//
// A disk that fills up as something is written can cost everything at once,
// whatever a page does after (disk.ts). So the files are copied as they are
// then, and opened where there is room: only a round in which the copy has
// everything says something of what the app did, and counts.

import { expect, test } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, rmSync, statfsSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import { FIREFOX, WEBKIT } from "./engine";
import { serveSave } from "./saveHarness";

const DISK = process.env.MOOSE_SMALL_DISK ?? "";
const ROUNDS = Number(process.env.MOOSE_SMALL_ROUNDS ?? 1);
const MB = 1_000_000;

test.skip(!DISK || FIREFOX || WEBKIT, "needs a small disk (MOOSE_SMALL_DISK), and Chromium");

/// The worker that keeps things here, as in the app: only one mends the log.
/// What it writes is small as a whole: a record of 64 KB goes into a file of
/// its own, and a disk with no room for that breaks no log.
const KEEPS = `
  import { Store } from "/src/shared/store.ts";
  import { isTorn } from "/src/shared/disk.ts";
  let store;
  const some = () => btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(3000))));
  const does = {
    open: async () => void (store = await Store.open()),
    write: (text) => store.changeWritten("me", { drafts: { [text]: { text: "" }, some: { text: some() } } }).then(() => true, () => false),
    torn: async () => isTorn(),
    kept: async () => Object.keys((await store.written("me")).drafts),
  };
  onmessage = ({ data: { id, what, text } }) => does[what](text).then((answer) => postMessage({ id, answer }), (e) => postMessage({ id, error: String(e) }));
`;

let server: ViteDevServer;
test.beforeAll(async () => {
  server = await createServer({
    root: fileURLToPath(new URL("..", import.meta.url)),
    configFile: false,
    logLevel: "error",
    cacheDir: fileURLToPath(new URL("../node_modules/.vite-disk", import.meta.url)),
    server: { host: "127.0.0.1", port: 0, hmr: false },
    plugins: [
      {
        name: "a-tab",
        configureServer: (s) => {
          s.middlewares.use("/keeps.js", (_, response) => response.setHeader("content-type", "text/javascript").end(KEEPS));
          return () => void s.middlewares.use((_, response) => response.setHeader("content-type", "text/html").end("<title>a tab</title>"));
        },
      },
    ],
  });
  await server.listen();
});
test.afterAll(() => server?.close());

const free = () => {
  const { bavail, bsize } = statfsSync(DISK);
  return bavail * bsize;
};
const filler = `${DISK}/filler`;
/// Leaves `bytes` free.
function leave(bytes: number) {
  rmSync(filler, { force: true });
  execFileSync("fallocate", ["-l", String(Math.floor(free() - bytes)), filler]);
}
/// Takes all there is.
function fill() {
  try {
    execFileSync("sh", ["-c", `cat /dev/zero >> ${filler}`], { stdio: "ignore" });
  } catch {
    // Full.
  }
}

for (const room of [24, 26, 28, 31, 34, 40, 60, 90])
  test(`nothing is lost where a full disk has ${room} MB free again`, async ({ playwright }) => {
    test.setTimeout(ROUNDS * 400_000);
    const origin = server.resolvedUrls!.local[0];
    const lost: string[] = [];
    let [counted, before] = [0, 0];
    for (let round = 1; counted < ROUNDS && round <= 4 * ROUNDS; round++) {
      const profile = `${DISK}/profile`;
      rmSync(profile, { recursive: true, force: true });
      rmSync(filler, { force: true });
      // As for a page the browser has promised to keep.
      mkdirSync(`${profile}/Default`, { recursive: true });
      const durable = { [`${origin.slice(0, -1)},*`]: { last_modified: "13300000000000000", setting: 1 } };
      writeFileSync(`${profile}/Default/Preferences`, JSON.stringify({ profile: { content_settings: { exceptions: { durable_storage: durable } } } }));
      const start = async (profile: string) => {
        const context = await playwright.chromium.launchPersistentContext(profile, { channel: "chromium" });
        const page = await context.newPage();
        page.on("console", (m) => process.env.SAYS && console.log(`    ${new Date().toISOString().slice(14, 23)} ${m.text().slice(0, 200)}`));
        await page.goto(origin);
        await page.evaluate(async () => {
          const worker = new Worker("/keeps.js", { type: "module" });
          let last = 0;
          const ask = (what: string, text = "") =>
            new Promise((done, failed) => {
              const id = ++last;
              worker.addEventListener("message", function hear({ data }) {
                if (data.id !== id) return;
                worker.removeEventListener("message", hear);
                if (data.error) failed(new Error(data.error));
                else done(data.answer);
              });
              worker.onerror = (e) => failed(new Error(`The worker failed: ${e.message}`));
              worker.postMessage({ id, what, text });
            });
          Object.assign(globalThis, { ask });
          await ask("open");
        });
        return { context, page };
      };
      const first = await start(profile);
      const write = (text: string) => first.page.evaluate((text) => (globalThis as any).ask("write", text), text);
      const stored: string[] = [];
      for (let n = 0; n < 20; n++) if (await write(`before ${n}`)) stored.push(`before ${n}`);
      expect(stored).toHaveLength(20);
      leave(2 * MB);
      setTimeout(fill, 50 * (round % 8));
      let full = false;
      for (let n = 0; !full && n < 200; n++) {
        if (await write(`filling ${n}`)) stored.push(`filling ${n}`);
        else full = true;
      }
      expect(full).toBe(true);
      const whole = [...stored];
      // The browser closes them by itself.
      await new Promise((done) => setTimeout(done, 1_000));
      expect(await first.page.evaluate(() => (globalThis as any).ask("torn"))).toBe(true);
      const copy = mkdtempSync(join(tmpdir(), "moose-copy-"));
      cpSync(`${profile}/Default/IndexedDB`, `${copy}/Default/IndexedDB`, { recursive: true });
      leave(room * MB);
      // The app looks for room, and goes on where it finds enough.
      const goes = Date.now() + 15_000;
      for (let n = 0; Date.now() < goes; n++) {
        if (await write(`little room ${n}`)) stored.push(`little room ${n}`);
        await new Promise((done) => setTimeout(done, 1_000));
      }
      if (round % 2) execFileSync("pkill", ["-9", "-f", profile]);
      await first.context.close().catch(() => {});
      rmSync(filler, { force: true });
      const gone = async (profile: string, texts: string[]) => {
        const { context, page } = await start(profile);
        const kept = new Set<string>(await page.evaluate(() => (globalThis as any).ask("kept")));
        await context.close();
        return texts.filter((text) => !kept.has(text)).length;
      };
      // It shows only at the second opening after.
      const now = [await gone(profile, stored), await gone(profile, stored)];
      const then = [await gone(copy, whole), await gone(copy, whole)];
      rmSync(copy, { recursive: true, force: true });
      console.log(`  ${room} MB, round ${round}: ${stored.length - whole.length} more stored, then gone ${now.join(", ")}; of the copy ${then.join(", ")}`);
      if (Math.max(...then) > 0) {
        before += 1;
        continue;
      }
      counted += 1;
      if (Math.max(...now) > 0) lost.push(`round ${round}: ${now.join(", then ")} of ${stored.length}`);
    }
    console.log(`${room} MB: ${counted} rounds counted, ${before} lost as the disk filled up`);
    expect(counted).toBeGreaterThan(0);
    expect(lost).toEqual([]);
  });

test("a download a full disk has no room for leaves no copy and says so", async ({ playwright }) => {
  const saving = await serveSave();
  const profile = mkdtempSync(`${DISK}/profile-`);
  const context = await playwright.chromium.launchPersistentContext(profile);
  try {
    const page = await context.newPage();
    await page.goto(saving.resolvedUrls!.local[0]);
    leave(20 * MB);
    const done = await page.evaluate(async () => {
      const [session, save] = ["/src/session.ts", "/src/log/save.ts"];
      await import(session);
      Object.assign(window, { showSaveFilePicker: undefined });
      Object.assign((window as any).t, { size: 200_000_000 });
      const { saveLarge } = await import(save);
      const failed: string | null = await saveLarge({ where: "w", channel: 1, message: 1, index: 0 }, "big.bin", { signal: new AbortController().signal, progress: () => {} }).then(
        () => null,
        (e: Error) => e.message,
      );
      const dir = await (await navigator.storage.getDirectory()).getDirectoryHandle("saving", { create: true });
      let copies = 0;
      for await (const _ of (dir as unknown as { keys(): AsyncIterable<string> }).keys()) copies++;
      return { failed, copies };
    });
    expect(done).toEqual({ failed: "This browser has no room for a file this large. Use the desktop app, or Chrome or Edge.", copies: 0 });
  } finally {
    await context.close();
    rmSync(filler, { force: true });
    rmSync(profile, { recursive: true, force: true });
    await saving.close();
  }
});
