// What a first lock does to what is kept here while it is set: the store
// itself on the real disk of a real browser, with no server. Each page is a
// tab of its own. The order two things take is forced, not waited for.

import { test as base, expect, type Page } from "@playwright/test";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";

let server: ViteDevServer;

/// Opens a tab with the store open in it as `store`, and what the tests
/// share in `is`.
const test = base.extend<{ tab: () => Promise<Page> }>({
  tab: ({ context }, use) =>
    use(async () => {
      const page = await context.newPage();
      await page.goto(server.resolvedUrls!.local[0]);
      await page.evaluate(async (path) => {
        const { Store } = await import(path);
        const secret = new Uint8Array(32).fill(7);
        const is = {
          secret,
          /// Sets a first lock, a PIN.
          lock: (history: unknown = false) =>
            store.relock(
              null,
              { pin: { secret, way: { kind: "pin", salt: new Uint8Array(16), m: 1, t: 1, p: 1, digits: true } }, passkey: null },
              history,
              null,
              null,
            ),
          write: (text: string) => store.changeWritten("me", { drafts: { [text]: { text } } }),
          drafts: async () => Object.keys((await store.written("me")).drafts).sort(),
          /// Changes a byte of the record `name`, so that it doesn't open.
          spoil: async (name: string) => {
            const [[, was]] = await is.records(name);
            new Uint8Array(was.data)[0] ^= 1;
            await new Promise<void>((resolve) => {
              const asked = indexedDB.open("comvoip");
              asked.onsuccess = () => {
                asked.result.transaction("kv", "readwrite").objectStore("kv").put(was, name).onsuccess = () => {
                  asked.result.close();
                  resolve();
                };
              };
            });
            return is.bytes(was);
          },
          bytes: (sealed: any) => [...sealed.iv, ...new Uint8Array(sealed.data)],
          /// Every record kept whose name begins with `start`.
          records: (start: string) =>
            new Promise<[string, any][]>((resolve) => {
              const asked = indexedDB.open("comvoip");
              asked.onsuccess = () => {
                const all: [string, any][] = [];
                const cursor = asked.result.transaction("kv").objectStore("kv").openCursor();
                cursor.onsuccess = () => {
                  const at = cursor.result;
                  if (!at) return asked.result.close(), resolve(all);
                  if (String(at.key).startsWith(start)) all.push([String(at.key), at.value]);
                  at.continue();
                };
              };
            }),
        };
        const store = await Store.open();
        Object.assign(globalThis, { store, is });
      }, "/src/store.ts");
      return page;
    }),
});

test.beforeAll(async () => {
  server = await createServer({
    root: fileURLToPath(new URL("..", import.meta.url)),
    configFile: false,
    logLevel: "error",
    cacheDir: fileURLToPath(new URL("../node_modules/.vite-store", import.meta.url)),
    server: { host: "127.0.0.1", port: 0, hmr: false },
    plugins: [
      {
        name: "a-tab",
        configureServer: (s) => () => {
          s.middlewares.use((_, response) => response.setHeader("content-type", "text/html").end("<title>a tab</title>"));
        },
      },
    ],
  });
  await server.listen();
});
test.afterAll(() => server.close());

declare const store: any;
declare const is: any;

/// Opens the store again in a new tab, with the PIN.
async function unlocked(tab: () => Promise<Page>) {
  const page = await tab();
  await page.evaluate(() => store.unlock({ kind: "pin", secret: is.secret }, false, null));
  return page;
}

test("what was written stays when a lock is set while more is written", async ({ tab }) => {
  const page = await tab();
  await page.evaluate(async () => {
    await is.write("before");
    // The lock's write goes on until the drafts are asked for, or for a
    // second where that waits for it.
    const { put, get } = IDBObjectStore.prototype;
    let asked = false;
    let writing: Promise<void> | undefined;
    IDBObjectStore.prototype.get = function (key) {
      if (key === "drafts") asked = true;
      return get.call(this, key);
    };
    IDBObjectStore.prototype.put = function (value, key) {
      if (key === "lock" && !writing) {
        const until = performance.now() + 1000;
        writing = is.write("meanwhile");
        const hold = () => {
          if (!asked && performance.now() < until) get.call(this, "lock").onsuccess = hold;
        };
        hold();
      }
      return put.call(this, value, key);
    };
    await is.lock();
    await writing;
  });
  expect(await page.evaluate(() => is.drafts())).toEqual(["before", "meanwhile"]);
  await page.close();
  expect(await (await unlocked(tab)).evaluate(() => is.drafts())).toEqual(["before", "meanwhile"]);
});

test("what one tab wrote stays when another sets a lock", async ({ tab }) => {
  const [writes, locks] = [await tab(), await tab()];
  const kept = writes.evaluate(async () => {
    const kept: string[] = [];
    for (;;) {
      const text = String(kept.length).padStart(5, "0");
      try {
        await is.write(text);
      } catch (error) {
        return { kept, refused: (error as Error).constructor.name };
      }
      kept.push(text);
    }
  });
  await expect.poll(() => writes.evaluate(() => is.records("drafts").then((r: unknown[]) => r.length))).toBe(1);
  await locks.evaluate(() => is.lock());
  const { kept: before, refused } = await kept;
  expect(refused).toBe("StaleKey");
  expect(await locks.evaluate(() => is.drafts())).toEqual(before);
});

test("a tab that opened before another set a lock doesn't find the account gone", async ({ tab }) => {
  const [first, second] = [await tab(), await tab()];
  await first.evaluate(async () => {
    await store.save({ home: "here.example" }, []);
    await is.lock();
  });
  // Nothing found would have the app erase the messages kept here.
  const found = await second.evaluate(() => store.load().catch((error: Error) => error.constructor.name));
  expect(found).toBe("StaleKey");
});

test("what was written and doesn't open is kept as it is", async ({ tab }) => {
  const page = await tab();
  const { was, now, aside } = await page.evaluate(async () => {
    await is.write("before");
    const was = await is.spoil("drafts");
    await is.write("after");
    return { was, now: await is.drafts(), aside: (await is.records("unopened/drafts/")).map(([, r]: any) => is.bytes(r)) };
  });
  expect(now).toEqual(["after"]);
  expect(aside).toEqual([was]);
});

test("an account that doesn't open stays where it is when a lock is set", async ({ tab }) => {
  const page = await tab();
  const { was, locking, names, now } = await page.evaluate(async () => {
    await store.save({ home: "here.example" }, []);
    const was = await is.spoil("account");
    const locking = await is.lock().then(() => "set", () => "refused");
    const kept = [...(await is.records("account")), ...(await is.records("unopened/"))];
    return { was, locking, names: kept.map(([name]: any) => name), now: is.bytes(kept[0][1]) };
  });
  expect({ locking, names }).toEqual({ locking: "refused", names: ["account"] });
  expect(now).toEqual(was);
  await page.close();
  // Nor does opening the lock, which goes on with the move, find none.
  const next = await tab();
  const opening = () => store.unlock({ kind: "pin", secret: is.secret }, false, null).then(() => "opened", () => "refused");
  expect(await next.evaluate(opening)).toBe("refused");
  expect(await next.evaluate(() => is.records("account").then((r: any) => r.length))).toBe(1);
});

test("a lock can be set again once an account is forgotten", async ({ tab }) => {
  const page = await tab();
  await page.evaluate(async () => {
    await is.lock();
    await store.forget();
  });
  await page.close();
  await (await tab()).evaluate(() => is.lock());
  expect(await (await unlocked(tab)).evaluate(() => is.drafts())).toEqual([]);
});

test("what is erased while a lock is set doesn't come back", async ({ tab }) => {
  const page = await tab();
  await page.evaluate(async () => {
    await is.write("erased");
    // Erased between the reading of it and its writing under the new key.
    const { get } = IDBObjectStore.prototype;
    const encrypt = crypto.subtle.encrypt;
    let erasing: Promise<void> | undefined;
    IDBObjectStore.prototype.get = function (key) {
      if (key === "drafts" && this.transaction.mode === "readonly") erasing ??= store.eraseDrafts();
      return get.call(this, key);
    };
    crypto.subtle.encrypt = async function (...args) {
      await erasing;
      return encrypt.apply(this, args);
    };
    await is.lock();
  });
  expect(await page.evaluate(() => is.drafts())).toEqual([]);
});

test("search finds what is kept when another tab looks while a lock is set", async ({ tab }) => {
  const [first, second] = [await tab(), await tab()];
  const waiting = () =>
    first.evaluate(async () => (await navigator.locks.query()).pending!.filter((l) => l.name === "comvoip-search-index").length);
  await first.evaluate(async () => {
    const history = await store.openHistory(() => {});
    const place = { where: "here", root: "r" };
    history.keep(place, { id: 1, channel: 1, sender: 2, sentAt: 1, serverTime: 1, text: "harbour", held: null, attachments: [] });
    await history.newest(place, 1);
    await navigator.locks.request("comvoip-search-index", () => {});
    let free!: () => void;
    void navigator.locks.request("comvoip-search-index", () => new Promise<void>((resolve) => (free = resolve)));
    const look = async () => (await history.search([{ ...place, channels: [1] }], "harbour", 9, () => true)).hits.length;
    Object.assign(globalThis, { look, free: () => free(), locking: is.lock(history) });
  });
  await expect.poll(waiting).toBe(1);
  await second.evaluate(() => void store.openHistory(() => {}).catch(() => {}));
  await expect.poll(waiting).toBe(2);
  await first.evaluate(async () => {
    (globalThis as any).free();
    await (globalThis as any).locking;
  });
  await expect.poll(() => first.evaluate(() => (globalThis as any).look())).toBe(1);
});
