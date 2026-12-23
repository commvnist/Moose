// A device that was already in use starts to have the system's key store open
// it: the store itself on the real disk of a real browser, from profiles made
// by the store of 0.9.2 (tests/data), and that one on what comes of them.

import { test as base, expect, type Page } from "@playwright/test";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import { watchConsole } from "./console";

watchConsole();

let server: ViteDevServer;
declare const at: any;

/// Opens a tab of its own, with what the tests share in `at`.
const test = base.extend<{ tab: () => Promise<Page> }>({
  tab: ({ context }, use) =>
    use(async () => {
      const page = await context.newPage();
      await page.goto(server.resolvedUrls!.local[0]);
      await page.evaluate(share);
      return page;
    }),
});

test.beforeAll(async () => {
  server = await createServer({
    root: fileURLToPath(new URL("..", import.meta.url)),
    configFile: false,
    logLevel: "error",
    cacheDir: fileURLToPath(new URL("../node_modules/.vite-renew", import.meta.url)),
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

async function share() {
  const now = await import("/src/store.ts" as string);
  const then = await import("/tests/data/store-0.9.2.js" as string);
  const bytes = (n: number) => new Uint8Array(32).fill(n);
  const S = bytes(2);
  const secrets: Record<string, Uint8Array> = {
    pin: bytes(7),
    system: S,
    account: bytes(3),
    "system-pin": await now.systemPinSecret(bytes(7), S),
  };
  const cost = { salt: new Uint8Array(16), m: 1, t: 1, p: 1 };
  const ways: Record<string, object> = {
    pin: { kind: "pin", ...cost, digits: false },
    system: { kind: "system" },
    account: { kind: "account", item: "device-key/00" },
    "system-pin": { kind: "system-pin", ...cost },
  };
  const place = { where: "here", root: "r" };
  const message = (id: number, text: string) => ({ id, channel: 1, sender: 2, sentAt: 1, serverTime: id, text, held: null, attachments: [] });
  const written = (history: any) =>
    new Promise<void>((done) => {
      const look = () => (history.unwritten().length === 0 ? done() : setTimeout(look, 10));
      look();
    });

  /// The home's shares, on the disk so that each tab finds them.
  const shares = () => JSON.parse(localStorage.getItem("shares") ?? "{}") as Record<string, { share: number[]; auths: string[] }>;
  const home = {
    open: async (id: string, auth: Uint8Array) => {
      const kept = shares()[id];
      if (!kept) throw new now.LockGone();
      if (!kept.auths.includes(auth.join())) throw new now.RemoteWrong(9);
      return { share: new Uint8Array(kept.share), failures: 0 };
    },
    put: async (id: string, share: Uint8Array, auths: Uint8Array[], keep: string | null) => {
      const before = shares();
      const kept = keep && before[keep] ? { [keep]: before[keep] } : {};
      localStorage.setItem("shares", JSON.stringify({ ...kept, [id]: { share: [...share], auths: auths.map((a) => a.join()) } }));
    },
    remove: async (id: string) => {
      const { [id]: _, ...rest } = shares();
      localStorage.setItem("shares", JSON.stringify(rest));
    },
  };

  const proof = (kind: string) => ({ kind, secret: secrets[kind] });
  /// Every record and message kept, with what each is as text.
  const disk = async () => {
    const all: [string, any][] = [];
    for (const [name, stores] of [["moose", ["kv"]], ["moose-history", ["messages"]]] as const) {
      const db = await new Promise<IDBDatabase>((done) => (indexedDB.open(name).onsuccess = (e) => done((e.target as IDBOpenDBRequest).result)));
      for (const store of stores) {
        await new Promise<void>((done) => {
          const cursor = db.transaction(store).objectStore(store).openCursor();
          cursor.onsuccess = () => {
            const row = cursor.result;
            if (!row) return done();
            all.push([`${store}/${String(row.key)}`, row.value]);
            row.continue();
          };
        });
      }
      db.close();
    }
    return all;
  };

  Object.assign(globalThis, {
    at: {
      now, then, secrets, home, proof, disk, place, message, written, shares,
      way: (kind: string) => ({ secret: secrets[kind], way: ways[kind] }),
      seal: async () => ({ blob: new Uint8Array([9, 9]), hash: await now.sha256(S) }),
      /// A profile as 0.9.2 leaves it, locked as `kind` says, with something
      /// of all it keeps; the last message only beside the account.
      make: async (kind: string) => {
        localStorage.clear();
        await then.Store.erase();
        const store = await then.Store.open();
        await store.save({ home: "here.example" }, []);
        await store.changeWritten("me", { drafts: { early: { text: "early" } } });
        const history = await store.openHistory(() => {});
        for (let id = 1; id <= 3; id++) history.keep(place, message(id, `m${id}`));
        await written(history);
        const pin = (digits: boolean) => ({ secret: secrets.pin, way: { ...ways.pin, digits } });
        const remote = kind === "remote" ? home : null;
        if (kind !== "never") await store.relock(null, { pin: pin(kind !== "passphrase"), passkey: null }, history, remote, remote);
        if (kind === "off") await store.relock(proof("pin"), { pin: null, passkey: null }, history, null, null);
        await store.save({ home: "here.example" }, []);
        await store.saveQueued([{ text: "queued" }]);
        await store.changeWritten("me", { drafts: { late: { text: "late" } } });
        await store.changeDesk(() => ({ place: "desk" }));
        await store.saveSigningIn({ half: "way" });
        store.hand([{ place, keep: message(4, "m4") }]);
        await store.onDisk();
      },
      /// What `store`, open, holds.
      holds: async (store: any) => {
        const [account, queued, drafts, desk, signing] = [
          await store.load(), await store.loadQueued(), await store.written("me"), await store.loadDesk(), await store.loadSigningIn(),
        ];
        const history = await store.openHistory(() => {});
        await written(history);
        const kept = (await history.newest(place, 20)).messages.map((m: any) => m.text);
        return { home: account?.home, queued: queued.map((q: any) => q.text), drafts: Object.keys(drafts.drafts).sort(), desk: desk?.place, signing: signing?.half, kept };
      },
      /// Opens the profile as the app would: by the system's key store where
      /// it is a way, else with what is asked for.
      open: async (kind?: string, Store = now.Store) => {
        const store = await Store.open();
        const asked = store.locked();
        if (!asked) return store;
        const by = kind ?? (asked.system ? "system" : store.way("system-pin") ? "system-pin" : "pin");
        await store.unlock(proof(by), true, home);
        return store;
      },
      /// The ways a device of `kind` moves to, as the app chooses them.
      waysOf: (kind: string) =>
        kind === "never" || kind === "off" ? ["system", "account"] : kind === "passphrase" ? ["pin", "account"] : ["system-pin", "account"],
      move: async (kind: string, store: any, history: any = true) => {
        const asked = kind === "never" || kind === "off" ? null : proof("pin");
        const remote = kind === "remote" ? home : null;
        await store.startKeeping(at.waysOf(kind).map(at.way), await at.seal(), history, remote, asked, remote);
      },
    },
  });
}

const KINDS = ["never", "off", "pin", "passphrase", "remote"] as const;
const ALL = { home: "here.example", queued: ["queued"], drafts: ["early", "late"], desk: "desk", signing: "way", kept: ["m1", "m2", "m3", "m4"] };

for (const kind of KINDS) {
  test(`a profile of 0.9.2 (${kind}) holds everything after it moved, and nothing of the old key opens it`, async ({ tab }) => {
    let page = await tab();
    await page.evaluate((kind) => at.make(kind), kind);
    await page.close();
    page = await tab();
    const olds = await page.evaluate(async (kind) => {
      const store = await at.open();
      const old = store.key;
      await at.move(kind, store);
      // Every record and message, tried with the key from before.
      const opened: string[] = [];
      for (const [name, record] of await at.disk()) {
        if (record instanceof CryptoKey) opened.push(`${name} is a key`);
        if (name !== "kv/lock" && !(record?.iv && record?.data)) continue;
        const place = name.startsWith("messages/") ? { additionalData: new TextEncoder().encode(JSON.stringify(record.k)) } : {};
        for (const [what, sealed] of name === "kv/lock" ? record.ways.map((w: any) => [`way ${w.kind}`, w.wrap]) : [[name, record]]) {
          for (const more of [place, { additionalData: new TextEncoder().encode(JSON.stringify("moose.v1 device-lock wrap")) }]) {
            await crypto.subtle.decrypt({ name: "AES-GCM", iv: sealed.iv, ...more }, old, sealed.data).then(() => opened.push(what), () => undefined);
          }
        }
      }
      const lock = (await at.disk()).find(([name]: [string]) => name === "kv/lock")![1];
      return { opened, both: "renewing" in lock || "rekeying" in lock, ways: lock.ways.map((w: any) => w.kind), idle: lock.idle };
    }, kind);
    expect(olds.opened).toEqual([]);
    expect(olds.both).toBe(false);
    await page.close();
    // By each of its ways, in a tab each.
    for (const way of olds.ways) {
      page = await tab();
      expect(await page.evaluate(async (way) => at.holds(await at.open(way)), way), way).toEqual(ALL);
      await page.close();
    }
    // The PIN alone opens none that the system's key store goes with.
    page = await tab();
    const alone = await page.evaluate(async () => {
      const store = await at.now.Store.open();
      return store.unlock({ kind: "system-pin", secret: at.secrets.pin }, true, at.home).then(() => "opened", (e: Error) => e.message);
    });
    expect(alone).toMatch(kind === "pin" ? /^That PIN isn't right/ : kind === "remote" ? /^That PIN isn't right/ : /no such way/);
    if (kind === "remote") expect(await page.evaluate(() => Object.values(at.shares()).map((s: any) => s.auths.length))).toEqual([2]);
  });

  test(`a profile of 0.9.2 (${kind}) holds everything wherever its move stopped`, async ({ tab }) => {
    test.setTimeout(240_000);
    let moved = 0;
    let ended = false;
    for (let writes = 0; !ended; writes++) {
      let page = await tab();
      await page.evaluate((kind) => at.make(kind), kind);
      await page.close();
      page = await tab();
      // The app ends before the write after `writes` of them: nothing is
      // written from there on.
      ended = await page.evaluate(
        async ([kind, writes]) => {
          const store = await at.open();
          const { transaction } = IDBDatabase.prototype;
          let left = writes;
          IDBDatabase.prototype.transaction = function (names, mode, options) {
            if (mode === "readwrite" && left-- <= 0) throw new DOMException("the app ended", "AbortError");
            return transaction.call(this, names, mode, options);
          };
          return at.move(kind, store).then(() => true, (error: Error) => {
            if (!/the app ended/.test(error.message)) throw error;
            return false;
          });
        },
        [kind, writes] as const,
      );
      await page.close();
      for (const again of [false, true]) {
        page = await tab();
        const found = await page.evaluate(async () => {
          const store = await at.open();
          const holds = await at.holds(store);
          const lock = (await at.disk()).find(([name]: [string]) => name === "kv/lock")?.[1];
          return { holds, kept: store.isKept(), both: !!lock && ("renewing" in lock || "rekeying" in lock) };
        });
        expect(found.holds, `after ${writes} writes${again ? ", opened again" : ""}`).toEqual(ALL);
        expect(found.both, `after ${writes} writes`).toBe(false);
        if (!again && found.kept) moved++;
        await page.close();
      }
    }
    // It was stopped on both sides of the lock's change.
    expect(moved).toBeGreaterThan(3);
  });

  test(`0.9.2 on a profile that moved (${kind}) deletes nothing`, async ({ tab }) => {
    let page = await tab();
    await page.evaluate((kind) => at.make(kind), kind);
    await page.evaluate(async (kind) => at.move(kind, await at.open()), kind);
    const names = await page.evaluate(async () => (await at.disk()).map(([name]: [string]) => name));
    await page.close();
    page = await tab();
    const said = await page.evaluate(async () => {
      const store = await at.then.Store.open();
      const locked = store.locked();
      const how = await store.unlock(at.proof("pin"), true, at.home).then(() => "opened", (e: Error) => e.message);
      return { locked, how, holds: how === "opened" ? await at.holds(store) : null };
    });
    if (kind === "passphrase") {
      expect(said.how).toBe("opened");
      expect(said.holds).toEqual(ALL);
    } else {
      expect(said.how).toBe("This device has no such way to open.");
      expect(said.locked).toEqual(kind === "remote" ? { remote: true } : {});
      expect(await page.evaluate(async () => (await at.disk()).map(([name]: [string]) => name))).toEqual(names);
    }
    await page.close();
    page = await tab();
    expect(await page.evaluate(async () => at.holds(await at.open()))).toEqual(ALL);
  });
}

for (const kind of ["never", "off"] as const) {
  test(`what is written and received while a device moves (${kind}) stays`, async ({ tab }) => {
    let page = await tab();
    await page.evaluate((kind) => at.make(kind), kind);
    await page.close();
    page = await tab();
    const last = await page.evaluate(async (kind) => {
      const store = await at.open();
      await store.load();
      const history = await store.openHistory(() => {});
      await store.save({ home: "here.example" }, [{ text: "queued" }]);
      let id = 4;
      let moving = true;
      const busy = (async () => {
        while (moving) {
          id++;
          history.keep(at.place, at.message(id, `m${id}`));
          await store.changeWritten("me", { drafts: { [`d${id}`]: { text: "x" } } });
          // As the app does: beside the account, or all of it where another
          // mark is there.
          if (!(await store.saveQueued([{ text: `q${id}` }]))) await store.save({ home: "here.example" }, [{ text: `q${id}` }]);
        }
      })();
      await at.move(kind, store, history);
      moving = false;
      await busy;
      return id;
    }, kind);
    await page.close();
    page = await tab();
    const holds = await page.evaluate(async () => at.holds(await at.open()));
    const ids = Array.from({ length: last - 4 }, (_, i) => i + 5);
    expect(last).toBeGreaterThan(5);
    expect(holds.queued).toEqual([`q${last}`]);
    expect(holds.drafts).toEqual(["early", "late", ...ids.map((n) => `d${n}`)].sort());
    expect(holds.kept).toEqual(["m1", "m2", "m3", "m4", ...ids.map((n) => `m${n}`)].slice(-20));
  });
}

test("0.9.2 on a profile whose move was cut short takes nothing from the version that goes on with it", async ({ tab }) => {
  let page = await tab();
  await page.evaluate(async () => {
    await at.make("passphrase");
    const store = await at.open();
    const { transaction } = IDBDatabase.prototype;
    IDBDatabase.prototype.transaction = function (names, mode, options) {
      // Only the lock's change was written.
      if (mode === "readwrite" && store.isKept()) throw new DOMException("the app ended", "AbortError");
      return transaction.call(this, names, mode, options);
    };
    await at.move("passphrase", store).catch(() => undefined);
  });
  await page.close();
  page = await tab();
  const said = await page.evaluate(async () => {
    const store = await at.then.Store.open();
    await store.unlock(at.proof("pin"), true, null);
    return store.load().then(() => "loaded", () => "it didn't open");
  });
  expect(said).toBe("it didn't open");
  await page.close();
  page = await tab();
  expect(await page.evaluate(async () => at.holds(await at.open()))).toEqual(ALL);
});

test("a record that doesn't open when a device moves is set aside, and an account that doesn't stops it", async ({ tab }) => {
  for (const name of ["drafts@2", "account@2-queued", "account@2"]) {
    const page = await tab();
    const said = await page.evaluate(async (name) => {
      await at.make("off");
      const store = await at.open();
      const db: IDBDatabase = store.db.now;
      await new Promise<void>((done) => {
        const kv = db.transaction("kv", "readwrite").objectStore("kv");
        const asked = kv.get(name);
        asked.onsuccess = () => {
          new Uint8Array(asked.result.data)[0] ^= 1;
          kv.put(asked.result, name).onsuccess = () => done();
        };
      });
      const how = await at.move("off", store).then(() => "moved", () => "stopped");
      return [how, (await at.disk()).map(([at]: [string]) => at).filter((at: string) => at.includes(`/${name}`)).map((at: string) => at.replace(/\/[\d,]+$/, ""))];
    }, name);
    expect(said).toEqual(name === "account@2" ? ["stopped", expect.arrayContaining(["kv/account@2"])] : ["moved", [`kv/unopened/${name}`]]);
    await page.close();
  }
});

test("a device set anew asks for the lock's PIN where it has one", async ({ tab }) => {
  const page = await tab();
  const said = await page.evaluate(async () => {
    await at.make("pin");
    const store = await at.open();
    const ways = [at.way("system"), at.way("account")];
    const go = async (proof: unknown) => store.startKeeping(ways, await at.seal(), true, null, proof, null).then(() => "moved", (e: Error) => e.message);
    return [await go(null), await go({ kind: "pin", secret: at.secrets.account }), store.isKept(), await go(at.proof("pin")), store.isKept()];
  });
  expect(said).toEqual(["Enter your current PIN or use your passkey.", "That PIN isn't right.", false, "moved", true]);
});
