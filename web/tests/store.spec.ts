// What a first lock does to what is kept here while it is set: the store
// itself on the real disk of a real browser, with no server. Each page is a
// tab of its own. The order two things take is forced, not waited for.

import { test as base, expect, type Page } from "@playwright/test";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import { watchConsole } from "./console";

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
              const asked = indexedDB.open("moose");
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
  }, "/src/store.ts");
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

test("neither way out of a device leaves the names its notifications show", async ({ tab }) => {
  for (const way of ["forget", "erase"]) {
    const page = await tab();
    const left = await page.evaluate(async (way) => {
      const { Store } = await import("/src/store.ts" as string);
      // As the service worker of an earlier release leaves it: open.
      const held = await new Promise<IDBDatabase>((resolve) => {
        const asked = indexedDB.open("moose-push", 1);
        asked.onupgradeneeded = () =>
          asked.result.createObjectStore("names", { keyPath: "id" }).put({ id: "token", name: "Ana" });
        asked.onsuccess = () => resolve(asked.result);
      });
      await (way === "forget" ? store.forget() : Store.erase());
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
      const before = (await is.records("unkept")).length;
      // The messages' own database stays held, so this doesn't end.
      void store.forget();
      return before;
    },
    [place, message(1, "waiting"), holdHistory.toString()] as const,
  );
  expect(waiting).toBe(1);
  await expect.poll(() => page.evaluate(() => is.records("account").then((r: any) => r.length))).toBe(0);
  expect(await page.evaluate(() => is.records("unkept").then((r: any) => r.length))).toBe(0);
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

for (const since of ["signed out", "signed in again", "signed in again, with the messages emptied in their place", "changed the account's keys", "erased the device"] as const) {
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
        if (since === "erased the device") return store.erase();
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
    if (since !== "erased the device") await next.waitForTimeout(1000);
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
          erase: () => store.erase(),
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
    // Gone with the database itself, it opens and changes nothing.
    const refused = since === "erased the device" ? /^(StaleKey|DOMException)$/ : /^StaleKey$/;
    for (const [name, how] of Object.entries(said)) expect(how, name).toMatch(refused);
    // Read in a tab of its own: the first one's are closed where they went.
    const after = await stale.evaluate(all);
    if (since === "changed the account's keys") {
      // The messages are the same account's.
      const [kv, wasKv] = [after, before].map((read) => JSON.stringify(JSON.parse(read)[0]));
      expect(kv).toBe(wasKv);
    } else expect(after).toBe(before);
  });
}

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
