// What the app's worker does between its engines and its disk: the worker
// itself in a real browser, with the real disk, on a stand-in engine
// (tests/fake/engine.ts), with no server. Each page is a tab of its own.

import { test, expect, type BrowserContext, type Page, type Worker } from "@playwright/test";
import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import type { Part } from "./fake/engine";

const path = (p: string) => fileURLToPath(new URL(p, import.meta.url));
let server: ViteDevServer;
let origin: string;

/// Put before the worker: every server is out of its reach, until a test
/// speaks for one.
const ALONE = `
globalThis.sockets = [];
globalThis.fetch = () => Promise.reject(new TypeError("offline"));
globalThis.WebSocket = class {
  static OPEN = 1;
  readyState = 0;
  constructor(url) { this.host = new URL(url).host; sockets.push(this); }
  send() {}
  close() { this.closed = true; }
};
`;
/// Put after it: what a test asks of it and looks at.
const INSIDE = "\nglobalThis.inside = { serve, sessionOf, conns, saver, finishAccount, accountWarning };";

test.beforeAll(async () => {
  const asked = readdirSync(path("../src"))
    .filter((f) => f.endsWith(".ts"))
    .flatMap((f) => [...readFileSync(path(`../src/${f}`), "utf8").matchAll(/\{([^}]*)\} from "\.\/wasm\/comvoip_wasm\.js"/g)]);
  const names = new Set(asked.flatMap(([, list]) => list.split(",").flatMap((n) => n.trim() || [])));
  const made = readFileSync(path("./fake/engine.ts"), "utf8");
  const missing = [...names].filter((n) => !new RegExp(`export (const|class) ${n}\\b`).test(made));
  server = await createServer({
    root: path(".."),
    configFile: false,
    logLevel: "error",
    cacheDir: path("../node_modules/.vite-worker"),
    server: { host: "127.0.0.1", port: 0, hmr: false },
    plugins: [
      {
        name: "stand-in",
        enforce: "pre",
        resolveId(id) {
          if (id.endsWith("/comvoip_wasm.js")) return path("./fake/engine.ts");
          if (id.includes("comvoip_wasm_bg.wasm")) return "\0no-wasm";
        },
        load: (id) => (id === "\0no-wasm" ? "export default ''" : undefined),
        transform(code, id) {
          if (id.endsWith("/fake/engine.ts"))
            return code + missing.map((n) => `\nexport const ${n} = () => { throw new Error("${n}: not in the stand-in"); };`).join("");
          if (id.endsWith("/src/worker.ts")) return ALONE + code + INSIDE;
        },
        configureServer: (s) => () => {
          s.middlewares.use((_, response) => response.setHeader("content-type", "text/html").end("<title>a tab</title>"));
        },
      },
    ],
  });
  await server.listen();
  origin = server.resolvedUrls!.local[0];
});

test.afterAll(() => server.close());

const HOME = "here.example";
/// A conversation the home hosts, on the one connection there.
const ROOM = `${HOME}/7`;
/// Another there.
const OTHER = `${HOME}/8`;
/// Where the home's community is followed, in the tests that have one.
const HUB = "hub.example";

/// Keeps an account in two conversations in this browser; `followed`, also
/// in its home's community, which has moved to `HUB`.
async function device(context: BrowserContext, followed = false) {
  const page = await context.newPage();
  await page.goto(origin);
  await page.evaluate(
    async ([home, rooms, hub, store, engine]) => {
      const { Store } = await import(store);
      const { snapshotOf } = await import(engine);
      const account = {
        ...{ home, identity: JSON.stringify({ document: "" }), list: [], vaultKey: null, token: null },
        ...{ recovery: null, recoveryMadeAt: 0, friends: [], verified: [], keyNotices: [], conversations: [] },
        ...{ asked: {}, outbox: [], dmsToStart: [], dmsAtHome: true, profileKey: "AA" },
        servers: !hub ? {} : { [home]: { snapshot: snapshotOf("9"), intent: null, inviteLink: null, at: { host: hub, space: "9" } } },
        spaces: Object.fromEntries(rooms.map((r) => [r, { snapshot: snapshotOf(r.split("/")[1]), intent: null, invites: [] }])),
      };
      await (await Store.open()).save(account, []);
    },
    [HOME, [ROOM, OTHER], followed ? HUB : "", "/src/store.ts", "/tests/fake/engine.ts"] as const,
  );
  await page.close();
}

/// The worker of the app opened in a tab of its own.
async function tab(context: BrowserContext): Promise<{ page: Page; worker: Worker }> {
  const page = await context.newPage();
  await page.goto(origin);
  const started = page.waitForEvent("worker");
  await page.evaluate(() => void new Worker("/src/worker.ts", { type: "module" }));
  const worker = await started;
  await expect.poll(() => worker.evaluate(() => "inside" in globalThis)).toBe(true);
  await worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }));
  return { page, worker };
}
type Tab = Awaited<ReturnType<typeof tab>>;

const ask = ({ worker }: Tab, request: Record<string, unknown>) =>
  worker.evaluate((r) => (globalThis as any).inside.serve(r), { conversation: ROOM, ...request });
/// Writes a message, and waits until it is kept.
async function write(tab: Tab, text: string, conversation: string | undefined = ROOM) {
  await ask(tab, { op: "send", key: text, channel: 1, text, conversation });
  await tab.worker.evaluate(() => (globalThis as any).inside.saver.settled());
}
/// Has the tab save its account, over any other tab's.
const save = (tab: Tab) => ask(tab, { op: "keepEmoji", used: [] });
/// The messages shown on their way or not sent.
const rows = ({ worker }: Tab, place = ROOM): Promise<[string, string][]> =>
  worker.evaluate(
    (room) => (globalThis as any).inside.sessionOf(room).screen.pending.map((p: any) => [p.text, p.failed ? "not sent" : "on its way"]),
    place,
  );
/// What the tab's engine is to send.
const sends = ({ worker }: Tab, place = ROOM): Promise<string[]> =>
  worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.map((t: any) => t.text), place);
/// Has the server `host` send one frame that carries `parts`.
const says = ({ worker }: Tab, host: string, ...parts: Part[]) =>
  worker.evaluate(
    ([from, frame]) => {
      const data = new TextEncoder().encode(JSON.stringify(frame)).buffer;
      (globalThis as any).sockets.findLast((s: any) => s.host === from).onmessage({ data });
    },
    [host, parts] as const,
  );
/// How often the app has connected to `host`.
const connections = ({ worker }: Tab, host: string): Promise<number> =>
  worker.evaluate((to) => (globalThis as any).sockets.filter((s: any) => s.host === to).length, host);
/// What the conversation `ROOM` says, its engine gone or not.
const said = ({ worker }: Tab): Promise<string | null> =>
  worker.evaluate(([home, room]) => (globalThis as any).inside.conns.get(home).spaces.get(room).screen.notice, [HOME, ROOM] as const);
/// How often the app has closed a connection itself.
const closed = ({ worker }: Tab): Promise<number> => worker.evaluate(() => (globalThis as any).sockets.filter((s: any) => s.closed).length);
/// What is said at `place`.
const notice = ({ worker }: Tab, place: string): Promise<string | null> =>
  worker.evaluate((at) => (globalThis as any).inside.sessionOf(at).screen.notice, place);

test("a message removed in one tab isn't sent by another tab's account, opened after", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "taken back");
  await save(two);
  const third = await tab(context);
  // The account on disk is now one that still sends it.
  await save(one);
  await one.page.close();
  await two.page.close();
  await expect.poll(() => rows(third)).toEqual([["taken back", "not sent"]]);
  await ask(third, { op: "discard", key: "taken back" });
  await third.page.close();
  const next = await tab(context);
  expect([await rows(next), await sends(next)]).toEqual([[], []]);
});

test("a message removed while another tab still sends it isn't sent once that tab saves last", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "taken back");
  await save(one);
  const holds = await tab(context);
  expect(await sends(holds)).toEqual(["taken back"]);
  await save(two);
  await says(one, HOME, { space: "7", refuse: "taken back" });
  const last = await tab(context);
  await expect.poll(() => rows(last)).toEqual([["taken back", "not sent"]]);
  await ask(last, { op: "discard", key: "taken back" });
  // This tab holds nothing of it, but the one that does still runs.
  await save(last);
  await save(holds);
  for (const { page } of [one, two, last, holds]) await page.close();
  const next = await tab(context);
  expect([await rows(next), await sends(next)]).toEqual([[], []]);
});

test("what waits to be sent and has no entry among the messages written goes on after a restart", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await ask(one, { op: "react", target: 5, targetRef: "r", emoji: "x", channel: 1, remove: false });
  await save(one);
  expect(await sends(one)).toHaveLength(1);
  await one.page.close();
  expect(await sends(await tab(context))).toHaveLength(1);
});

/// Keeps a message in this browser, with no account; and those kept now.
async function keepMessage(context: BrowserContext) {
  const page = await context.newPage();
  await page.goto(origin);
  await page.evaluate(async (store) => {
    const { Store } = await import(store);
    const history = await (await Store.open()).openHistory(() => {});
    const place = { where: "here", root: "r" };
    history.keep(place, { id: 1, channel: 1, sender: 2, sentAt: 1, serverTime: 1, text: "kept", held: null, attachments: [] });
    await history.newest(place, 1);
  }, "/src/store.ts");
  await page.close();
}
const messagesKept = ({ page }: Tab): Promise<number> =>
  page.evaluate(
    () =>
      new Promise((resolve) => {
        const asked = indexedDB.open("comvoip-history");
        asked.onsuccess = () => {
          const count = asked.result.transaction("messages").objectStore("messages").count();
          count.onsuccess = () => (asked.result.close(), resolve(count.result));
        };
      }),
  );

/// Signs an account in, in a tab that has none.
const signIn = ({ worker }: Tab) =>
  worker.evaluate(async (home) => {
    const account = {
      ...{ home, identity: JSON.stringify({ document: "" }), list: [], vaultKey: null, token: null, servers: {}, spaces: {} },
      ...{ recovery: null, recoveryMadeAt: 0, friends: [], verified: [], keyNotices: [], conversations: [] },
      ...{ asked: {}, outbox: [], dmsToStart: [], dmsAtHome: true, profileKey: "AA" },
    };
    await (globalThis as any).inside.finishAccount(account, { token: "t" });
  }, HOME);
/// The warning about the account the app shows.
const accountWarning = ({ worker }: Tab): Promise<string> => worker.evaluate(() => (globalThis as any).inside.accountWarning() ?? "");

test("messages stay when no account is found, and go once another is made", async ({ context }) => {
  await keepMessage(context);
  const app = await tab(context);
  expect(await messagesKept(app)).toBe(1);
  await signIn(app);
  expect(await messagesKept(app)).toBe(0);
});

/// Holds the search index's lock in the tab's page, as a tab that hangs does.
const hangSearch = ({ page }: Tab) =>
  page.evaluate(() => new Promise<void>((held) => void navigator.locks.request("comvoip-search-index", () => (held(), new Promise(() => {})))));

test("signing in deletes another account's messages when they can't be emptied", async ({ context }) => {
  await keepMessage(context);
  const app = await tab(context);
  await hangSearch(app);
  await signIn(app);
  expect(await messagesKept(app)).toBe(0);
  expect(await accountWarning(app)).not.toContain("can't be stored");
});

test("signing in goes on without kept messages when another account's can't be deleted, and the next start deletes them", async ({ context }) => {
  await keepMessage(context);
  const app = await tab(context);
  await hangSearch(app);
  // A tab that never lets go of them.
  await app.page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const asked = indexedDB.open("comvoip-history");
        asked.onsuccess = () => {
          (globalThis as any).held = asked.result;
          resolve();
        };
      }),
  );
  await signIn(app);
  expect(await accountWarning(app)).toContain("can't be stored");
  await app.page.close();
  const next = await tab(context);
  expect(await messagesKept(next)).toBe(0);
  expect(await accountWarning(next)).not.toContain("can't be stored");
});

test("the person is told once that drafts and messages not sent couldn't be opened", async ({ context }) => {
  await device(context);
  const before = await tab(context);
  await write(before, "unsent");
  // A byte of the record changes, so it doesn't open.
  await before.page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const asked = indexedDB.open("comvoip");
        asked.onsuccess = () => {
          const records = asked.result.transaction("kv", "readwrite").objectStore("kv");
          const read = records.get("drafts");
          read.onsuccess = () => {
            new Uint8Array(read.result.data)[0] ^= 1;
            records.put(read.result, "drafts").onsuccess = () => (asked.result.close(), resolve());
          };
        };
      }),
  );
  await before.page.close();
  // Not seen yet, so said again.
  const hidden = await tab(context);
  expect(await accountWarning(hidden)).toContain("couldn't be opened");
  await hidden.page.close();
  const seen = await tab(context);
  expect(await accountWarning(seen)).toContain("couldn't be opened");
  await ask(seen, { op: "warningSeen", warning: await accountWarning(seen) });
  await seen.page.close();
  expect(await accountWarning(await tab(context))).not.toContain("couldn't be opened");
});

test("an engine that breaks on a frame keeps what came in it from no other, and starts again", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await write(app, "refused");
  const before = await connections(app, HOME);
  // The connection's own engine, asked first, breaks.
  await says(app, HOME, { space: "", breaks: "taking" }, { space: "7", refuse: "refused" });
  expect(await rows(app)).toEqual([["refused", "not sent"]]);
  await expect.poll(() => connections(app, HOME)).toBe(before + 1);
  await write(app, "after");
  await says(app, HOME, { space: "7", refuse: "after" });
  expect(await rows(app)).toEqual([["refused", "not sent"], ["after", "not sent"]]);
});

test("a conversation whose engine breaks twice ends, says so, and loses nothing it kept", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await write(app, "kept");
  await write(app, "first", OTHER);
  // As what it gave is shown, with another's still to come.
  await says(app, HOME, { space: "7", breaks: "shown" }, { space: "8", refuse: "first" });
  expect(await rows(app, OTHER)).toEqual([["first", "not sent"]]);
  await expect.poll(() => sends(app).catch(() => null)).toEqual(["kept"]);
  expect(await notice(app, ROOM)).toBeNull();
  await write(app, "kept too");
  await write(app, "refused", OTHER);
  await says(app, HOME, { space: "7", breaks: "taking" }, { space: "8", refuse: "refused" });
  expect(await rows(app, OTHER)).toEqual([["first", "not sent"], ["refused", "not sent"]]);
  await expect.poll(() => said(app)).toContain("Reload the app.");
  // The others go on, and save over nothing of it.
  const before = await closed(app);
  await write(app, "after", OTHER);
  await says(app, HOME, { space: "8", refuse: "after" });
  expect(await rows(app, OTHER)).toEqual([["first", "not sent"], ["refused", "not sent"], ["after", "not sent"]]);
  expect(await closed(app)).toBe(before);
  await save(app);
  await app.page.close();
  const next = await tab(context);
  expect(await sends(next)).toEqual(["kept", "kept too"]);
  expect((await rows(next)).map(([text]) => text).sort()).toEqual(["kept", "kept too"]);
});

test("a community followed elsewhere starts again when its engine breaks, and goes on when the one signing in at home does", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await write(app, "to the community", HOME);
  await write(app, "to the room");
  await says(app, HUB, { space: "9", breaks: "taking" });
  await expect.poll(() => sends(app, HOME).catch(() => null)).toEqual(["to the community"]);
  expect(await sends(app)).toEqual(["to the room"]);
  expect(await notice(app, HOME)).toBeNull();
  const [home, hub] = [await connections(app, HOME), await connections(app, HUB)];
  await says(app, HOME, { space: "", breaks: "taking" }, { space: "7", refuse: "to the room" });
  expect(await rows(app)).toEqual([["to the room", "not sent"]]);
  await expect.poll(() => connections(app, HOME)).toBe(home + 1);
  expect([await sends(app, HOME), await connections(app, HUB)]).toEqual([["to the community"], hub]);
});
