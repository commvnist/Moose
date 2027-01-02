// What a first lock does to what is kept here while it is set: the store
// itself on the real disk of a real browser, with no server. Each page is a
// tab of its own. The order two things take is forced, not waited for.

import { test as base, expect, type Page } from "@playwright/test";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import { watchConsole } from "./console";
import { FIREFOX, WEBKIT } from "./engine";

watchConsole();

let server: ViteDevServer;

/// Opens a tab with the store open in it as `store`, and what the tests
/// share in `is`.
const test = base.extend<{ tab: () => Promise<Page> }>({
  tab: ({ context }, use) =>
    use(async () => {
      const page = await context.newPage();
      await page.goto(server.resolvedUrls!.local[0]);
      await page.evaluate(async (path) => {
        const { Store, systemPinSecret, sha256 } = await import(path);
        // As the worker does as it starts: until told, the store waits 3 s.
        const disk = "/src/shared/disk.ts";
        const { setApp } = await import(disk);
        setApp(() => Promise.resolve(undefined), () => Promise.resolve("done"));
        const secret = new Uint8Array(32).fill(7);
        /// A secret of its own for each kind of way.
        const secrets: Record<string, Uint8Array> = {
          pin: secret,
          system: new Uint8Array(32).fill(2),
          account: new Uint8Array(32).fill(3),
          finger: new Uint8Array(32).fill(4),
          "system-pin": await systemPinSecret(secret, new Uint8Array(32).fill(2)),
        };
        const cost = { salt: new Uint8Array(16), m: 1, t: 1, p: 1 };
        const ways: Record<string, object> = {
          pin: { kind: "pin", ...cost, digits: false },
          finger: { kind: "finger", sealed: new Uint8Array([4, 4]), salt: new Uint8Array(32) },
          system: { kind: "system" },
          account: { kind: "account", item: "device-key/00" },
          "system-pin": { kind: "system-pin", ...cost },
        };
        const is = {
          secret,
          secrets,
          systemPinSecret,
          /// What the system's key store sealed, as far as the store knows.
          seal: { blob: new Uint8Array([9, 9]), hash: await sha256(secrets.system) },
          /// The way of `kind` to set, with its secret.
          way: (kind: string) => ({ secret: secrets[kind], way: ways[kind] }),
          proof: (kind: string) => ({ kind, secret: secrets[kind] }),
          keep: (kinds: string[], history: unknown = false) => store.startKeeping(kinds.map(is.way), is.seal, history, null),
          /// What opening the store as it is with `kind` says; it stays as
          /// it is.
          opens: async (kind: string, secret = secrets[kind]) => {
            const fresh = await Store.open();
            return fresh.unlock({ kind, secret }, true, null).then(
              async () => ((await fresh.load())?.home ?? "opened") as string,
              (error: Error) => error.message,
            );
          },
          /// Sets a first lock, a PIN.
          lock: (history: unknown = false) =>
            store.relock(
              null,
              { pin: { secret, way: { kind: "pin", salt: new Uint8Array(16), m: 1, t: 1, p: 1, digits: true } } },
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
            await is.put(name, was);
            return is.bytes(was);
          },
          put: (name: string, value: unknown) =>
            new Promise<void>((resolve) => {
              const asked = indexedDB.open("moose");
              asked.onsuccess = () => {
                asked.result.transaction("kv", "readwrite").objectStore("kv").put(value, name).onsuccess = () => {
                  asked.result.close();
                  resolve();
                };
              };
            }),
          /// Has `change` made to what is noted of the kept messages, and to them.
          inMeta: (change: (meta: IDBObjectStore) => void) =>
            new Promise<void>((resolve) => {
              const asked = indexedDB.open("moose-history");
              asked.onsuccess = () => {
                const tx = asked.result.transaction(["meta", "messages"], "readwrite");
                change(tx.objectStore("meta"));
                tx.oncomplete = () => (asked.result.close(), resolve());
              };
            }),
          bytes: (sealed: any) => [...sealed.iv, ...new Uint8Array(sealed.data)],
          /// Every record kept whose name begins with `start`.
          records: (start: string) =>
            new Promise<[string, any][]>((resolve) => {
              const asked = indexedDB.open("moose");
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
      }, "/src/shared/store.ts");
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

const place = { where: "here", root: "r" };
const message = (id: number, text: string) => ({ id, channel: 1, sender: 2, sentAt: 1, serverTime: 1, text, held: null, attachments: [] });

for (const cut of [false, true]) {
  test(`a message not written yet stays over a first lock${cut ? " cut short" : ""}`, async ({ tab }) => {
    const page = await tab();
    const locked = await page.evaluate(
      async ([place, m, cut]) => {
        const { put, get } = IDBObjectStore.prototype;
        IDBObjectStore.prototype.put = function (value, key) {
          if (this.name === "messages") throw new DOMException("broken", "UnknownError");
          return put.call(this, value, key);
        };
        const history = await store.openHistory(() => {});
        history.keep(place, m);
        await store.save({ home: "here.example" }, []);
        if (cut) {
          // The tab ends once the account is under the new key.
          const failing = IDBObjectStore.prototype.put;
          let moved = false;
          IDBObjectStore.prototype.put = function (value, key) {
            if (key === "account@2") moved = true;
            return failing.call(this, value, key);
          };
          IDBObjectStore.prototype.get = function (key) {
            if (moved && this.transaction.mode === "readonly") throw new Error("the tab ended");
            return get.call(this, key);
          };
        }
        return is.lock(history).then(() => "set", (error: Error) => error.message);
      },
      [place, message(1, "kept"), cut] as const,
    );
    expect(locked).toBe(cut ? "the tab ended" : "set");
    await page.close();
    const found = await (await unlocked(tab)).evaluate(async (place) => {
      const history = await store.openHistory(() => {});
      return (await history.newest(place, 9)).messages.map((m: any) => m.text);
    }, place);
    expect(found).toEqual(["kept"]);
  });
}

test("what takes the place of a record, a key or a copy is written through to the disk", async ({ tab }) => {
  const loose = await (await tab()).evaluate(
    async ([place, m]) => {
      const { put } = IDBObjectStore.prototype;
      const seen: [string, string][] = [];
      IDBObjectStore.prototype.put = function (value, key) {
        const name = this.name === "messages" ? "a message" : String(key);
        if (this.name === "messages" || this.name === "kv") seen.push([name, this.transaction.durability]);
        return key === undefined ? put.call(this, value) : put.call(this, value, key);
      };
      const history = await store.openHistory(() => {});
      history.keep(place, m);
      while (history.unwritten().length > 0) await new Promise((r) => setTimeout(r, 20));
      await store.save({ ...(await store.load()), home: "home.example" }, []);
      // Small, it stays with the others; large, it gets a file of its own.
      await is.write("few words");
      await store.changeWritten("me", { drafts: { long: { text: "long ".repeat(20_000) } } });
      await is.lock(history);
      const must = ["a message", "account", "account@2", "lock"];
      return {
        seen: must.filter((name) => seen.some(([n]) => n === name)),
        loose: seen.filter(([name, how]) => must.includes(name) && how !== "strict"),
        drafts: seen.filter(([name]) => name === "drafts").map(([, how]) => how === "strict"),
      };
    },
    [place, message(1, "kept")] as const,
  );
  expect(loose).toEqual({ seen: ["a message", "account", "account@2", "lock"], loose: [], drafts: [false, true] });
});

test("after a failover the new server's messages take the place of those its copy lacked, in one write and with their pictures", async ({ tab }) => {
  const pictured = (id: number, text: string, ref: string) => ({ ...message(id, text), ref, attachments: [{ blob: `b${ref}`, readSecret: "s", key: "k", name: "p.png", type: "image/png", size: 3 }] });
  const found = await (await tab()).evaluate(
    async ([place, old, first, fresh]) => {
      const history = await store.openHistory(() => {});
      const written = async () => {
        while (history.unwritten().length > 0) await new Promise((r) => setTimeout(r, 20));
      };
      const { sideOf } = await import("/src/shared/store.ts" as string);
      const [one, two] = [sideOf(place, 10), sideOf(place, 20)];
      for (const m of old) history.keep(place, m);
      for (const m of first) history.keep(one, m);
      for (const m of fresh) history.keep(two, m);
      await written();
      await history.keepFile(place, 1, 4, 0, "bfour", new Uint8Array([4]));
      await history.keepFile(two, 1, 5, 0, "bnew", new Uint8Array([5]));
      const writes: string[] = [];
      const { transaction } = IDBDatabase.prototype;
      IDBDatabase.prototype.transaction = function (names, mode, options) {
        const tx = transaction.call(this, names, mode, options);
        if (this.name === "moose-history" && mode === "readwrite") writes.push(tx.durability);
        return tx;
      };
      await history.settle(place, 1, 2, [one, two], 20);
      IDBDatabase.prototype.transaction = transaction;
      const now = async () => (await history.newest(place, 99)).messages.map((m: any) => [m.id, m.text]);
      const after = await now();
      await history.settle(place, 1, 2, [one, two], 20);
      return {
        after,
        twice: await now(),
        beside: [...(await history.newest(one, 9)).messages, ...(await history.newest(two, 9)).messages].length,
        pictures: [await history.file(place, 1, 3, 0, "bfour"), await history.file(place, 1, 5, 0, "bnew")].map((x) => x && [...x]),
        first: writes[0],
      };
    },
    [
      place,
      [{ ...message(1, "one"), ref: "one" }, { ...message(3, "three"), ref: "three" }, pictured(4, "four", "four")],
      [{ ...message(2, "of the first"), ref: "f2" }, { ...message(3, "lost with it"), ref: "f3" }].map((m) => ({ ...m, era: 10 })),
      [pictured(3, "four", "four"), pictured(5, "new", "new")].map((m) => ({ ...m, era: 20 })),
    ] as const,
  );
  const all = [[1, "one"], [2, "of the first"], [3, "four"], [5, "new"]];
  expect(found).toEqual({ after: all, twice: all, beside: 0, pictures: [[4], [5]], first: "strict" });
});

test("one kept beside another's number after a failover is read between the two as any other", async ({ tab }) => {
  const read = await (await tab()).evaluate(
    async ([place, all]) => {
      const history = await store.openHistory(() => {});
      for (const m of all) history.keep(place, m);
      while (history.unwritten().length > 0) await new Promise((r) => setTimeout(r, 20));
      const { messages, more } = await history.later(place, 1, 3, 4, 9);
      return [messages.map((m: any) => m.id), more];
    },
    [place, [message(3, "new three"), message(3.5, "three"), message(4, "four")]] as const,
  );
  expect(read).toEqual([[3.5], false]);
});

test("many deletions go to the disk together and written through, each with its edits, in the order they came", async ({ tab }) => {
  const found = await (await tab()).evaluate(
    async ([place, all, again]) => {
      const history = await store.openHistory(() => {});
      const written = async () => {
        while (history.unwritten().length > 0) await new Promise((r) => setTimeout(r, 20));
      };
      for (const m of all) history.keep(place, m);
      await written();
      const seen: string[] = [];
      const { transaction } = IDBDatabase.prototype;
      IDBDatabase.prototype.transaction = function (names, mode, options) {
        const tx = transaction.call(this, names, mode, options);
        if (this.name === "moose-history" && mode === "readwrite") seen.push(tx.durability);
        return tx;
      };
      const told: boolean[] = [];
      for (let id = 1; id <= 20; id++) history.dropAnswered(place, 1, id);
      for (let id = 21; id <= 30; id++) history.empty(place, 1, id, "s", `r${id}`, false, (its: boolean) => told.push(its));
      history.empty(place, 1, 31, "s", "of another", false, (its: boolean) => told.push(its));
      await written();
      const deletions = [...seen];
      // Kept again after it was deleted, it stays.
      history.keep(place, again[0]);
      history.drop(place, 1, 32);
      history.keep(place, again[1]);
      await written();
      IDBDatabase.prototype.transaction = transaction;
      seen.length = 0;
      const left = (await history.newest(place, 99)).messages.map((m: any) => (m.deleted ? `(${m.id})` : m.text));
      return { deletions, told, left };
    },
    [
      place,
      [
        ...Array.from({ length: 32 }, (_, i) => ({ ...message(i + 1, `m${i + 1}`), sender: "s", ref: `r${i + 1}` })),
        { ...message(40, "newer words"), sender: "s", edit: { target: 5 }, targetRef: "r5" },
        { ...message(41, "newer words too"), sender: "s", edit: { target: 25 }, targetRef: "r25" },
        { ...message(42, "an edit that stays"), sender: "s", edit: { target: 31 }, targetRef: "r31" },
      ],
      [message(50, "first"), message(32, "again")],
    ] as const,
  );
  expect(found.deletions).toEqual(["strict"]);
  expect(found.told).toEqual([...Array(10).fill(true), false]);
  expect(found.left).toEqual([...Array.from({ length: 10 }, (_, i) => `(${i + 21})`), "m31", "again", "an edit that stays", "first"]);
});

test("a message deleted while writing fails stays deleted", async ({ tab }) => {
  const left = await (await tab()).evaluate(
    async ([place, m]) => {
      const history = await store.openHistory(() => {});
      await history.newest(place, 1);
      const { transaction } = IDBDatabase.prototype;
      let step = 0;
      IDBDatabase.prototype.transaction = function (names, mode, options) {
        if (this.name === "moose-history") {
          // The first deletion can't be written, once.
          if (mode === "readwrite" && step === 0) {
            step = 1;
            throw new DOMException("busy", "UnknownError");
          }
          // The message waits behind a read, and is deleted during it.
          if (mode === "readonly" && step === 1) {
            step = 2;
            history.drop(place, 1, 2);
          }
        }
        return transaction.call(this, names, mode, options);
      };
      history.drop(place, 1, 99);
      const read = history.newest(place, 1);
      history.keep(place, m);
      await read;
      while (history.unwritten().length > 0) await new Promise((r) => setTimeout(r, 50));
      return [step, (await history.newest(place, 9)).messages.length];
    },
    [place, message(2, "deleted")] as const,
  );
  expect(left).toEqual([2, 0]);
});

test("messages of an account an earlier version forgot only in part don't stop a new one", async ({ tab }) => {
  const page = await tab();
  await page.evaluate(
    async ([place, m]) => {
      const history = await store.openHistory(() => {});
      history.keep(place, m);
      await store.save({ home: "here.example" }, []);
      await is.lock(history);
      // It ended with the account and its lock gone, and the messages not.
      await new Promise<void>((resolve) => {
        const asked = indexedDB.open("moose");
        asked.onsuccess = () => {
          asked.result.transaction("kv", "readwrite").objectStore("kv").clear().onsuccess = () => {
            asked.result.close();
            resolve();
          };
        };
      });
    },
    [place, message(1, "old")] as const,
  );
  await page.close();
  const now = await (await tab()).evaluate(
    async ([place, m]) => {
      let reloads = 0;
      const open = () => store.openHistory(() => reloads++);
      const first = await open();
      const history = await store.newHistory(open);
      history.keep(place, m);
      return [history === first, reloads, (await history.newest(place, 9)).messages.map((x: any) => x.text)];
    },
    [place, message(2, "new")] as const,
  );
  expect(now).toEqual([true, 0, ["new"]]);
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

test("something large that doesn't open is written through to the disk where it is set aside", async ({ tab }) => {
  const how = await (await tab()).evaluate(async () => {
    const { put } = IDBObjectStore.prototype;
    const seen: string[] = [];
    IDBObjectStore.prototype.put = function (value, key) {
      if (String(key).startsWith("unopened/")) seen.push(this.transaction.durability);
      return key === undefined ? put.call(this, value) : put.call(this, value, key);
    };
    await is.write("long ".repeat(20_000));
    await is.spoil("drafts");
    await is.write("after");
    return seen;
  });
  expect(how).toEqual(["strict"]);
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

test("a wiped account leaves nothing but the key and the marks, also of what was being written as it was wiped", async ({ tab }) => {
  const page = await tab();
  const { looked, during, after, told } = await page.evaluate(async () => {
    const names = async () => (await is.records("")).map(([name]: any) => name).sort();
    await store.save({ home: "here.example" }, []);
    await store.lookedAt();
    await store.wentBack(1);
    const looked = await names();
    // Each is asked for before the wiping, and sealed only after it.
    const seals = crypto.subtle.encrypt.bind(crypto.subtle);
    let release = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    let asked = 0;
    crypto.subtle.encrypt = async (...args: Parameters<typeof seals>) => {
      asked++;
      await held;
      return seals(...args);
    };
    const writing = [
      store.changeDesk(() => ({ place: null, steps: [] })),
      store.keepDeviceKey({ item: "device-key/00", secret: new Uint8Array(32) }),
      store.changeWritten("me", { drafts: { a: { text: "being typed" } } }),
      store.changeUnsent("me", (_: unknown, drafts: any) => void (drafts.b = { text: "another" })),
      store.lookedAt(),
    ];
    while (asked === 0) await new Promise((resolve) => setTimeout(resolve, 5));
    const wiping = store.forget();
    await new Promise((resolve) => setTimeout(resolve, 200));
    const during = await names();
    release();
    await Promise.all([wiping, ...writing]);
    crypto.subtle.encrypt = seals;
    const after = await names();
    // The next one isn't told of it, and is kept as ever.
    const told = await store.wentBack(1);
    await store.begin();
    await store.save({ home: "next.example" }, []);
    await store.changeWritten("next", { drafts: { c: { text: "mine" } } });
    return { looked, during, after, told: [told, (await names()).filter((n: string) => ["account", "drafts"].includes(n))] };
  });
  expect(looked).toEqual(expect.arrayContaining(["account", "threadsLooked", "wentBack"]));
  expect(during.filter((name: string) => name !== "forgetting")).toEqual(["key", "signIn", "wentBack"]);
  expect(after).toEqual(["key", "signIn", "wentBack"]);
  expect(told).toEqual([false, ["account", "drafts"]]);
});

test("messages that can't be deleted as an account goes can't be read any more, are said to be left, and go once nothing holds them", async ({ tab }) => {
  for (const locked of [false, true]) {
    const page = await tab();
    const found = await page.evaluate(
      async ([place, m, locked]) => {
        const { Store, Leftover, isHeld } = await import("/src/shared/store.ts" as string);
        const history = await store.openHistory(() => {});
        await store.save({ home: "here.example" }, []);
        if (locked) await is.lock(history);
        history.keep(place, m);
        while (history.unwritten().length > 0) await new Promise((r) => setTimeout(r, 50));
        const held = await new Promise<IDBDatabase>((done) => {
          indexedDB.open("moose-history").onsuccess = (e) => done((e.target as IDBOpenDBRequest).result);
        });
        const row = await new Promise<any>((done) => {
          held.transaction("messages").objectStore("messages").getAll().onsuccess = (e) => done((e.target as IDBRequest).result[0]);
        });
        const of = store.leaves();
        const failed = await store.forget().catch((error: unknown) => error);
        const [[, key]] = await is.records("key");
        const names = (await is.records("")).map(([name]: [string]) => name);
        const reads = await crypto.subtle.decrypt({ name: "AES-GCM", iv: row.iv }, key, row.data).then(() => true, () => false);
        const again = await Store.finishLeaving(of).catch((error: unknown) => error);
        held.close();
        await Store.finishLeaving(of);
        const left = (await indexedDB.databases()).map((d) => d.name);
        return {
          of,
          said: [failed, again].map((each: any) => !!Leftover && each instanceof Leftover && each.marked && isHeld(each.why)),
          reads,
          account: names.filter((name: string) => /account|lock/.test(name)),
          left: left.includes("moose-history"),
          marks: (await is.records("forgetting")).length,
        };
      },
      [place, message(1, "left"), locked] as const,
    );
    expect(found).toEqual({ of: found.of, said: [true, true], reads: false, account: [], left: false, marks: 0 });
    // Whoever comes next stays, whatever is still marked to go.
    const next = await page.evaluate(async (of) => {
      const { Store } = await import("/src/shared/store.ts" as string);
      await store.begin();
      await store.save({ home: "next.example" }, []);
      await Store.finishLeaving(of);
      await Store.finishLeaving(null);
      return (await (await Store.open()).load())?.home;
    }, found.of);
    expect(next).toBe("next.example");
    await page.evaluate(() => store.forget());
    await page.close();
  }
});

test("a second handing over after one with new keys is stored too", async ({ tab }) => {
  const page = await tab();
  const said = await page.evaluate(async () => {
    const { Store } = await import("/src/shared/store.ts" as string);
    await store.save({ home: "first" }, []);
    for (const home of ["second", "third"]) {
      const marks = await Store.saveFor(store.handOver({ home }, [], undefined, true));
      store.savedBy?.(marks);
    }
    return (await (await Store.open()).load())?.home;
  });
  expect(said).toBe("third");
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
    first.evaluate(async () => (await navigator.locks.query()).pending!.filter((l) => l.name === "moose-search-index").length);
  await first.evaluate(async () => {
    const history = await store.openHistory(() => {});
    const place = { where: "here", root: "r" };
    history.keep(place, { id: 1, channel: 1, sender: 2, sentAt: 1, serverTime: 1, text: "harbour", held: null, attachments: [] });
    await history.newest(place, 1);
    await navigator.locks.request("moose-search-index", () => {});
    let free!: () => void;
    void navigator.locks.request("moose-search-index", () => new Promise<void>((resolve) => (free = resolve)));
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

test("what waits for a history keeps the newest received within its bound, and room a deletion frees", async ({ tab }) => {
  const left = await (await tab()).evaluate(async (path) => {
    const { Held } = await import(path);
    const place = { where: "here", root: "r" };
    const big = (id: number) => ({ id, channel: 1, sender: "bea", sentAt: id, serverTime: id, text: "x".repeat(100_000), attachments: [] });
    const held = new Held([]);
    for (let id = 1; id <= 39; id++) held.keep(place, big(id));
    held.drop(place, 1, 39);
    for (let id = 40; id <= 42; id++) held.keep(place, big(id));
    return held.unwritten().map((each: any) => ("keep" in each ? each.keep.id : `-${each.drop}`));
  }, "/src/shared/store.ts");
  // 4,000,000 characters hold 39 of these; the one deleted makes room for one.
  expect(left).toEqual([...Array.from({ length: 36 }, (_, i) => i + 3), "-39", 40, 41, 42]);
});

for (const locked of [false, true]) {
  const also = locked ? ", and moves with it when a lock is set" : "";
  test(`a message handed to the history is on the disk within moments, though neither it nor the account is written${also}`, async ({ tab }) => {
    const first = await tab();
    await first.evaluate(
      async ([place, m, locked]) => {
        await store.save({ an: "account" }, []);
        const history = await store.openHistory(() => {});
        await history.newest(place, 1);
        // Nothing more is written to the messages until the tab ends.
        await new Promise<void>((held) => {
          const asked = indexedDB.open("moose-history");
          asked.onsuccess = () => {
            const records = asked.result.transaction("messages", "readwrite").objectStore("messages");
            const hold = () => {
              held();
              records.count().onsuccess = hold;
            };
            records.count().onsuccess = hold;
          };
        });
        history.keep(place, m);
        for (let waited = 0; waited < 1000 && (await is.records("unkept+")).length === 0; waited += 20) {
          await new Promise((r) => setTimeout(r, 20));
        }
        if (locked) await is.lock();
      },
      [place, message(1, "shown"), locked] as const,
    );
    await first.close();
    const shown = await (locked ? await unlocked(tab) : await tab()).evaluate(async (place) => {
      const history = await store.openHistory(() => {});
      return (await history.newest(place, 9)).messages.map((m: { text: string }) => m.text);
    }, place);
    expect(shown).toEqual(["shown"]);
  });
}

/// Nothing more is written to the history's messages until the tab ends.
const holdHistory = () =>
  new Promise<void>((held) => {
    const asked = indexedDB.open("moose-history");
    asked.onsuccess = () => {
      const records = asked.result.transaction("messages", "readwrite").objectStore("messages");
      const hold = () => {
        held();
        records.count().onsuccess = hold;
      };
      records.count().onsuccess = hold;
    };
  });

test("search finds a message as soon as it is kept, before it is written, and once", async ({ tab }) => {
  const page = await tab();
  const found = await page.evaluate(
    async ([place, held, held2, gone, holdHistory]) => {
      await store.save({ an: "account" }, []);
      const history = await store.openHistory(() => {});
      await history.newest(place, 1);
      const texts = async (query: string) =>
        (await history.search([{ ...place, channels: [1] }], query, 50, () => true)).hits.map((h: { text: string }) => h.text);
      // Kept and searched for at once, then each moment until it is in
      // the index too.
      const seen: string[][] = [];
      history.keep(place, held);
      for (let i = 0; i < 200; i++) seen.push(await texts("kettle"));
      // Written nowhere while the history is held: found all the same,
      // and not once dropped. (Nothing indexed holds the word, so the
      // held history isn't read.)
      await new Function(`return (${holdHistory})()`)();
      history.keep(place, held2);
      history.keep(place, gone);
      const whileHeld = await texts("teapot");
      history.drop(place, gone.channel, gone.id);
      return { seen: [...new Set(seen.map((s) => JSON.stringify(s)))], whileHeld, dropped: await texts("teapot") };
    },
    [place, message(1, "kettle one"), message(2, "teapot two"), message(3, "teapot three"), holdHistory.toString()] as const,
  );
  expect(found).toEqual({
    seen: [JSON.stringify(["kettle one"])],
    whileHeld: ["teapot three", "teapot two"],
    dropped: ["teapot two"],
  });
});

test("messages that are due go from the disk and from search with what names them, also after a lock is set, and no others", async ({ tab }) => {
  const page = await tab();
  const timed = (id: number, text: string, more = {}) => ({ ...message(id, text), sentAt: 100, serverTime: 100, received: 100, disappearsAfter: 50, ref: `r${id}`, hash: `h${id}`, ...more });
  const found = await page.evaluate(
    async ([place, other, all, again]) => {
      await store.save({ an: "account" }, []);
      const history = await store.openHistory(() => {});
      for (const m of all) history.keep(place, m);
      history.keep(other, all[0]);
      const texts = async (at = place) => (await history.newest(at, 50)).messages.map((m: any) => (m.disappeared ? "a place" : m.text));
      const finds = async (word: string) => (await history.search([{ ...place, channels: [1] }], word, 9, () => true)).hits.length;
      const allOf = (db: string, name: string, what: "getAll" | "getAllKeys") =>
        new Promise<any[]>((resolve) => {
          const asked = indexedDB.open(db);
          asked.onsuccess = () => {
            asked.result.transaction(name).objectStore(name)[what]().onsuccess = (e: any) => {
              asked.result.close();
              resolve(e.target.result);
            };
          };
        });
      const notes = async () => (await allOf("moose-history", "meta", "getAllKeys")).filter(Array.isArray);
      /// How much the words found by take, those of a message that went no
      /// more among them.
      const words = async () => (await allOf("moose-search", "chunks", "getAll")).reduce((sum, c) => sum + c.data.byteLength, 0);
      await texts();
      await is.lock(history);
      // Had again later, its time is still from the first.
      history.keep(place, again);
      const before = [await texts(), await finds("secret")];
      const sweep = async (at: any, until: number) => {
        const parts: any[] = [];
        await history.expire([{ ...at, until }], (part: any) => parts.push({ ...part, gone: part.gone.sort(), left: part.left.map((m: any) => m.id) }));
        return parts;
      };
      const early = await sweep(place, 149);
      const still = await texts();
      const indexed = await words();
      const changed = await sweep(place, 150);
      const fewer = (await words()) < indexed;
      const named = (await notes()).filter(([kind]) => kind === "names" || kind === "answers").map((key) => key.slice(4));
      const after = [await texts(), await finds("secret"), await finds("newer"), await finds("stays")];
      const some = await words();
      const later = await sweep(place, 1000);
      const none = (await words()) < some;
      return { before, early, still, fewer: fewer && none, named, changed, after, later, last: await texts(), other: await texts(other), again: await sweep(place, 2000), notes: await notes() };
    },
    [
      place,
      { where: "there", root: "r" },
      [
        timed(1, "a secret"),
        { ...message(2, "stays"), sender: 3 },
        timed(3, "a newer secret", { edit: { target: 1 }, targetRef: "r1", received: 140 , sentAt: 140, serverTime: 140 }),
        timed(4, "", { reaction: { target: 1, emoji: "x", remove: false }, targetRef: "r1", sentAt: 140, serverTime: 140, received: 140 }),
        timed(5, "a root of a secret"),
        timed(6, "a reply", { thread: { id: 5, hash: "h5" }, sentAt: 500, serverTime: 500, received: 500 }),
        timed(7, "a secret answer", { replyTo: 6, targetRef: "r6" }),
      ],
      timed(1, "a secret", { serverTime: 900, received: 900 }),
    ] as const,
  );
  const here = (gone: number[], left: number[] = []) => ({ ...place, channel: 1, gone, left });
  expect(found.before).toEqual([["a secret", "stays", "a newer secret", "", "a root of a secret", "a reply", "a secret answer"], 3]);
  expect([found.early, found.still]).toEqual([[], found.before[0]]);
  expect(found.changed).toEqual([here([1, 3, 4, 7], [5])]);
  expect(found.fewer).toBe(true);
  expect(found.named).toEqual([[5, 6]]);
  expect(found.after).toEqual([["stays", "a place", "a reply"], 0, 0, 1]);
  expect([found.later, found.last]).toEqual([[here([5, 6])], ["stays"]]);
  expect([found.other, found.again]).toEqual([["a secret"], []]);
  // Nothing is left that says when they were due, but of the other place's.
  expect(found.notes).toEqual([
    ["due", 150, "there", "r", 1, 1],
    ["linked", place.where, place.root, 1],
  ]);
});

/// A message to stay from second 100 to second 150.
const timed = (id: number, text: string, more = {}) => ({ ...message(id, text), sentAt: 100, serverTime: 100, received: 100, disappearsAfter: 50, ref: `r${id}`, hash: `h${id}`, ...more });
/// A reply in the thread of `root`, to stay for good.
const replyTo = (root: number, id: number, more = {}) => ({ ...message(id, `reply ${id}`), ref: `r${id}`, hash: `h${id}`, thread: { id: root, hash: `h${root}` }, ...more });

/// Opens what is kept as `messages`, and says in the page what it holds, a
/// place as "(id)".
const sweeping = (page: Page) =>
  page.evaluate(async (place) => {
    await store.save({ an: "account" }, []);
    const history = await store.openHistory(() => {});
    const holds = async (h = history) => (await h.newest(place, 5000)).messages.map((m: any) => (m.disappeared ? `(${m.id})` : m.text));
    const sweep = async (until: number, h = history) => {
      let parts = 0;
      await h.expire([{ ...place, until }], () => (parts += 1));
      return parts;
    };
    Object.assign(globalThis, { messages: history, holds, sweep });
  }, place);

test("a reply that stays keeps the place of its thread, whichever came first, also after its timer was turned off", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const found = await page.evaluate(
    async ([place, first, late, second]) => {
      const { messages: history, holds, sweep } = globalThis as any;
      const keep = async (all: any[]) => {
        for (const m of all) history.keep(place, m);
        await holds();
      };
      // The first has its reply before it; the others after they went, one of
      // which left its place for a reply that goes.
      await keep([first[1]]);
      await keep([first[0], ...second]);
      await sweep(150);
      const once = await holds();
      await keep([late]);
      await sweep(400);
      const twice = await holds();
      history.drop(place, 1, late.id);
      await holds();
      return { once, twice };
    },
    [place, [timed(1, "a root"), replyTo(1, 5)], replyTo(2, 8), [timed(2, "another"), replyTo(2, 6, { ...timed(6, "x"), sentAt: 300, serverTime: 300, received: 300, thread: { id: 2, hash: "h2" } }), timed(3, "no root")]] as const,
  );
  expect(found.once).toEqual(["(1)", "(2)", "reply 5", "x"]);
  expect(found.twice).toEqual(["(1)", "(2)", "reply 5", "reply 8"]);
});

test("what a message its sender deleted leaves goes when the message was due", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const found = await page.evaluate(
    async ([place, m, other]) => {
      const { messages: history, sweep } = globalThis as any;
      history.keep(place, m);
      history.keep(place, other);
      const its = await new Promise((done) => history.empty(place, 1, m.id, m.sender, m.ref, false, done));
      const ids = async () => (await history.newest(place, 9)).messages.map((each: any) => [each.id, !!each.deleted]);
      const before = await ids();
      await sweep(150);
      return { its, before, after: await ids() };
    },
    [place, timed(1, "deleted"), timed(2, "later", { disappearsAfter: 500 })] as const,
  );
  expect(found).toEqual({ its: true, before: [[1, true], [2, false]], after: [[2, false]] });
});

test("the place of a thread stays while its server counted replies this device doesn't have", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const found = await page.evaluate(
    async ([place, all]) => {
      const { messages: history, holds, sweep } = globalThis as any;
      for (const m of all) history.keep(place, m);
      const at = [await sweep(150).then(() => holds())];
      // It isn't shown whole either while it is over and not deleted.
      at.push(await sweep(250).then(() => holds()));
      return at;
    },
    [
      place,
      [
        timed(1, "one more there", { replies: 2, lastReplyAt: 200 }),
        timed(2, "none more there", { replies: 1, lastReplyAt: 200 }),
        ...[1, 2].map((root) => replyTo(root, 4 + root, { ...timed(4 + root, "x"), sentAt: 200, serverTime: 200, received: 200, thread: { id: root, hash: `h${root}` } })),
      ],
    ] as const,
  );
  expect(found).toEqual([["(1)", "(2)", "x", "x"], ["(1)"]]);
});

test("the newest messages of each channel are read a channel at a time, not one by one", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const read = await page.evaluate(
    async ([place, all]) => {
      const { messages: history } = globalThis as any;
      const elsewhere = { ...place, root: "another" };
      for (const m of all) history.keep(place, m);
      history.keep(elsewhere, { ...all[0], channel: 2, id: 99 });
      await history.newest(place, 1);
      let steps = 0;
      const go = IDBCursor.prototype.continue;
      IDBCursor.prototype.continue = function (key) {
        steps++;
        return go.call(this, key!);
      };
      const { messages, earlier } = await history.newest(place, 20);
      IDBCursor.prototype.continue = go;
      const before = [await history.earlier(place, 3, 25, 20), await history.earlier(place, 3, 21, 20), await history.earlier(place, 3, 1, 20), await history.earlier(place, 4, 9, 20)];
      const ids = (list: any[]) => list.map((m) => m.id);
      const of = (channel: number) => ids(messages.filter((m: any) => m.channel === channel));
      return { steps, earlier, of: [1, 2, 3].map(of), before: before.map((b) => [b.more, ...ids(b.messages)]), elsewhere: ids((await history.newest(elsewhere, 20)).messages) };
    },
    [place, [19, 20, 24].flatMap((n, i) => Array.from({ length: n }, (_, id) => ({ ...message(id + 1, "x"), channel: i + 1 })))] as const,
  );
  const to = (from: number, last: number) => Array.from({ length: last - from + 1 }, (_, i) => from + i);
  expect(read.of).toEqual([to(1, 19), to(1, 20), to(5, 24)]);
  expect(read.earlier).toEqual([3]);
  expect(read.before).toEqual([[true, ...to(5, 24)], [false, ...to(1, 20)], [false], [false]]);
  expect(read.elsewhere).toEqual([99]);
  expect(read.steps).toBeLessThan(10);
});

test("what is over and not deleted yet is in nothing that is read, but for the places replies need", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const found = await page.evaluate(
    async ([place, all]) => {
      const { messages: history } = globalThis as any;
      for (const m of all) history.keep(place, m);
      const say = (messages: any[] | null) => messages && messages.map((m) => (m.disappeared ? `(${m.id})` : m.text));
      const search = async () => (await history.search([{ ...place, channels: [1] }], "secret", 9, () => true)).hits.map((h: any) => h.id);
      const read = async () => ({
        newest: say((await history.newest(place, 3)).messages),
        more: (await history.newest(place, 3)).earlier,
        earlier: say((await history.earlier(place, 1, 7, 2)).messages),
        later: say((await history.later(place, 1, 1, 9, 9)).messages),
        between: say(await history.between(place, 1, 3, 5, 9)),
        some: say(await history.some(place, 1, [2, 3, 4])),
        count: await history.count(place, 1, 7),
        first: await history.idAt(place, 1, 1),
        search: await search(),
      });
      // Looked for as it is handed over, before it is written.
      const waiting = search();
      history.over = () => 150;
      const fresh = search();
      const over = await read();
      history.over = () => 149;
      return { waiting: await waiting, fresh: await fresh, over, whole: await read() };
    },
    [place, [message(1, "a secret kept"), timed(2, "a secret root"), timed(3, "a secret"), timed(4, "a secret"), replyTo(2, 5), message(6, "last"), message(7, "very last")]] as const,
  );
  expect(found.waiting.sort()).toEqual([1, 2, 3, 4]);
  expect(found.fresh).toEqual([1]);
  expect(found.over).toEqual({
    newest: ["reply 5", "last", "very last"], more: [1], earlier: ["reply 5", "last"], later: ["(2)", "reply 5", "last", "very last"],
    between: [], some: ["(2)"], count: 4, first: 2, search: [1],
  });
  expect(found.whole).toEqual({
    newest: ["reply 5", "last", "very last"], more: [1], earlier: ["reply 5", "last"], later: ["a secret root", "a secret", "a secret", "reply 5", "last", "very last"],
    between: ["a secret", "a secret"], some: ["a secret root", "a secret", "a secret"], count: 6, first: 2, search: expect.arrayContaining([1, 2, 3, 4]),
  });
});

test("whatever else is read takes its turn while many messages go", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const found = await page.evaluate(
    async ([place, one]) => {
      const { messages: history, holds } = globalThis as any;
      for (let id = 1; id <= 1500; id += 1) history.keep(place, { ...one, id, ref: `r${id}`, hash: `h${id}` });
      await holds();
      let parts = 0;
      let read = 0;
      await history.expire([{ ...place, until: 150 }], () => {
        parts += 1;
        if (parts === 1) void history.newest(place, 50).then(() => (read = parts));
      });
      return { parts, read, left: await holds() };
    },
    [place, timed(1, "over")] as const,
  );
  expect(found.parts).toBeGreaterThan(4);
  expect(found.read).toBeGreaterThan(0);
  expect(found.read).toBeLessThan(4);
  expect(found.left).toEqual([]);
});

test("two tabs that delete at once lose nothing that one of them keeps meanwhile", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const found = await page.evaluate(
    async ([place, roots, reply, answer]) => {
      const { messages: history, holds, sweep } = globalThis as any;
      for (const m of roots) history.keep(place, m);
      await holds();
      // Another tab, on the same disk.
      const other = await store.openHistory(() => {});
      await sweep(120);
      // Has it do `act` once this one has read all that goes, and before
      // that goes.
      const between = async (until: number, act: () => unknown) => {
        const { open } = history;
        let reads = 0;
        history.open = async function (rows: any[]) {
          const all = await open.call(this, rows);
          if ((reads += 1) === 4) await act();
          return all;
        };
        const parts = await sweep(until);
        history.open = open;
        return { parts, reads };
      };
      // It writes a reply.
      const first = await between(150, () => (other.keep(place, reply), holds(other)));
      const once = await holds();
      history.keep(place, answer);
      await holds();
      // It deletes the same.
      const second = await between(400, () => sweep(400, other));
      await Promise.all([sweep(400), sweep(400, other), sweep(400)]);
      const bytes = await new Promise<number[]>((done) => {
        const asked = indexedDB.open("moose-history");
        asked.onsuccess = () => {
          const tx = asked.result.transaction(["messages", "meta"]);
          const [rows, kept] = [tx.objectStore("messages").getAll(), tx.objectStore("meta").get("bytes")];
          tx.oncomplete = () => (asked.result.close(), done([rows.result.reduce((sum: number, r: any) => sum + r.n, 0), kept.result]));
        };
      });
      return { once, twice: await holds(), other: await holds(other), first, second, bytes };
    },
    [place, [timed(1, "a root"), timed(2, "over"), timed(3, "later", { sentAt: 300, serverTime: 300, received: 300 }), timed(4, "later too", { sentAt: 300, serverTime: 300, received: 300 }), timed(7, "early", { disappearsAfter: 10 })], replyTo(1, 5), { ...message(6, "an answer"), replyTo: 3, targetRef: "r3" }] as const,
  );
  // It looked again, for the one that was answered meanwhile.
  expect(found.first).toEqual({ parts: 2, reads: 9 });
  expect(found.once).toEqual(["(1)", "later", "later too", "reply 5"]);
  expect(found.second.parts).toBe(0);
  expect(found.twice).toEqual(["(1)", "(3)", "reply 5", "an answer"]);
  expect(found.other).toEqual(found.twice);
  expect(found.bytes[1]).toBe(found.bytes[0]);
});

test("the first read of a long channel whose replies were never noted doesn't wait until all are known", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const found = await page.evaluate(
    async ([place, root, reply, one]) => {
      const { messages: history, holds } = globalThis as any;
      history.keep(place, root);
      for (let id = 2; id < 1500; id += 1) history.keep(place, { ...one, id, ref: `r${id}`, hash: `h${id}` });
      history.keep(place, reply);
      await holds();
      history.keep(place, { ...one, id: 1600, ref: "r1600", hash: "h1600" });
      await holds();
      await is.inMeta((meta: IDBObjectStore) => ["names", "answers", "linked"].forEach((kind) => meta.delete(IDBKeyRange.bound([kind], [kind, []]))));
      const now = await store.openHistory(() => {});
      now.over = () => 150;
      const known = new Promise((done) => (now.linked = (at: any, channel: number) => done([at.where, channel])));
      let opened = 0;
      const { open } = now;
      now.open = function (rows: unknown[]) {
        opened += rows.length;
        return open.call(this, rows);
      };
      const say = (messages: any[]) => messages.map((m) => (m.disappeared ? `(${m.id})` : m.text));
      const read = say((await now.newest(place, 3)).messages);
      const first = opened;
      return { read, first, known: await known, then: say(await now.some(place, 1, [1])) };
    },
    [place, timed(1, "a root"), replyTo(1, 1500), message(2, "stays")] as const,
  );
  expect(found.read).toEqual(["stays", "reply 1500", "stays"]);
  // One part of them, and what is shown.
  expect(found.first).toBeLessThan(300);
  expect(found.known).toEqual([place.where, 1]);
  expect(found.then).toEqual(["(1)"]);
});

test("a picture goes with its message, whichever way that goes, and those shown longest ago past the limit", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const found = await page.evaluate(
    async ([place, make, timed, reply]) => {
      const { messages: history, holds, sweep } = globalThis as any;
      const { FILES_LIMIT } = await import("/src/shared/store.ts" as string);
      const file = (id: number) => ({ blob: `b${id}`, readSecret: "s", key: "k", name: "p.png", type: "image/png", size: 3 });
      const has = async (at = history) => {
        const kept = await Promise.all([1, 2, 3, 4, 5, 6, 7, 8, 9].map(async (id) => ((await at.file(place, 1, id, 0, `b${id}`)) ? id : 0)));
        return kept.filter((id) => id > 0);
      };
      const with1 = (m: any, id: number) => ({ ...m, id, ref: `r${id}`, hash: `h${id}`, attachments: [file(id)] });
      const keep = async (id: number, n = 3, now = Date.now()) => {
        const was = Date.now;
        Date.now = () => now;
        await history.keepFile(place, 1, id, 0, `b${id}`, new Uint8Array(n).fill(id));
        Date.now = was;
      };
      for (const id of [1, 2, 3, 4, 5]) history.keep(place, with1(make, id));
      history.keep(place, with1(timed, 6));
      history.keep(place, with1(timed, 7));
      history.keep(place, { ...reply, id: 8, ref: "r8", hash: "h8", replyTo: 7, targetRef: "r7" });
      await holds();
      for (const id of [1, 2, 3, 4, 5, 6, 7]) await keep(id);
      // Of no message, and of one that names another file.
      await keep(9);
      await history.keepFile(place, 1, 1, 0, "another", new Uint8Array(3));
      const steps: Record<string, unknown> = { all: await has(), bytes: [...(await history.file(place, 1, 2, 0, "b2"))], other: await history.file(place, 1, 2, 0, "another") };
      history.drop(place, 1, 1);
      history.dropAnswered(place, 1, 2);
      await new Promise((done) => history.empty(place, 1, 3, make.sender, "r3", false, done));
      await holds();
      steps.deleted = await has();
      // Kept again, as when it is marked: its picture stays.
      history.keep(place, { ...with1(make, 4), text: "marked" });
      await holds();
      steps.again = await has();
      await sweep(150);
      steps.over = await has();
      // One whose message went without it, and one whose message was written again.
      await is.inMeta((meta: IDBObjectStore) => {
        meta.transaction.objectStore("messages").delete([place.where, place.root, 1, 4]);
        const key = ["files", place.where, place.root, 1, 5, 0];
        const asked = meta.get(key);
        asked.onsuccess = () => meta.put({ ...asked.result, iv: new Uint8Array(12) }, key);
      });
      const now = await store.openHistory(() => {});
      await now.tidyFiles();
      steps.tidied = await has(now);
      for (const id of [1, 2, 3, 4]) history.keep(place, with1(make, id));
      await holds();
      const [n, day] = [FILES_LIMIT / 4, 86_400_000];
      for (const id of [1, 2, 3, 4]) await keep(id, n, id * day);
      steps.limit = await has();
      // The first was shown since; a new one takes the place of another.
      await keep(4, n, 5 * day);
      await keep(5, n, 9 * day);
      steps.past = await has();
      history.forget(place.where);
      await holds();
      steps.left = await has();
      const kinds = await new Promise((done) => {
        const asked = indexedDB.open("moose-history");
        asked.onsuccess = () => {
          const keys = asked.result.transaction("meta").objectStore("meta").getAllKeys(IDBKeyRange.bound(["file"], ["files", []]));
          keys.onsuccess = () => (asked.result.close(), done(keys.result));
        };
      });
      return { ...steps, kinds } as Record<string, unknown>;
    },
    [place, message(1, "stays"), timed(1, "goes"), replyTo(7, 8)] as const,
  );
  expect(found.all).toEqual([1, 2, 3, 4, 5, 6, 7]);
  expect(found.bytes).toEqual([2, 2, 2]);
  expect(found.other).toBe(null);
  expect(found.deleted).toEqual([4, 5, 6, 7]);
  expect(found.again).toEqual([4, 5, 6, 7]);
  expect(found.over).toEqual([4, 5]);
  expect(found.tidied).toEqual([5]);
  expect(found.left).toEqual([]);
  expect(found.kinds).toEqual([]);
  expect((found.limit as number[]).length).toBe(4);
  expect((found.past as number[]).length).toBe(4);
  expect(found.past).toContain(5);
});

test("a kept picture stays through a first lock", async ({ tab }) => {
  const page = await tab();
  const found = await page.evaluate(
    async ([place, one]) => {
      const history = await store.openHistory(() => {});
      await store.save({ servers: {} }, []);
      const file = { blob: "b1", readSecret: "s", key: "k", name: "p.png", type: "image/png", size: 3 };
      history.keep(place, { ...one, attachments: [file] });
      await history.keepFile(place, 1, one.id, 0, "b1", new Uint8Array([1, 2, 3]));
      await is.lock(history);
      const has = async () => [...((await history.file(place, 1, one.id, 0, "b1")) ?? [])];
      const locked = await has();
      await history.tidyFiles();
      const tidied = await has();
      history.drop(place, 1, one.id);
      await history.newest(place, 1);
      return [locked, tidied, await has()];
    },
    [place, message(1, "stays")] as const,
  );
  expect(found).toEqual([[1, 2, 3], [1, 2, 3], []]);
});

test("the key from before a lock is gone from the browser's files once they are written anew", async ({ playwright }) => {
  const profile = mkdtempSync(join(tmpdir(), "moose-traces-"));
  // Not of readable bytes: compressed, those would look gone.
  const key = Uint8Array.from({ length: 32 }, (_, i) => (i * 73 + 41) ^ (i << 3));
  const found = () =>
    readdirSync(join(profile, "Default", "IndexedDB"), { recursive: true, withFileTypes: true })
      .filter((f) => f.isFile())
      .filter((f) => readFileSync(join(f.parentPath, f.name)).includes(Buffer.from(key))).length;
  const start = async () => {
    const context = await playwright.chromium.launchPersistentContext(profile);
    const page = await context.newPage();
    await page.goto(server.resolvedUrls!.local[0]);
    return { context, page };
  };
  try {
    const first = await start();
    await first.page.evaluate(async (key) => {
      const { Store } = await import("/src/shared/store.ts" as string);
      const { subtle } = crypto;
      const made = await subtle.importKey("raw", Uint8Array.from(key), "AES-GCM", false, ["encrypt", "decrypt"]);
      const generate = subtle.generateKey;
      subtle.generateKey = (async () => made) as any;
      const store = await Store.open();
      subtle.generateKey = generate;
      const history = await store.openHistory(() => {});
      await store.save({ servers: {} }, []);
      const more = () => btoa(String.fromCharCode(...crypto.getRandomValues(new Uint8Array(30_000))));
      for (let id = 1; id <= 250; id += 1) {
        history.keep({ where: "w", root: "r" }, { id, channel: 1, sender: 1, serverTime: id, sentAt: id, text: more(), attachments: [], ref: `r${id}`, hash: `h${id}` });
        if (id % 25 === 0) await history.newest({ where: "w", root: "r" }, 1);
      }
      const way = { kind: "pin", salt: new Uint8Array(16), m: 1, t: 1, p: 1, digits: true };
      await store.relock(null, { pin: { secret: new Uint8Array(32).fill(7), way } }, history, null, null);
    }, [...key]);
    await first.context.close();
    expect(found()).toBeGreaterThan(0);
    const kept: unknown[] = [];
    for (const _ of [1, 2]) {
      const { context, page } = await start();
      kept.push(
        await page.evaluate(async () => {
          const { Store } = await import("/src/shared/store.ts" as string);
          const store = await Store.open();
          await store.unlock({ kind: "pin", secret: new Uint8Array(32).fill(7) }, true, null);
          const before = await store.hasTraces();
          await store.wipeTraces();
          const names = await new Promise<string[]>((done) => {
            const asked = indexedDB.open("moose");
            asked.onsuccess = () => (asked.result.transaction("kv").objectStore("kv").getAllKeys().onsuccess = (e: any) => done(e.target.result.map(String)));
          });
          return [before, names.filter((n) => n.startsWith("traces/")).length, await store.hasTraces(), (await store.load()) !== null];
        }),
      );
      await context.close();
    }
    expect(kept).toEqual([[true, 0, true, true], [true, 0, false, true]]);
    expect(found()).toBe(0);
  } finally {
    rmSync(profile, { recursive: true, force: true });
  }
});

test("a lock that a version before set, or a key made anew under one, has the files rid of the key before too", async ({ tab }) => {
  const page = await tab();
  const found = await page.evaluate(async () => {
    const { Store } = await import("/src/shared/store.ts" as string);
    // What is written for it is not looked at here.
    const random = crypto.getRandomValues.bind(crypto);
    crypto.getRandomValues = ((bytes: Uint8Array) => (bytes.length < 60_000 ? random(bytes as any) : bytes)) as any;
    const { put } = IDBObjectStore.prototype;
    IDBObjectStore.prototype.put = function (value, key) {
      return put.call(this, String(key).startsWith("traces/") ? 0 : value, key);
    };
    const kv = (run: (s: IDBObjectStore) => void) =>
      new Promise<void>((done) => {
        const asked = indexedDB.open("moose");
        asked.onsuccess = () => {
          const tx = asked.result.transaction("kv", "readwrite");
          run(tx.objectStore("kv"));
          tx.oncomplete = () => (asked.result.close(), done());
        };
      });
    const starts = async () => {
      const all: boolean[] = [];
      for (let i = 0; i < 3; i += 1) {
        const at = await Store.open();
        await at.unlock({ kind: "system", secret: is.secrets.system }, true, null);
        all.push(await at.hasTraces());
        await at.wipeTraces();
      }
      return all;
    };
    const unlocked = await (await Store.open()).hasTraces();
    await store.save({ servers: {} }, []);
    await is.keep(["system"]);
    // 0.10.0 left no number.
    await kv((s) => s.delete("traces"));
    const before = await starts();
    const at = await Store.open();
    await at.unlock({ kind: "system", secret: is.secrets.system }, true, null);
    await at.startKeeping([is.way("system")], is.seal, false, null, is.proof("system"));
    const renewed = await starts();
    // 0.10.0 leaves this one's record as it is, at a sign-out and at a lock.
    const [[, done]] = await is.records("traces");
    const next = await Store.open();
    await next.unlock({ kind: "system", secret: is.secrets.system }, true, null);
    await next.forget();
    await next.begin();
    await next.save({ servers: {} }, []);
    await next.startKeeping([is.way("system")], is.seal, false, null);
    await kv((s) => s.put(done, "traces"));
    return { unlocked, before, renewed, back: await starts() };
  });
  expect(found).toEqual({ unlocked: false, before: [true, true, false], renewed: [true, true, false], back: [true, true, false] });
});

test("an account that is written back with its key after a new sign-in isn't opened, and goes", async ({ tab }) => {
  const page = await tab();
  const found = await page.evaluate(async () => {
    const { Store } = await import("/src/shared/store.ts" as string);
    const account = (deviceSeed: string, token: string) => ({ servers: {}, identity: JSON.stringify({ deviceSeed }), token });
    await store.save(account("one", "signed out"), []);
    const [, was] = (await is.records("account")).find(([name]: [string]) => name === "account");
    const [[, key]] = await is.records("key");
    await store.forget();
    await store.begin();
    await store.save(account("two", "signed in"), []);
    const loads = async () => (await (await Store.open()).load())?.token ?? null;
    const first = await loads();
    await is.put("account", was);
    // And what is queued beside it.
    const beside = ["account-queued", "unkept", "unkept+1"];
    const names = async () => (await is.records("")).map(([name]: [string]) => name).filter((name: string) => ["account", ...beside].includes(name));
    for (const name of beside) await is.put(name, { iv: new Uint8Array(12), data: new ArrayBuffer(20) });
    await is.put("key", key);
    const there = (await names()).length;
    const second = await loads();
    const left = await names();
    await (await Store.open()).save(account("two", "signed in"), []);
    return [first, there, second, left, await loads()];
  });
  expect(found).toEqual(["signed in", 4, null, [], "signed in"]);
});

test("what is left of a device that signed out is a mark made of its secret alone", async ({ tab }) => {
  const left = await (await tab()).evaluate(async () => {
    const all: string[][] = [];
    for (const [deviceSeed, document] of [["one", "ada"], ["two", "ada"], ["one", "bea"]]) {
      await store.save({ servers: {}, home: "here.example", identity: JSON.stringify({ deviceSeed, document, certificate: "c" }) }, []);
      await store.forget();
      all.push((await is.records("signedOut"))[0][1]);
      await store.begin();
    }
    return all;
  });
  const [one, two] = [left[0][0], left[1][1]];
  expect(left).toEqual([[one], [one, two], [two, one]]);
  expect(one).not.toBe(two);
  for (const mark of [one, two]) expect(mark).toMatch(/^[0-9a-f]{32}$/);
});

test("an account forgotten takes along what was to rid the files of an old key", async ({ tab }) => {
  const left = await (await tab()).evaluate(async () => {
    await store.save({ servers: {} }, []);
    await is.lock();
    await new Promise<void>((done) => {
      const asked = indexedDB.open("moose");
      asked.onsuccess = () => {
        const tx = asked.result.transaction("kv", "readwrite");
        tx.objectStore("kv").put(new Uint8Array(9), "traces/filler/0/0");
        tx.oncomplete = () => (asked.result.close(), done());
      };
    });
    const before = (await is.records("traces")).length;
    await store.forget();
    return [before, (await is.records("traces")).length];
  });
  expect(left).toEqual([2, 0]);
});

test("a tab that opened before another set a lock deletes nothing", async ({ tab }) => {
  const page = await tab();
  await sweeping(page);
  const found = await page.evaluate(
    async ([place, all]) => {
      const { messages: history, holds, sweep } = globalThis as any;
      for (const m of all) history.keep(place, m);
      await holds();
      await sweep(120);
      const { open } = history;
      // The lock is set once this tab has read all that goes.
      let reads = 0;
      history.open = async function (rows: any[]) {
        const read = await open.call(this, rows);
        if ((reads += 1) !== 4) return read;
        await new Promise<void>((done) => {
          const asked = indexedDB.open("moose-history");
          asked.onsuccess = () => {
            const tx = asked.result.transaction("meta", "readwrite");
            tx.objectStore("meta").put("another", "generation");
            tx.oncomplete = () => (asked.result.close(), done());
          };
        });
        return read;
      };
      const said = await sweep(150).then(() => "went", (e: Error) => e.constructor.name);
      history.open = open;
      return { said, left: await holds() };
    },
    [place, [timed(1, "over"), timed(2, "early", { disappearsAfter: 10 })]] as const,
  );
  expect(found.said).not.toBe("went");
  expect(found.left).toEqual(["over"]);
});

test("a deletion written beside the account after its message takes it at the next start", async ({ tab }) => {
  const first = await tab();
  await first.evaluate(
    async ([place, m, holdHistory]) => {
      await store.save({ an: "account" }, []);
      const history = await store.openHistory(() => {});
      await history.newest(place, 1);
      await new Function(`return (${holdHistory})()`)();
      history.keep(place, m);
      await store.onDisk();
      history.drop(place, m.channel, m.id);
      await store.onDisk();
    },
    [place, message(1, "deleted"), holdHistory.toString()] as const,
  );
  expect((await first.evaluate(() => is.records("unkept+"))).length).toBe(2);
  await first.close();
  const shown = await (await tab()).evaluate(async (place) => {
    const history = await store.openHistory(() => {});
    return (await history.newest(place, 9)).messages.map((m: { text: string }) => m.text);
  }, place);
  expect(shown).toEqual([]);
});

test("a deletion takes its message at the next start whatever order their parts were written in", async ({ tab }) => {
  const first = await tab();
  await first.evaluate(
    async ([place, m, holdHistory]) => {
      await store.save({ an: "account" }, []);
      const history = await store.openHistory(() => {});
      await history.newest(place, 1);
      await new Function(`return (${holdHistory})()`)();
      history.keep(place, m);
      await store.onDisk();
      history.drop(place, m.channel, m.id);
      await store.onDisk();
      // As another tab, or another order of writing, would leave them.
      await new Promise<void>((done) => {
        const asked = indexedDB.open("moose");
        asked.onsuccess = () => {
          const records = asked.result.transaction("kv", "readwrite").objectStore("kv");
          const all = records.getAll(IDBKeyRange.bound("unkept+", "unkept+\uffff"));
          const names = records.getAllKeys(IDBKeyRange.bound("unkept+", "unkept+\uffff"));
          names.onsuccess = () => {
            const [a, b] = names.result as string[];
            records.put(all.result[1], a);
            records.put(all.result[0], b).onsuccess = () => (asked.result.close(), done());
          };
        };
      });
    },
    [place, message(1, "deleted"), holdHistory.toString()] as const,
  );
  await first.close();
  const shown = await (await tab()).evaluate(async (place) => {
    const history = await store.openHistory(() => {});
    return (await history.newest(place, 9)).messages.map((m: { text: string }) => m.text);
  }, place);
  expect(shown).toEqual([]);
});

test("what waits beside the account with no save of it keeps the newest within its bound, said once", async ({ tab }) => {
  const first = await tab();
  const errors: string[] = [];
  first.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  await first.evaluate(
    async ([place, holdHistory]) => {
      await store.save({ an: "account" }, []);
      const history = await store.openHistory(() => {});
      await history.newest(place, 1);
      await new Function(`return (${holdHistory})()`)();
      for (let id = 1; id <= 9; id++) {
        history.keep(place, { id, channel: 1, sender: 2, sentAt: 1, serverTime: id, text: `${id}`.padEnd(600_000, "."), held: null, attachments: [] });
        await store.onDisk();
      }
    },
    [place, holdHistory.toString()] as const,
  );
  await first.close();
  const shown = await (await tab()).evaluate(async (place) => {
    const history = await store.openHistory(() => {});
    return (await history.newest(place, 20)).messages.map((m: { id: number }) => m.id);
  }, place);
  expect(shown).toEqual([4, 5, 6, 7, 8, 9]);
  expect(errors.filter((e) => e.includes("wait beside the account"))).toHaveLength(1);
});

test("no way out of a device leaves the names its notifications show", async ({ tab }) => {
  for (const way of ["forget", "finish"]) {
    const page = await tab();
    const left = await page.evaluate(async (way) => {
      const { Store } = await import("/src/shared/store.ts" as string);
      // As the service worker of an earlier release leaves it: open.
      const held = await new Promise<IDBDatabase>((resolve) => {
        const asked = indexedDB.open("moose-push", 1);
        asked.onupgradeneeded = () =>
          asked.result.createObjectStore("names", { keyPath: "id" }).put({ id: "token", name: "Ana" });
        asked.onsuccess = () => resolve(asked.result);
      });
      await (way === "forget" ? store.forget() : Store.finishLeaving(store.leaves()));
      const names = await new Promise((resolve) => {
        const asked = held.transaction("names").objectStore("names").getAll();
        asked.onsuccess = () => resolve(asked.result);
      });
      held.close();
      return names;
    }, way);
    expect(left, way).toEqual([]);
    const databases = () => page.evaluate(async () => (await indexedDB.databases()).map((d) => d.name));
    await expect.poll(databases, way).not.toContain("moose-push");
    await page.close();
  }
});

test("a write that one of its requests fails says why, and one cut off by the browser says that storage was closed", async ({ tab }) => {
  const said = await (await tab()).evaluate(async () => {
    await is.write("first");
    const { put } = IDBObjectStore.prototype;
    const failing = async (as: (this: IDBObjectStore, value: unknown, key?: IDBValidKey) => IDBRequest) => {
      IDBObjectStore.prototype.put = as as typeof put;
      const error = await is.write("second").then(
        () => "written",
        (error: Error | null) => error && `${error.name}: ${error.constructor.name}`,
      );
      IDBObjectStore.prototype.put = put;
      return error;
    };
    return [
      // Its key is there already.
      await failing(function (value, key) {
        return this.add(value, key);
      }),
      // As one still on its way when the browser closes the database: it
      // fails, and the transaction has no error of its own.
      await failing(function (value, key) {
        const request = put.call(this, value, key);
        this.transaction.abort();
        return request;
      }),
    ];
  });
  expect(said).toEqual(["ConstraintError: DOMException", "Error: StorageClosed"]);
});

/// Counts what is opened, by name, in `opened`; `closes` ends the store's
/// connection as the browser does by itself, and `room` says whether a try
/// for room on the disk finds some.
const watched = (page: Page) =>
  page.evaluate(() => {
    const g = globalThis as any;
    g.opened = [];
    const open = indexedDB.open.bind(indexedDB);
    indexedDB.open = (name: string, version?: number) => (g.opened.push(name), open(name, version));
    const { transaction } = IDBDatabase.prototype;
    g.closes = async (said = true) => {
      let db: IDBDatabase | null = null;
      IDBDatabase.prototype.transaction = function (...asked: Parameters<typeof transaction>) {
        if (this.name === "moose") db = this;
        return transaction.apply(this, asked);
      };
      await g.is.drafts();
      IDBDatabase.prototype.transaction = transaction;
      db!.close();
      if (said) db!.dispatchEvent(new Event("close"));
    };
    const { put } = Cache.prototype;
    g.room = (is: boolean) => {
      Cache.prototype.put = is ? put : () => Promise.reject(new DOMException("Unexpected internal error.", "UnknownError"));
    };
  });

test("a write begun as the browser closes its database fails in a moment, and the next one is kept", async ({ tab }) => {
  const page = await tab();
  const said = await page.evaluate(async () => {
    await is.write("first");
    const { transaction } = IDBDatabase.prototype;
    // Neither done nor failed: so ends what is begun on a connection between
    // its last failure and the word that it is closed.
    IDBDatabase.prototype.transaction = function (...asked: Parameters<typeof transaction>) {
      IDBDatabase.prototype.transaction = transaction;
      const tx = transaction.apply(this, asked);
      for (const end of ["oncomplete", "onabort"]) Object.defineProperty(tx, end, { set() {} });
      tx.addEventListener("complete", (e) => e.stopImmediatePropagation());
      tx.objectStore = () => ({ get: () => ({}), put: () => ({}), delete: () => ({}) }) as unknown as IDBObjectStore;
      setTimeout(() => (this.close(), this.dispatchEvent(new Event("close"))), 50);
      return tx;
    };
    const late = new Promise<string>((done) => setTimeout(done, 5_000, "never ends"));
    const second = is.write("second").then(
      () => "kept",
      (error: Error) => error.constructor.name,
    );
    const first = await Promise.race([second, late]);
    const next = is.write("third").then(
      () => "kept",
      (error: Error) => String(error),
    );
    return [first, await Promise.race([next, new Promise((done) => setTimeout(done, 8_000, "never ends"))]), await Promise.race([is.drafts(), late])];
  });
  expect(said).toEqual(["StorageClosed", "kept", ["first", "third"]]);
});

test("after the browser closed the storage nothing is opened until there is room, and then its log is put away first", async ({ tab }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium deletes what a full disk cut off");
  const page = await tab();
  await page.evaluate(() => is.write("before"));
  // Known to be well since this start.
  const well = () => page.evaluate(async () => !!(await (await caches.open("disk")).match("/well")));
  await expect.poll(well).toBe(true);
  await watched(page);
  const full = await page.evaluate(async () => {
    const g = globalThis as any;
    g.room(false);
    await g.closes();
    const said = await is.write("while it is full").then(
      () => "kept",
      (error: DOMException) => error.name,
    );
    // The other databases share that log.
    const tries = "/src/shared/moveTries.ts";
    const own = "/src/shared/store.ts";
    const others = await Promise.allSettled([import(own).then((m) => m.changePushNames(() => {})), import(tries).then((m) => m.moveTries())]);
    return [said, others.map((o) => o.status), g.opened];
  });
  expect(full).toEqual(["QuotaExceededError", ["rejected", "fulfilled"], []]);
  expect(await well()).toBe(false);
  // The next start knows of it, and opens nothing either.
  const next = await page.context().newPage();
  await next.goto(page.url());
  // In a worker, as the app does: a page only waits for that.
  await page.context().route("**/a-start.js?*", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `
        const opened = [], open = indexedDB.open.bind(indexedDB);
        indexedDB.open = (name, version) => (opened.push(name), open(name, version));
        if (location.search === "?false") Cache.prototype.put = () => Promise.reject(new DOMException("Unexpected internal error.", "UnknownError"));
        const { Store } = await import("/src/shared/store.ts");
        await import("/src/shared/ways.ts");
        const said = await Store.open().then(() => "opened", (error) => error.name);
        await new Promise((done) => setTimeout(done, 200));
        postMessage([said, [...new Set(opened)].sort()]);`,
    }),
  );
  const start = (room: boolean) =>
    next.evaluate((room) => {
      const worker = new Worker(`/a-start.js?${room}`, { type: "module" });
      return new Promise<[string, string[]]>((done) => (worker.onmessage = ({ data }) => (worker.terminate(), done(data))));
    }, room);
  expect(await start(false)).toEqual(["QuotaExceededError", []]);
  expect(await start(true)).toEqual(["opened", ["moose", "moose-door", "moose-rinse"]]);
  expect(await well()).toBe(true);
  const after = await page.evaluate(async () => {
    const g = globalThis as any;
    g.room(true);
    await new Promise((done) => setTimeout(done, 1_600));
    await is.write("with room");
    return [g.opened, await is.drafts(), (await indexedDB.databases()).map(({ name }) => name).sort()];
  });
  expect(after).toEqual([["moose-rinse", "moose"], ["before", "with room"], ["moose", "moose-door"]]);
});

test("where the desktop app has no room to keep the broken files a second time, nothing is opened until it has", async ({ tab }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium deletes what a full disk cut off");
  const page = await tab();
  await page.context().route("**/mends.js?*", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `
        const opened = [], open = indexedDB.open.bind(indexedDB), asked = [];
        indexedDB.open = (name, version) => (opened.push(name), open(name, version));
        const { setApp } = await import("/src/shared/disk.ts");
        let full = true;
        setApp(async () => 5e9, async (when) => (asked.push(when), full ? "full" : "done"));
        const { Store } = await import("/src/shared/store.ts");
        const start = () => Store.open().then(() => "opened", (error) => error.name);
        const first = [await start(), [...opened]];
        full = false;
        postMessage([...first, await start(), asked.at(0), asked.at(-1), [...new Set(opened)].sort()]);`,
    }),
  );
  const said = await page.evaluate(() => {
    const worker = new Worker("/mends.js?1", { type: "module" });
    return new Promise((done) => (worker.onmessage = ({ data }) => (worker.terminate(), done(data))));
  });
  expect(said).toEqual(["QuotaExceededError", [], "opened", "start", "keep", ["moose", "moose-rinse"]]);
});

test("what the desktop app can't look at yet waits for it, but not for room where nothing is known to be broken", async ({ tab }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium deletes what a full disk cut off");
  const page = await tab();
  await page.evaluate(() => is.write("before"));
  const well = () => page.evaluate(async () => !!(await (await caches.open("disk")).match("/well")));
  await expect.poll(well).toBe(true);
  await page.context().route("**/held.js", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `
        const opened = [], open = indexedDB.open.bind(indexedDB), asked = [];
        indexedDB.open = (name, version) => (opened.push(name), open(name, version));
        const { setApp } = await import("/src/shared/disk.ts");
        setApp(async () => 1e6, async (when) => (asked.push([when, opened.length]), asked.length < 3 ? "later" : "whole"));
        const { Store } = await import("/src/shared/store.ts");
        const was = await Store.open().then((store) => store.written("me"), (error) => ({ drafts: { [error.name]: 0 } }));
        postMessage([asked, [...new Set(opened)], Object.keys(was.drafts)]);`,
    }),
  );
  const said = await page.evaluate(() => {
    const worker = new Worker("/held.js", { type: "module" });
    return new Promise((done) => (worker.onmessage = ({ data }) => (worker.terminate(), done(data))));
  });
  expect(said).toEqual([[["start", 0], ["again", 0], ["again", 0]], ["moose"], ["before"]]);
  expect(await well()).toBe(true);
});

test("what a page hit the full disk with is mended before the worker opens anything more", async ({ tab }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium deletes what a full disk cut off");
  const page = await tab();
  await page.context().route("**/hears.js", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `
        const { setApp } = await import("/src/shared/disk.ts");
        const opened = [], open = indexedDB.open.bind(indexedDB);
        setApp(async () => 5e9, async (when) => (opened.push(when), "done"));
        const { Store, changePushNames } = await import("/src/shared/store.ts");
        await Store.open();
        await changePushNames(() => {});
        indexedDB.open = (name, version) => (opened.push(name), open(name, version));
        onmessage = async () => {
          await changePushNames(() => {});
          postMessage(opened);
        };
        postMessage("ready");`,
    }),
  );
  const said = await page.evaluate(async () => {
    const worker = new Worker("/hears.js", { type: "module" });
    const next = () => new Promise((done) => (worker.onmessage = ({ data }) => done(data)));
    await next();
    // As a page's own write does that the disk had no room for.
    const [path, typed] = ["/src/shared/disk.ts", "/src/shared/moveTries.ts"];
    const { mayOpen } = await import(path);
    await mayOpen();
    const { objectStore } = IDBTransaction.prototype;
    const { error } = Object.getOwnPropertyDescriptors(IDBTransaction.prototype);
    Object.defineProperty(IDBTransaction.prototype, "error", { configurable: true, get: () => new DOMException("IO error: MakeRoomForWrite::NO_SPACE (full disk)", "UnknownError") });
    IDBTransaction.prototype.objectStore = function (name) {
      const store = objectStore.call(this, name);
      if (this.mode === "readwrite") queueMicrotask(() => this.abort());
      return store;
    };
    const { noteTry } = await import(typed);
    await noteTry("a", "b", "password").catch(() => undefined);
    Object.assign(IDBTransaction.prototype, { objectStore });
    Object.defineProperty(IDBTransaction.prototype, "error", error!);
    const heard = next();
    worker.postMessage("");
    return heard;
  });
  expect(said).toEqual(["start", "keep", "moose-rinse", "moose-push"]);
});

test("a connection found closed before the browser says so counts as cut off by a full disk", async ({ tab }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium deletes what a full disk cut off");
  const page = await tab();
  await page.evaluate(() => is.write("before"));
  await expect.poll(() => page.evaluate(async () => !!(await (await caches.open("disk")).match("/well")))).toBe(true);
  await watched(page);
  const opened = await page.evaluate(async () => {
    const g = globalThis as any;
    await g.closes(false);
    await is.write("after");
    return [g.opened, await is.drafts()];
  });
  expect(opened).toEqual([["moose-rinse", "moose"], ["after", "before"]]);
});

test("with next to no room nothing is written, all is read, and no message goes for it", async ({ tab }) => {
  const said = await (await tab()).evaluate(
    async ([place, first]) => {
      const path = "/src/shared/disk.ts";
      const { setApp } = await import(path);
      let free = 3e9;
      setApp(async () => free, async () => "done");
      const tried = () =>
        is.write(`with ${free / 1e6} MB`).then(
          () => "kept",
          (error: DOMException) => `${error.name}: ${error.message}`,
        );
      const history = await store.openHistory(() => {});
      for (let id = 11; id <= 30; id++) history.keep(place, { ...first, id, serverTime: id });
      await history.newest(place, 1);
      let puts = 0;
      const { put } = IDBObjectStore.prototype;
      const now: unknown[] = [];
      for (free of [1e9, 49e6, 90e6, 101e6, 51e6]) {
        // As long as an answer of plenty holds.
        if (now.length === 0) await new Promise((done) => setTimeout(done, 10_100));
        if (free === 49e6) IDBObjectStore.prototype.put = function (...asked) { puts++; return put.apply(this, asked as [any]); };
        if (free === 49e6) history.keep(place, { ...first, id: 31, serverTime: 31 });
        now.push(await tried());
        if (free === 90e6) now.push(puts, (await is.drafts()).length, (await history.newest(place, 50)).messages.filter((m: any) => m.id < 31).length);
      }
      IDBObjectStore.prototype.put = put;
      return now;
    },
    [place, message(11, "one of many")] as const,
  );
  const full = "QuotaExceededError: The disk is full.";
  expect(said).toEqual(["kept", full, full, 0, 1, 20, "kept", "kept"]);
});

test("a locked device opens with next to no room, and nothing beside the account is written either", async ({ tab }) => {
  const page = await tab();
  await page.evaluate(
    async ([place, first]) => {
      const history = await store.openHistory(() => {});
      history.keep(place, first);
      await history.newest(place, 1);
      await store.save({ home: "h" }, []);
      await is.lock(history);
    },
    [place, message(1, "kept before")] as const,
  );
  await page.close();
  const next = await (await tab()).evaluate(async (place) => {
    const [disk, own, tries] = ["/src/shared/disk.ts", "/src/shared/store.ts", "/src/shared/moveTries.ts"];
    const { setApp } = await import(disk);
    let free: number | null = 20e6;
    setApp(async () => free, async () => "done");
    const { Store, changePushNames } = await import(own);
    const { noteTry, moveTries } = await import(tries);
    const at = await Store.open();
    await at.unlock({ kind: "pin", secret: is.secret }, true, null);
    const opened = await at.openHistory(() => {});
    const shown = (await opened.newest(place, 1)).messages.map((m: any) => m.text);
    const names: string[] = [];
    const open = indexedDB.open.bind(indexedDB);
    indexedDB.open = (name, version) => (names.push(name), open(name, version));
    const wrote = () => changePushNames(() => {}).then(() => "kept", (error: Error) => error.message);
    const said = [await wrote()];
    await noteTry("me", "Ada", "device" as any);
    // No answer isn't one that there is room.
    free = null;
    said.push(await wrote());
    const until = [...names];
    // Kept for as long as the page is open.
    const tried = (await moveTries("me")).length;
    free = 3e9;
    said.push(await wrote());
    return [shown, said, until, tried];
  }, place);
  const full = "The disk is full.";
  expect(next).toEqual([["kept before"], [full, full, "kept"], [], 1]);
});

test("whether there is room is tried in small steps that stop at the first refused, and give all of it back", async ({ tab }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium deletes what a full disk cut off");
  const said = await (await tab()).evaluate(async () => {
    const path = "/src/shared/disk.ts";
    const { hasRoom } = await import(path);
    const { put } = Cache.prototype;
    const drop = CacheStorage.prototype.delete;
    let [takes, held] = [Infinity, 0];
    let puts: number[] = [];
    const left: number[] = [];
    Cache.prototype.put = async function (at, response) {
      const { size } = await response.clone().blob();
      puts.push(size);
      if ((held += size) > takes) throw new DOMException("Unexpected internal error.", "UnknownError");
      return put.call(this, at, response);
    };
    CacheStorage.prototype.delete = async function (name) {
      left.push((await (await this.open(name)).keys()).length);
      held = 0;
      return drop.call(this, name);
    };
    const all = async (room: number) => {
      [takes, held, puts] = [room, 0, []];
      const is = await hasRoom();
      await new Promise((done) => setTimeout(done, 1_600));
      return [is, puts.length, Math.round(puts.reduce((sum, each) => sum + each, 0) / 1e6)];
    };
    return { none: await all(0), some: await all(10e6), plenty: await all(1e9), most: Math.max(...puts) <= 8.1e6, left: [...new Set(left)] };
  });
  // Clearly more than the mending takes, and that room is seen to be back.
  expect(said).toEqual({ none: [false, 1, 1], some: [false, 6, 16], plenty: [true, 16, 61], most: true, left: [0] });
});

test("the browser's log is a new one from the first write of the mending on", async ({ playwright }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium deletes what a full disk cut off");
  const profile = mkdtempSync(join(tmpdir(), "moose-log-"));
  const logs = () => readdirSync(join(profile, "Default", "IndexedDB"), { recursive: true }).map(String).filter((name) => /\d+\.log$/.test(name));
  const context = await playwright.chromium.launchPersistentContext(profile);
  try {
    const page = await context.newPage();
    await page.goto(server.resolvedUrls!.local[0]);
    await page.evaluate(async () => {
      const [own, disk] = ["/src/shared/store.ts", "/src/shared/disk.ts"];
      const { Store } = await import(own);
      const store = await Store.open();
      await store.changeWritten("me", { drafts: { before: { text: "before" } } });
      Object.assign(globalThis, { store, disk: await import(disk) });
    });
    const [old] = logs();
    expect(old).toBeTruthy();
    const said = await page.evaluate(async () => {
      const g = globalThis as any;
      g.disk.tore();
      const real = IDBDatabase.prototype.transaction;
      let begun = 0;
      // The app ends after the first.
      IDBDatabase.prototype.transaction = function (...asked) {
        if (this.name === "moose-rinse" && ++begun > 1) throw new Error("ended");
        return real.apply(this, asked);
      };
      const first = await g.disk.mended().then(() => "mended", (error: Error) => error.message);
      IDBDatabase.prototype.transaction = real;
      return [first, begun, g.disk.isTorn()];
    });
    expect(said).toEqual(["The disk is full.", 2, true]);
    // It is deleted once what it held is put away, right after.
    await expect.poll(logs, { timeout: 2_000 }).not.toContain(old);
    // Nor does it count as mended where the browser can't delete what was
    // written for it.
    const after = await page.evaluate(async () => {
      const g = globalThis as any;
      await new Promise((done) => setTimeout(done, 1_600));
      const drop = indexedDB.deleteDatabase.bind(indexedDB);
      indexedDB.deleteDatabase = () => {
        const asked = {} as any;
        setTimeout(() => ((asked.error = new DOMException("Internal error.", "UnknownError")), asked.onerror()));
        return asked;
      };
      const failed = await g.disk.mended().then(() => "mended", (error: Error) => error.message);
      indexedDB.deleteDatabase = drop;
      const torn = g.disk.isTorn();
      await g.disk.mended();
      return [failed, torn, g.disk.isTorn(), Object.keys((await g.store.written("me")).drafts)];
    });
    expect(after).toEqual(["Internal error.", true, false, ["before"]]);
  } finally {
    await context.close();
    rmSync(profile, { recursive: true, force: true });
  }
});

test("a message that finds the browser's storage full is kept in place of the oldest tenth", async ({ tab }) => {
  const kept = await (await tab()).evaluate(
    async ([place, first, last]) => {
      const history = await store.openHistory(() => {});
      for (let id = 11; id <= 30; id++) history.keep(place, { ...first, id, serverTime: id });
      await history.newest(place, 1);
      const { put } = IDBObjectStore.prototype;
      let refused = 0;
      IDBObjectStore.prototype.put = function (value, key) {
        if (this.name === "messages" && refused++ === 0) throw new DOMException("full", "QuotaExceededError");
        return put.call(this, value, key);
      };
      history.keep(place, last);
      return (await history.newest(place, 50)).messages.map((m: any) => m.id);
    },
    [place, message(11, "one of many"), message(31, "one of many")] as const,
  );
  expect(kept).toEqual(Array.from({ length: 19 }, (_, i) => i + 13));
});

test("a message its server dates in years to come goes for room no later than the others", async ({ tab }) => {
  const kept = await (await tab()).evaluate(
    async ([place, first, last]) => {
      const history = await store.openHistory(() => {});
      const now = Math.floor(Date.now() / 1000);
      history.keep(place, { ...first, id: 11, serverTime: now * 1000 });
      for (let id = 12; id <= 30; id++) history.keep(place, { ...first, id, serverTime: now + 200 + id * 10 });
      await history.newest(place, 1);
      const { put } = IDBObjectStore.prototype;
      let refused = 0;
      IDBObjectStore.prototype.put = function (value, key) {
        if (this.name === "messages" && refused++ === 0) throw new DOMException("full", "QuotaExceededError");
        return put.call(this, value, key);
      };
      history.keep(place, last);
      return (await history.newest(place, 50)).messages.map((m: any) => m.id);
    },
    [place, message(11, "one of many"), message(31, "one of many")] as const,
  );
  expect(kept).not.toContain(11);
});

for (const [what, drops] of [["a message is kept", null], ["a lock is set", true], ["a lock is set that may drop no messages", false]] as const) {
  test(`pictures go before messages where the storage is full as ${what}`, async ({ tab }) => {
    const found = await (await tab()).evaluate(
      async ([place, first, drops]) => {
        const history = await store.openHistory(() => {});
        await store.save({ servers: {} }, []);
        const file = { blob: "b1", readSecret: "s", key: "k", name: "p.png", type: "image/png", size: 3 };
        // The newest carries it, which stays whichever message goes.
        for (let id = 1; id <= 20; id++) history.keep(place, { ...first, id, serverTime: id, ref: `r${id}`, hash: `h${id}`, ...(id === 20 ? { attachments: [file] } : {}) });
        await history.keepFile(place, 1, 20, 0, "b1", new Uint8Array([1, 2, 3]));
        const has = async () => (await history.file(place, 1, 20, 0, "b1")) !== null;
        const before = await has();
        const { put } = IDBObjectStore.prototype;
        let refused = 0;
        IDBObjectStore.prototype.put = function (value, key) {
          if (this.name === "messages" && refused++ === 0) throw new DOMException("full", "QuotaExceededError");
          return put.call(this, value, key);
        };
        let failed = "";
        if (drops === null) history.keep(place, { ...first, id: 21, serverTime: 21, ref: "r21", hash: "h21" });
        else {
          const { resealAll } = history;
          history.resealAll = (previous: CryptoKey) => resealAll.call(history, previous, drops);
          await is.lock(history).catch((error: Error) => (failed = error.name));
        }
        const left = (await history.newest(place, 50)).messages.map((m: any) => m.id);
        return { failed, before, left, after: await has(), refused: refused > 0 };
      },
      [place, message(1, "one of many"), drops] as const,
    );
    expect(found).toEqual({ failed: "", before: true, left: Array.from({ length: drops === null ? 21 : 20 }, (_, i) => i + 1), after: false, refused: true });
  });
}

test("the whole account isn't read for each message kept or queued beside it, but where another tab saved it", async ({ tab }) => {
  const page = await tab();
  await page.evaluate(async () => {
    const g = globalThis as any;
    await store.save({ an: "account" }, []);
    g.kept = await store.openHistory(() => {});
    g.reads = 0;
    const get = IDBObjectStore.prototype.get;
    IDBObjectStore.prototype.get = function (name) {
      if (name === "account") g.reads++;
      return get.call(this, name);
    };
  });
  const receive = (id: number) =>
    page.evaluate(
      async ([place, m]) => {
        const g = globalThis as any;
        g.reads = 0;
        g.kept.keep(place, m);
        await store.onDisk();
        // Written to the history as well, and no longer beside the account.
        await g.kept.newest(place, 1);
        const queued = await store.saveQueued([{ place: "here", text: "queued" }]);
        return { queued, reads: g.reads };
      },
      [place, message(id, "one")] as const,
    );
  expect(await receive(1)).toEqual({ queued: true, reads: 0 });
  expect(await receive(2)).toEqual({ queued: true, reads: 0 });
  const other = await tab();
  await other.evaluate(async () => {
    await store.load();
    await store.save({ another: "account" }, []);
  });
  const after = await receive(3);
  expect(after.queued).toBe(false);
  expect(after.reads).toBeGreaterThan(0);
  expect(await other.evaluate(async () => [await store.load(), await store.loadQueued()])).toEqual([{ another: "account" }, []]);
  await page.evaluate(() => store.save({ an: "account" }, []));
  expect(await receive(4)).toEqual({ queued: true, reads: 0 });
});

test("an account forgotten leaves none of the messages waiting beside it", async ({ tab }) => {
  const page = await tab();
  const waiting = await page.evaluate(
    async ([place, m, holdHistory]) => {
      await store.save({ an: "account" }, []);
      const history = await store.openHistory(() => {});
      await history.newest(place, 1);
      await new Function(`return (${holdHistory})()`)();
      history.keep(place, m);
      await store.onDisk();
      const before = (await is.records("unkept+")).length;
      // The messages' own database stays held, so this doesn't end.
      void store.forget().catch(() => undefined);
      return before;
    },
    [place, message(1, "waiting"), holdHistory.toString()] as const,
  );
  expect(waiting).toBe(1);
  await expect.poll(() => page.evaluate(() => is.records("account").then((r: any) => r.length))).toBe(0);
  expect(await page.evaluate(() => is.records("unkept").then((r: any) => r.length))).toBe(0);
});

const WRONG: Record<string, string> = {
  system: "The system's key store doesn't open this device.",
  "system-pin": "That PIN isn't right.",
  pin: "That password isn't right.",
  account: "That account doesn't open this device.",
};

test("each way opens a device kept by the system's key store, and no other secret does", async ({ tab }) => {
  for (const kinds of [["system", "account"], ["system", "pin", "account"], ["pin", "account"], ["system-pin", "account"]]) {
    const page = await tab();
    await page.evaluate(async (kinds) => {
      await store.save({ home: "here.example" }, []);
      await is.keep(kinds);
    }, kinds);
    const said = await page.evaluate(
      async (kinds) => {
        const all: Record<string, string[]> = {};
        for (const kind of kinds) {
          all[kind] = [await is.opens(kind)];
          for (const other of ["pin", "system", "account", "system-pin"]) {
            if (other !== kind) all[kind].push(await is.opens(kind, is.secrets[other]));
          }
        }
        return all;
      },
      kinds,
    );
    for (const kind of kinds) expect(said[kind], `${kind} of ${kinds}`).toEqual(["here.example", WRONG[kind], WRONG[kind], WRONG[kind]]);
    // Nothing asked only where the system's key store opens it.
    expect(await page.evaluate(() => store.asksProof())).toBe(!kinds.includes("system"));
    await page.evaluate(() => store.forget());
    await page.close();
  }
});

test("a PIN tied to the system's key store can't be tried without what it seals", async ({ tab }) => {
  const page = await tab();
  await page.evaluate(() => is.keep(["system-pin", "account"]));
  const [bare, other] = await page.evaluate(async () => [
    await is.opens("system-pin", is.secrets.pin),
    await is.opens("system-pin", await is.systemPinSecret(is.secrets.pin, new Uint8Array(32))),
  ]);
  expect([bare, other]).toEqual([WRONG["system-pin"], WRONG["system-pin"]]);
  // The blob that is kept says which secret it needs, not what it is.
  const lock = await page.evaluate(async () => (await is.records("lock"))[0][1]);
  expect(Object.keys(lock.system).sort()).toEqual(["blob", "hash"]);
});

test("a device kept by the system's key store leaves nothing the old key opens", async ({ tab }) => {
  const page = await tab();
  const left = await page.evaluate(async () => {
    const [[, old]] = await is.records("key");
    await store.save({ home: "here.example" }, [{ text: "queued" }]);
    await is.write("a draft");
    await is.keep(["system", "account"]);
    const all: [string, any][] = await is.records("");
    const opens: string[] = [];
    // Each sealed record, and each wrap of the lock's ways.
    const sealed = all.filter(([, r]) => r?.iv && r?.data).concat(
      (all.find(([name]) => name === "lock")![1].ways as any[]).map((w) => [`way ${w.kind}`, w.wrap]),
    );
    for (const [name, { iv, data }] of sealed) {
      for (const additionalData of [undefined, new TextEncoder().encode(JSON.stringify("moose.v1 device-lock wrap"))]) {
        await crypto.subtle.decrypt({ name: "AES-GCM", iv, ...(additionalData ? { additionalData } : {}) }, old, data).then(
          () => opens.push(name),
          () => undefined,
        );
      }
    }
    return { opens, sealed: sealed.map(([name]) => name).sort(), keys: all.filter(([, r]) => r instanceof CryptoKey || Object.values(r ?? {}).some((v) => v instanceof CryptoKey)).map(([name]) => name) };
  });
  expect(left.opens).toEqual([]);
  expect(left.keys).toEqual([]);
  expect(left.sealed).toEqual(["account@2", "account@2-queued", "drafts@2", "lock-recovery@2", "way account", "way system"]);
});

test("a device kept by the system's key store changes how it opens, by the secret of a way it has", async ({ tab }) => {
  const page = await tab();
  const said = await page.evaluate(async () => {
    const said: [string, string][] = [];
    const change = (current: unknown, next: object) =>
      store.relock(current, next, false, null, null).then(() => "changed", (error: Error) => error.message);
    await store.save({ home: "here.example" }, []);
    await is.keep(["system", "account"]);
    const all = { system: "keep", account: "keep" };
    said.push(["no proof", await change(null, { ...all, pin: is.way("pin") })]);
    said.push(["a wrong one", await change({ kind: "system", secret: is.secrets.pin }, { ...all, pin: is.way("pin") })]);
    said.push(["a device password", await change(is.proof("system"), { ...all, pin: is.way("pin") })]);
    said.push(["asked each time", await change(is.proof("system"), { pin: "keep", account: "keep" })]);
    said.push(["system", await is.opens("system")]);
    said.push(["a PIN instead", await change(is.proof("pin"), { "system-pin": is.way("system-pin"), account: "keep" })]);
    said.push(["pin", await is.opens("pin")]);
    said.push(["system-pin", await is.opens("system-pin")]);
    said.push(["not asked", await change(is.proof("system-pin"), { system: is.way("system"), account: "keep" })]);
    said.push(["system", await is.opens("system")]);
    said.push(["account", await is.opens("account")]);
    said.push(["off", await change(is.proof("account"), {})]);
    return said;
  });
  expect(said).toEqual([
    ["no proof", "Enter your current PIN or password."],
    ["a wrong one", WRONG.system],
    ["a device password", "changed"],
    ["asked each time", "changed"],
    ["system", "This device has no such way to open."],
    ["a PIN instead", "changed"],
    ["pin", "This device has no such way to open."],
    ["system-pin", "here.example"],
    ["not asked", "changed"],
    ["system", "here.example"],
    ["account", "here.example"],
    ["off", "changed"],
  ]);
  // Off, it opens as a device never locked, and keeps nothing of the store's.
  await page.close();
  const after = await tab();
  expect(await after.evaluate(async () => (await store.load()).home)).toBe("here.example");
  const lock = await after.evaluate(async () => (await is.records("lock")).filter(([name]: [string]) => name !== "lock-auths@2").map(([name, l]: [string, any]) => [name, l.ways?.map((w: any) => w.kind), !!l.system]));
  expect(lock).toEqual([["lock", ["device"], false]]);
});

test("remote wipe takes the account's secret as its second proof", async ({ tab }) => {
  const page = await tab();
  const said = await page.evaluate(async () => {
    // The home's side: a share opens by the hash of either proof.
    const shares = new Map<string, { share: Uint8Array; auths: string[] }>();
    const home = {
      open: async (id: string, auth: Uint8Array) => {
        const kept = shares.get(id);
        if (!kept?.auths.includes(auth.join())) throw new Error("no share");
        return { share: kept.share, failures: 0 };
      },
      put: async (id: string, share: Uint8Array, auths: Uint8Array[]) => void shares.set(id, { share, auths: auths.map((a) => a.join()) }),
      remove: async (id: string) => void shares.delete(id),
    };
    await store.save({ home: "here.example" }, []);
    await is.keep(["system-pin", "account"]);
    await store.relock(is.proof("system-pin"), { "system-pin": "keep", account: "keep" }, false, home, home);
    const opens = async (kind: string, home: unknown) => {
      const { Store } = await import("/src/shared/store.ts" as string);
      const fresh = await Store.open();
      return fresh.unlock(is.proof(kind), false, home).then(() => "opened", (error: Error) => error.message);
    };
    const said = [[...shares.values()].map((s) => s.auths.length), await opens("account", home), await opens("system-pin", home), await opens("account", null)];
    shares.clear();
    return [...said, await opens("account", home), await opens("system-pin", home)];
  });
  expect(said).toEqual([[2], "opened", "opened", "This lock needs its home server.", "no share", "no share"]);
});

test("a finger opens beside the PIN, whatever becomes of the PIN, and goes with it", async ({ tab }) => {
  const page = await tab();
  const said = await page.evaluate(async () => {
    const said: unknown[] = [];
    const change = (proof: unknown, next: object) => store.relock(proof, next, false, null, null).then(() => "changed", (error: Error) => error.message);
    const kinds = () => is.records("lock").then((all: any) => all.find(([name]: [string]) => name === "lock")[1].ways.map((w: any) => w.kind));
    await store.save({ home: "here.example" }, []);
    await is.lock();
    said.push(await change(null, { ...store.asIs(), finger: is.way("finger") }));
    said.push(await change(is.proof("pin"), { ...store.asIs(), finger: is.way("finger") }));
    said.push(await is.opens("finger"), await is.opens("pin"), await is.opens("finger", is.secrets.account));
    // As the page changes a PIN: it names no finger.
    said.push(await change(is.proof("pin"), { pin: { ...is.way("pin"), secret: is.secrets.account } }));
    said.push(await is.opens("finger"), await is.opens("pin"), await is.opens("pin", is.secrets.account));
    // Never without a PIN.
    said.push(await change(is.proof("finger"), { pin: null, finger: "keep" }), await kinds());
    return said;
  });
  expect(said).toEqual([
    "Enter your current PIN or password.",
    "changed",
    "here.example",
    "here.example",
    "Your finger or face doesn't open this device.",
    "changed",
    "here.example",
    "That password isn't right.",
    "here.example",
    "changed",
    ["device"],
  ]);
});

test("a PIN changed while its proof wasn't kept never gives the home the old PIN's proof", async ({ tab }) => {
  const page = await tab();
  const said = await page.evaluate(async () => {
    const said: unknown[] = [];
    const change = (proof: unknown, next: object, home: unknown = null) => store.relock(proof, next, false, home, home).then(() => "changed", (error: Error) => error.message);
    const puts: unknown[] = [];
    const home = { put: async (...all: unknown[]) => void puts.push(all), open: async () => Promise.reject(new Error("no share")), remove: async () => {} };
    await store.save({ home: "here.example" }, []);
    await is.lock();
    said.push(await change(is.proof("pin"), { ...store.asIs(), finger: is.way("finger") }));
    // As a tab closed right after the change was written leaves it.
    const { put } = IDBObjectStore.prototype;
    IDBObjectStore.prototype.put = function (value, key) {
      if (key === "lock-auths@2") throw new Error("crashed after the lock changed");
      return put.call(this, value, key);
    };
    said.push(await change(is.proof("finger"), { ...store.asIs(), pin: { secret: is.secrets.account, way: { ...is.way("pin").way, salt: new Uint8Array(16).fill(5) } } }));
    IDBObjectStore.prototype.put = put;
    // Remote wipe, proven by the finger, needs the PIN's proof too.
    said.push(await change(is.proof("finger"), store.asIs(), home));
    said.push(puts.length, await is.opens("pin", is.secrets.account));
    return said;
  });
  expect(said).toEqual(["changed", expect.stringContaining("crashed after the lock changed"), "Unlock once in each of your ways, then try again.", 0, "here.example"]);
});

test("a finger has a proof of its own for remote wipe, and opens nothing once the home's share is gone", async ({ tab }) => {
  const page = await tab();
  const said = await page.evaluate(async () => {
    const shares = new Map<string, { share: Uint8Array; auths: string[] }>();
    const home = {
      open: async (id: string, auth: Uint8Array) => {
        const kept = shares.get(id);
        if (!kept?.auths.includes(auth.join())) throw new Error("no share");
        return { share: kept.share, failures: 0 };
      },
      put: async (id: string, share: Uint8Array, auths: Uint8Array[]) => void shares.set(id, { share, auths: auths.map((a) => a.join()) }),
      remove: async (id: string) => void shares.delete(id),
    };
    await store.save({ home: "here.example" }, []);
    await is.keep(["system-pin", "account"]);
    await store.relock(is.proof("system-pin"), { ...store.asIs(), finger: is.way("finger") }, false, null, null);
    await store.relock(is.proof("system-pin"), { "system-pin": "keep", account: "keep" }, false, home, home);
    const opens = async (home: unknown) => {
      const { Store } = await import("/src/shared/store.ts" as string);
      const fresh = await Store.open();
      return fresh.unlock(is.proof("finger"), false, home).then(() => "opened", (error: Error) => error.message);
    };
    const said = [[...shares.values()].map((s) => s.auths.length), await opens(home), await opens(null)];
    shares.clear();
    return [...said, await opens(home)];
  });
  expect(said).toEqual([[3], "opened", "This lock needs its home server.", "no share"]);
});

test("a tab that opened before another set a lock writes nothing under the old key", async ({ tab }) => {
  const first = await tab();
  await first.evaluate(
    async ([place, m]) => {
      await store.begin();
      const history = await store.openHistory(() => {});
      history.keep(place, m);
      await history.newest(place, 1);
      await store.save({ home: "here.example" }, []);
      Object.assign(globalThis, { messages: history });
    },
    [place, message(1, "before")] as const,
  );
  const second = await tab();
  await second.evaluate(async () => {
    const seen = { stale: false };
    Object.assign(globalThis, { seen, messages: await store.openHistory(() => (seen.stale = true)) });
  });
  await first.evaluate(() => is.lock((globalThis as any).messages));
  await second.evaluate(([place, m]) => (globalThis as any).messages.keep(place, m), [place, message(2, "after")] as const);
  await expect.poll(() => second.evaluate(() => (globalThis as any).seen.stale), "the messages' key").toBe(true);
  const saved = await second.evaluate(() => store.save({ home: "old" }, []).then(() => "saved", (e: Error) => e.constructor.name));
  expect(saved, "the account's key").toBe("StaleKey");
  expect(await second.evaluate(() => is.records("account").then((r: any) => r.map(([name]: any) => name)))).toEqual(["account@2"]);
});

/// Everything the three databases hold.
const all = () =>
  Promise.all(
    ["moose", "moose-history", "moose-search"].map(
      (name) =>
        new Promise<unknown[]>((resolve, reject) => {
          const asked = indexedDB.open(name, 1);
          asked.onupgradeneeded = () => asked.transaction!.abort();
          asked.onerror = () => (asked.error?.name === "AbortError" ? resolve([]) : reject(asked.error));
          asked.onsuccess = () => {
            const db = asked.result;
            const tx = db.transaction([...db.objectStoreNames]);
            const read = [...db.objectStoreNames].flatMap((s) => [tx.objectStore(s).getAllKeys(), tx.objectStore(s).getAll()]);
            tx.oncomplete = () => (db.close(), resolve([name, ...read.map((r) => r.result)]));
          };
        }),
    ),
  ).then((read) =>
    JSON.stringify(read, (_, value) => (value instanceof ArrayBuffer ? [...new Uint8Array(value)] : ArrayBuffer.isView(value) ? [...(value as Uint8Array)] : value)),
  );

for (const since of ["signed out", "signed in again", "signed in again, with the messages emptied in their place", "changed the account's keys"] as const) {
  test(`a tab that opened before another ${since} writes and deletes nothing`, async ({ tab }) => {
    const [stale, own] = [await tab(), await tab()];
    await stale.evaluate(
      async ([place, m]) => {
        await store.newHistory(() => store.openHistory(() => {}));
        await store.save({ an: "account" }, [{ place: "a", text: "queued" }]);
        const history = store.history;
        history.keep(place, m);
        await history.newest(place, 1);
        Object.assign(globalThis, { kept: history });
      },
      [place, message(1, "of the first sign-in")] as const,
    );
    await own.close();
    const next = await tab();
    await next.evaluate(
      async ([since, place, m]) => {
        const history = await store.openHistory(() => {});
        await store.load();
        if (since === "changed the account's keys") return store.save({ another: "account" }, [], undefined, true);
        // Where they couldn't be deleted, what other tabs have open stays so,
        // and this one's index is left behind.
        const whole = indexedDB.deleteDatabase;
        if (since.endsWith("in their place")) indexedDB.deleteDatabase = (() => undefined) as never;
        await store.forget().catch(() => {});
        indexedDB.deleteDatabase = whole;
        if (since.endsWith("in their place")) await store.openHistory(() => {});
        if (!since.startsWith("signed in again")) return;
        await store.newHistory(() => store.openHistory(() => {}));
        await store.save({ another: "account" }, []);
        if (since.endsWith("in their place")) store.history.index.change = async () => {};
        store.history.keep(place, m);
        await store.history.newest(place, 1);
        void history;
      },
      [since, place, message(1, "of the second sign-in")] as const,
    );
    // The index is made after the messages are there.
    await next.waitForTimeout(1000);
    const before = await stale.evaluate(all);
    const said = await stale.evaluate(
      async ([place, m]) => {
        const tries: Record<string, () => Promise<unknown>> = {
          load: () => store.load(),
          save: () => store.save({ an: "account" }, []),
          "save with new keys": () => store.save({ an: "account" }, [], undefined, true),
          queued: () => store.saveQueued([{ place: "a", text: "late" }]),
          drafts: () => store.changeWritten("me", { drafts: { a: { text: "a" } } }),
          unsent: () => store.changeUnsent("me", () => 1),
          "no drafts": () => store.eraseDrafts(),
          desk: () => store.changeDesk(() => ({ place: null, steps: [] })),
          "signing in": () => store.saveSigningIn({ a: 1 }),
          "signed in": () => store.saveSigningIn(null),
          told: () => store.tell(["a"]),
          lock: () => is.lock(),
          "another account": () => store.newHistory(() => Promise.reject(new Error("none"))),
          forget: () => store.forget(),
        };
        const said: Record<string, string> = {};
        for (const [name, run] of Object.entries(tries)) said[name] = await run().then(() => "done", (e: Error) => e.constructor.name);
        const history = (globalThis as any).kept;
        history.keep(place, m);
        history.drop?.(place, 1, 1);
        history.forget(place.where);
        history.index.catchUp();
        await new Promise((resolve) => setTimeout(resolve, 1000));
        return said;
      },
      [place, message(2, "late")] as const,
    );
    for (const [name, how] of Object.entries(said)) expect(how, name).toBe("StaleKey");
    // Read in a tab of its own: the first one's are closed where they went.
    const after = await stale.evaluate(all);
    if (since === "changed the account's keys") {
      // The messages are the same account's.
      const [kv, wasKv] = [after, before].map((read) => JSON.stringify(JSON.parse(read)[0]));
      expect(kv).toBe(wasKv);
    } else expect(after).toBe(before);
  });
}

test("what an account left is looked at and deleted with no other tab at the same, and an account's database that isn't there is left alone", async ({ tab }) => {
  const [one, two] = [await tab(), await tab()];
  await one.evaluate(async () => {
    await store.save({ an: "account" }, []);
    const g = globalThis as any;
    await new Promise<void>((held) => void navigator.locks.request("moose-forgetting", () => (held(), new Promise((done) => (g.letGo = done)))));
  });
  const has = () => one.evaluate(async () => !!(await store.load()));
  await two.evaluate(async () => {
    const { Store } = await import("/src/shared/store.ts" as string);
    const g = globalThis as any;
    g.deleted = [];
    const { deleteDatabase } = IDBFactory.prototype;
    IDBFactory.prototype.deleteDatabase = function (name) {
      g.deleted.push(name);
      return deleteDatabase.call(this, name);
    };
    const of = await Store.marks();
    g.done = Store.finishLeaving(of);
    g.again = () => ((g.deleted = []), Store.finishLeaving(of));
  });
  await two.waitForTimeout(1000);
  expect(await has()).toBe(true);
  await one.evaluate(() => (globalThis as any).letGo());
  await two.evaluate(() => (globalThis as any).done);
  expect(await two.evaluate(() => (globalThis as any).deleted)).toContain("moose");
  await two.evaluate(() => (globalThis as any).again());
  expect(await two.evaluate(() => (globalThis as any).deleted)).toEqual(expect.arrayContaining(["moose-history"]));
  expect(await two.evaluate(() => (globalThis as any).deleted)).not.toContain("moose");
});

test("what a release without sign-ins kept opens, takes one, and still opens there", async ({ tab }) => {
  const page = await tab();
  await page.evaluate(
    async ([place, m]) => {
      await store.newHistory(() => store.openHistory(() => {}));
      await store.save({ an: "account" }, []);
      store.history.keep(place, m);
      await store.history.newest(place, 1);
      const without = (name: string, at: string) =>
        new Promise<void>((resolve) => {
          const asked = indexedDB.open(name, 1);
          asked.onsuccess = () => {
            const tx = asked.result.transaction(at, "readwrite");
            tx.objectStore(at).delete("signIn");
            tx.oncomplete = () => (asked.result.close(), resolve());
          };
        });
      await without("moose", "kv");
      await without("moose-history", "meta");
    },
    [place, message(1, "from before")] as const,
  );
  await page.close();
  for (const again of [false, true]) {
    const next = await tab();
    const read = await next.evaluate(
      async ([place, m]) => {
        const history = await store.openHistory(() => {});
        const kept = { account: await store.load(), texts: (await history.newest(place, 9)).messages.map((m: any) => m.text), never: store.neverHeld() };
        history.keep(place, m);
        await history.newest(place, 9);
        await store.save({ an: "account" }, []);
        return { ...kept, marks: (await is.records("signIn")).length };
      },
      [place, message(2, "from after")] as const,
    );
    expect(read).toEqual({ account: { an: "account" }, texts: again ? ["from before", "from after"] : ["from before"], never: false, marks: 1 });
    await next.close();
  }
});

test("a lock set while the kept messages are damaged still opens the account", async ({ tab }) => {
  const page = await tab();
  const damaged = () => {
    const open = indexedDB.open.bind(indexedDB);
    indexedDB.open = (name: string, version?: number) => {
      if (name !== "moose-history") return open(name, version);
      const failed: any = { error: new DOMException("Internal error.", "UnknownError") };
      setTimeout(() => failed.onerror?.());
      return failed;
    };
  };
  await page.evaluate(damaged);
  await page.evaluate(async () => {
    await store.save({ home: "here.example" }, []);
    await is.lock(true).catch(() => {});
  });
  await page.close();
  const next = await tab();
  await next.evaluate(damaged);
  expect(await next.evaluate(() => is.opens("pin"))).toBe("here.example");
});
