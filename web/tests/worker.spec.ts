// What the app's worker does between its engines and its disk: the worker
// itself in a real browser, with the real disk, on a stand-in engine
// (tests/fake/engine.ts), with no server. Each page is a tab of its own.

import { test, expect, type BrowserContext, type Page, type Worker } from "@playwright/test";
import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import { snapshotOf, type Part } from "./fake/engine";
import { watchConsole } from "./console";
import { FIREFOX, saidIn } from "./engine";

watchConsole();

const path = (p: string) => fileURLToPath(new URL(p, import.meta.url));
let server: ViteDevServer;
let origin: string;
/// How many times in a row the worker's script, and the engine, won't load.
let cut = { script: 0, engine: 0 };

/// Put before the worker: every server is out of its reach, until a test
/// speaks for one.
const ALONE = `
globalThis.sockets = [];
globalThis.fetch = () => Promise.reject(new TypeError("offline"));
globalThis.WebSocket = class {
  static CONNECTING = 0;
  static OPEN = 1;
  readyState = 0;
  bufferedAmount = 0;
  constructor(url) { this.host = new URL(url).host; sockets.push(this); }
  send(frame) { (this.sent ??= []).push(new TextDecoder().decode(frame)); }
  close() { this.closed = true; }
};
/// The timers that go on, each with how often.
globalThis.intervals = [];
const { setInterval: every } = globalThis;
globalThis.setInterval = (act, ms, ...more) => (intervals.push([act, ms]), every(act, ms, ...more));
/// What the page was told to put away.
globalThis.told = [];
const { postMessage: tell } = globalThis;
globalThis.postMessage = (m, ...more) => (m?.type === "unnotify" && told.push(m.message), tell(m, ...more));
`;
/// Put after it: what a test asks of it and looks at.
const INSIDE = `
globalThis.inside = { goneThread, homeScreen, askTimes, afterKept, startDms, saved: () => saved, serve, sessionOf, conns, spaceConn, saver, communityCards, finishAccount, takeNewKeys, sweepDue, keptEdits, keepEdit, editKey, fileSecrets, signInWith, placeConversation, sealedLists, wipeTraces, spans: (room) => sessionOf(room).screen.spans, accountWarning, keepOpen, ended, owed, TAB, profiles, push, readProfile, storeProfile, kept: () => history, store: () => store, offer, tellFriends, enqueue, flushOutbox, doorFrom, doorsOfFriends, setFriend, enter, joinConversation, askHostState, askHost, forgetKept, lostIn, uploadsFor, openListed, startConversation, joinAt, networkOf, learnProfileKey, syncInbox, lockToRecovery, profileKeys: () => saved.profileKeys ?? {} };
/// Requests that wait, that the home was asked of a move, and an account a
/// link sent.
Object.assign(inside, { waits: (r) => (requests = r), requests: () => requests, moveAsked: () => (moveAsked = true), sent: (a) => (sentAgain = a) });
/// Whether a founding invite of this secret is shown, and what a link's relay
/// gives; and signing in with a recovery key.
Object.assign(inside, { invitesOf, saidForMove: () => saidForMove, signInRecovery, sureOfAccount, invitesShown: (secret) => namesRoot("https://own.example/invite#" + secret), relayed: (link) => relayGet((linking = link), 1) });
Object.assign(inside, { joiningOf });
/// Signed out where the device can sign in again, and storing failing, as
/// \`warn\` says; put back as they were with nothing.
const was = { vaultKey: null };
inside.warn = (w) => {
  if (w?.signedOut) was.vaultKey = saved.vaultKey;
  listWarning = w?.signedOut ? LIST_UNSAVED : null;
  keepWarning = w?.storing ? KEEP_FAILS : null;
  saved.vaultKey = w?.signedOut ? "a vault key" : was.vaultKey;
};`;

test.beforeAll(async () => {
  const asked = readdirSync(path("../src"))
    .filter((f) => f.endsWith(".ts"))
    .flatMap((f) => [...readFileSync(path(`../src/${f}`), "utf8").matchAll(/\{([^}]*)\} from "\.\/wasm\/moose_wasm\.js"/g)]);
  const names = new Set(asked.flatMap(([, list]) => list.split(",").flatMap((n) => n.trim() || [])));
  const made = readFileSync(path("./fake/engine.ts"), "utf8");
  const missing = [...names].filter((n) => !new RegExp(`export (const|class) ${n}\\b`).test(made));
  server = await createServer({
    root: path(".."),
    configFile: false,
    logLevel: "error",
    cacheDir: path("../node_modules/.vite-worker"),
    define: { "import.meta.env.VITE_MOOSE_COMMUNITY_COPIES": '"1"' },
    server: { host: "127.0.0.1", port: 0, hmr: false },
    plugins: [
      {
        name: "stand-in",
        enforce: "pre",
        resolveId(id) {
          if (id.endsWith("/moose_wasm.js")) return path("./fake/engine.ts");
          if (id.includes("moose_wasm_bg.wasm")) return "\0no-wasm";
        },
        load: (id) => (id === "\0no-wasm" ? "export default ''" : undefined),
        transform(code, id) {
          if (id.endsWith("/fake/engine.ts"))
            return code + missing.map((n) => `\nexport const ${n} = () => { throw new Error("${n}: not in the stand-in"); };`).join("");
          // One file that takes for ever.
          if (id.includes("/src/hidden.worker.ts")) return `addEventListener("message", ({ data }) => { while (data.file.name === "endless.jpg"); });${code}`;
          if (id.includes("/src/worker.ts")) {
            const made = id.endsWith("?keeps-none") ? code.replace(/const KEEP_HISTORY = [^;]+;/, "const KEEP_HISTORY = false;") : code;
            return `${ALONE}globalThis.engineCut = ${cut.engine};${made}${INSIDE}`;
          }
        },
        configureServer: (s) => {
          s.middlewares.use((request, response, next) => {
            if (!request.url!.startsWith("/src/worker.ts") || cut.script === 0) return next();
            cut.script -= 1;
            response.writeHead(503).end();
          });
          return () => s.middlewares.use((_, response) => response.setHeader("content-type", "text/html").end("<title>a tab</title>"));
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
/// in its home's community, which has moved to `HUB`; `more`, with that in
/// its account.
async function device(context: BrowserContext, followed = false, more: Record<string, unknown> = {}) {
  const page = await context.newPage();
  await page.goto(origin);
  await page.evaluate(
    async ([home, rooms, hub, store, engine, more]) => {
      const { Store } = await import(store);
      const { snapshotOf } = await import(engine);
      const account = {
        ...{ home, identity: JSON.stringify({ document: "" }), list: [], vaultKey: null, token: null },
        ...{ recovery: null, recoveryMadeAt: 0, friends: [], verified: [], keyNotices: [], conversations: [] },
        ...{ asked: {}, outbox: [], dmsToStart: [], dmsAtHome: true, profileKey: "AA" },
        servers: !hub ? {} : { [home]: { snapshot: snapshotOf("9"), intent: null, inviteLink: null, at: { host: hub, space: "9" } } },
        spaces: Object.fromEntries(rooms.map((r) => [r, { snapshot: snapshotOf(r.split("/")[1]), intent: null, invites: [] }])),
        ...more,
      };
      await (await Store.open()).save(account, []);
    },
    [HOME, [ROOM, OTHER], followed ? HUB : "", "/src/store.ts", "/tests/fake/engine.ts", more] as const,
  );
  await page.close();
}

/// The worker of the app opened in a tab of its own.
async function tab(context: BrowserContext, script = "/src/worker.ts"): Promise<{ page: Page; worker: Worker }> {
  const app = await loaded(context, script);
  await app.worker.evaluate(async () => {
    const { inside } = globalThis as any;
    await inside.serve({ op: "init" });
    // From here on what a server says is taken at once.
    await new Promise<void>((done) => inside.afterKept(done));
  });
  return app;
}
/// The same before the page has asked anything of it.
async function loaded(context: BrowserContext, script = "/src/worker.ts"): Promise<{ page: Page; worker: Worker }> {
  const page = await context.newPage();
  await page.goto(origin);
  const started = page.waitForEvent("worker");
  await page.evaluate(async (url) => {
    const cleaning = "/src/cleaning.ts";
    const { cleaners } = await import(cleaning);
    const worker = new Worker(url, { type: "module" });
    const clean = cleaners((id: string, answer: unknown) => worker.postMessage({ id: -1, request: { op: "cleanAnswer", id, answer } }), "not loaded");
    // As the page of a browser, which can't say how much of the disk is free,
    // unless a test says so.
    worker.addEventListener("message", ({ data }) => {
      if (data.type === "system" && data.call === "freeSpace") worker.postMessage({ id: -1, request: { op: "systemAnswer", id: data.id, answer: (globalThis as any).free === undefined ? { error: "none" } : { bytes: (globalThis as any).free } } });
      if (data.type === "clean") clean(data);
    });
  }, script);
  const worker = await started;
  await expect.poll(() => worker.evaluate(() => "inside" in globalThis)).toBe(true);
  // In Playwright's Firefox a promise a test begins in a quiet worker goes on
  // only with the worker's next task.
  if (FIREFOX) await worker.evaluate(() => void setInterval(() => {}, 50));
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
/// Has the disk under the tab be full, or have room again; `only` for bytes
/// as they are. A browser says so as it ends the write, not as it is asked for.
const fills = ({ worker }: Tab, full: boolean, only: "all" | "bytes" = "all") =>
  worker.evaluate(
    ([full, only]) => {
      const all = globalThis as any;
      const put = (all.put ??= IDBObjectStore.prototype.put);
      all.refused ??= 0;
      IDBObjectStore.prototype.put = !full
        ? put
        : function (this: IDBObjectStore, value: unknown, ...key: [IDBValidKey?]) {
            const asked = put.call(this, value, ...key);
            if (only === "bytes" && !(value instanceof Uint8Array)) return asked;
            all.refused += 1;
            const { transaction } = this;
            Object.defineProperty(transaction, "error", { configurable: true, value: new DOMException("The quota has been exceeded.", "QuotaExceededError") });
            asked.addEventListener("success", () => transaction.abort());
            return asked;
          };
    },
    [full, only] as const,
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

/// A message as the engine tells of it.
const message = (id: number, text: string, more: Record<string, unknown> = {}) => ({
  ...{ type: "message", channel: 1, id, ref: `r${id}`, hash: `h${id}`, sender: "bea", sentAt: id, serverTime: id, text, attachments: [] },
  ...{ replyTo: null, targetRef: null, emoji: [], previews: [], reaction: null, edit: null, thread: null, ...more },
});
/// The messages shown in `ROOM`.
const shows = ({ worker }: Tab): Promise<string[]> =>
  worker.evaluate((room) => ((globalThis as any).inside.sessionOf(room).screen.messages[1] ?? []).map((m: any) => m.text), ROOM);
/// The messages this device has of `ROOM` on its disk, also those that aren't
/// shown, once all it was told before is there.
const keeps = ({ worker }: Tab): Promise<string[]> =>
  worker.evaluate(async (where) => {
    const history = (globalThis as any).inside.kept();
    const over = history.over;
    // It reads what has come before it asks what is over.
    await history.count({ where, root: "" }, 1, 0);
    history.over = () => 0;
    const { messages } = await history.newest({ where, root: "root 7" }, 500);
    history.over = over;
    return messages.map((m: any) => m.text).sort();
  }, ROOM);
/// Makes showing `text` fail, and taking anything off the screen.
const fails = ({ worker }: Tab, text: string) =>
  worker.evaluate(
    ([room, bad]) => {
      const { messages } = (globalThis as any).inside.sessionOf(room).screen;
      const list = (messages[1] ??= []);
      list.splice = (at: number, none: number, m: { text: string }) => {
        if (m.text === bad) throw new TypeError(`can't show "${bad}"`);
        return Array.prototype.splice.call(list, at, none, m);
      };
      Object.defineProperty(messages, 1, {
        get: () => list,
        set() {
          throw new TypeError("can't take it off the screen");
        },
      });
    },
    [ROOM, text] as const,
  );

test("a message that can't be shown is kept, as is all that came with it, and a deletion takes its text away", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const logged: string[] = [];
  one.page.on("console", (m) => logged.push(m.text()));
  await says(one, HOME, { space: "7", events: [message(1, "to be deleted")] });
  await fails(one, "a secret");
  const edit = { targetRef: "r2", edit: { target: 2 } };
  await says(one, HOME, {
    space: "7",
    events: [message(2, "a secret"), message(3, "said after"), { type: "deleted", channel: 1, id: 1 }, message(4, "a better secret", edit), message(5, "last")],
  });
  expect(await shows(one)).toEqual(["to be deleted", "said after", "a better secret", "last"]);
  const told = logged.filter((line) => line.includes("couldn't be shown"));
  expect(told).toHaveLength(2);
  expect(told.join()).not.toContain("secret");
  expect(await keeps(one)).toEqual(["a better secret", "a secret", "last", "said after"]);
  // Nor does one on the disk that can't be shown hide the others there.
  await one.worker.evaluate(
    (where) => (globalThis as any).inside.kept().keep({ where, root: "root 7" }, { channel: 1, id: 1, serverTime: 1, text: "no files listed" }),
    ROOM,
  );
  expect(await keeps(one)).toContain("no files listed");
  await save(one);
  await one.page.close();
  const next = await tab(context);
  await expect.poll(() => shows(next)).toEqual(["a secret", "said after", "a better secret", "last"]);
});

test("a message its sender deletes leaves no words on the disk, also where it couldn't be written yet", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await one.worker.evaluate(() => {
    (globalThis as any).inside.kept().put = () => Promise.reject(new Error("the disk is full"));
  });
  const edit = { targetRef: "r1", edit: { target: 1 } };
  const deletion = { targetRef: "r1", deletion: { target: 1 } };
  await says(one, HOME, {
    space: "7",
    events: [message(1, "regretted"), message(2, "regretted, edited", edit), message(3, "", deletion), message(4, "said after")],
  });
  await save(one);
  await one.page.close();
  const next = await tab(context);
  expect(await keeps(next)).toEqual(["", "said after"]);
});

/// Seconds from now, by this machine's clock, which is the worker's too.
const ago = (seconds: number) => Math.floor(Date.now() / 1000) - seconds;
/// A message to stay a day, sent, stored and had `seconds` ago.
const day = (id: number, text: string, seconds: number, more: Record<string, unknown> = {}) =>
  message(id, text, { sentAt: ago(seconds), serverTime: ago(seconds), disappearsAfter: 86_400, ...more });
/// Has the disk hold `events`' messages as had when they were sent.
const kept = ({ worker }: Tab, events: ReturnType<typeof day>[], where = ROOM, root = "root 7") =>
  worker.evaluate(
    async ([where, root, all]) => {
      const history = (globalThis as any).inside.kept();
      for (const { type, ...m } of all as any[]) {
        for (const k of ["replyTo", "targetRef", "reaction", "edit", "thread"]) if (m[k] === null) delete m[k];
        history.keep({ where, root }, { ...m, received: m.sentAt });
      }
      await history.count({ where, root }, 1, 1);
    },
    [where, root, events] as const,
  );

/// Has `seconds` pass, and what is due then go.
const later = ({ worker }: Tab, seconds: number) =>
  worker.evaluate(async (ms) => {
    const now = Date.now;
    Date.now = () => now() + ms;
    await (globalThis as any).inside.sweepDue();
  }, seconds * 1000);

test("a message due while the app was closed isn't shown at the next start, and goes once the server's time is known", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await kept(one, [day(1, "over", 90_000), day(2, "not yet", 80_000), message(3, "stays")]);
  await one.page.close();
  // The server can't be reached: nothing is deleted by this device's clock.
  const two = await tab(context);
  await expect.poll(() => shows(two)).toEqual(["not yet", "stays"]);
  await two.worker.evaluate(() => (globalThis as any).inside.sweepDue());
  expect(await keeps(two)).toEqual(["not yet", "over", "stays"]);
  // Its clock is behind this device's: not over after all.
  await says(two, HOME, { space: "7", clock: { serverAhead: -10_000 } });
  await expect.poll(() => shows(two)).toEqual(["over", "not yet", "stays"]);
  expect(await keeps(two)).toEqual(["not yet", "over", "stays"]);
  await two.page.close();
  const three = await tab(context);
  await expect.poll(() => shows(three)).toEqual(["not yet", "stays"]);
  await says(three, HOME, { space: "7", clock: { serverAhead: 5 } });
  await expect.poll(() => keeps(three)).toEqual(["not yet", "stays"]);
  expect(await shows(three)).toEqual(["not yet", "stays"]);
});

test("a message on screen goes when it is due, with its edits and its notification, and its place stays for a reply", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, {
    space: "7",
    clock: { serverAhead: 0 },
    events: [
      day(1, "over", 86_390),
      day(2, "answered", 86_390),
      day(3, "over, edited", 80_000, { edit: { target: 1 }, targetRef: "r1" }),
      day(4, "an answer", 80_000, { replyTo: 2, targetRef: "r2" }),
    ],
  });
  expect(await shows(one)).toEqual(["over", "answered", "over, edited", "an answer"]);
  await later(one, 20);
  expect(await shows(one)).toEqual(["", "an answer"]);
  expect(await keeps(one)).toEqual(["", "an answer"]);
  expect(await told(one)).toEqual([1, 2, 3]);
});

/// The messages whose notifications and pictures were put away.
const told = ({ worker }: Tab): Promise<number[]> => worker.evaluate(() => [...new Set<number>((globalThis as any).told)].sort((a, b) => a - b));
/// Has `seconds` pass by the clock on the wall, and the timers look once.
const pass = ({ worker }: Tab, seconds: number, op: Record<string, unknown> | null = null) =>
  worker.evaluate(
    async ([ms, op]) => {
      const { inside, intervals } = globalThis as any;
      const now = Date.now;
      Date.now = () => now() + ms;
      if (op) await inside.serve(op);
      else for (const [act, every] of intervals) if (every <= 60_000) act();
    },
    [seconds * 1000, op] as const,
  );
const many = (from: number, to: number, make: (id: number) => ReturnType<typeof message>) => Array.from({ length: to - from + 1 }, (_, i) => make(from + i));

test("messages that stay are shown once all those after them have gone, with a server and without", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const events = [...many(1, 3, (id) => message(id, `stays ${id}`)), ...many(4, 63, (id) => day(id, "goes", 86_390))];
  await kept(one, events);
  await one.page.close();
  // The newest are read, and what stays isn't among them.
  const two = await tab(context);
  await says(two, HOME, { space: "7", clock: { serverAhead: 0 } });
  await expect.poll(() => shows(two)).toHaveLength(50);
  expect(await shows(two)).not.toContain("stays 3");
  await later(two, 20);
  await expect.poll(() => shows(two)).toEqual(["stays 1", "stays 2", "stays 3"]);
  await two.page.close();
  const three = await tab(context);
  // More of them that draw nothing, as reactions.
  await kept(three, [...events, ...many(64, 123, (id) => day(id, "", 86_390, { reaction: { target: 3, emoji: "x", remove: false }, targetRef: "r3" }))]);
  await three.page.close();
  // With no word from the server, they aren't deleted, and not in the way.
  const four = await tab(context);
  await expect.poll(() => shows(four)).toContain("goes");
  await four.worker.evaluate(() => (globalThis as any).inside.sweepDue());
  await later(four, 20);
  await expect.poll(() => shows(four)).toEqual(["stays 1", "stays 2", "stays 3"]);
  expect(await keeps(four)).toContain("goes");
  // Over already at the start.
  await kept(four, many(4, 123, (id) => day(id, "goes", 90_000)));
  await four.page.close();
  const five = await tab(context);
  await expect.poll(() => shows(five)).toEqual(["stays 1", "stays 2", "stays 3"]);
});

test("a place that a reply needs shows once it is known, without a server too", async ({ context }) => {
  test.skip(FIREFOX, "an import() from a test's own code in a worker crashes the page in Firefox; the app's worker has none");
  await device(context);
  const one = await tab(context);
  await kept(one, [
    day(1, "over", 90_000),
    message(2, "stays"),
    day(3, "over too", 90_000),
    message(4, "a reply", { replyTo: 3, targetRef: "r3" }),
    message(5, "another", { replyTo: 1, targetRef: "r1" }),
  ]);
  // Kept by 0.9.2, which notes nothing of what a reply names.
  await one.worker.evaluate(
    () =>
      new Promise<void>((done) => {
        const asked = indexedDB.open("moose-history");
        asked.onsuccess = () => {
          const tx = asked.result.transaction("meta", "readwrite");
          for (const kind of ["answers", "linked"]) tx.objectStore("meta").delete(IDBKeyRange.bound([kind], [kind, []]));
          tx.oncomplete = () => (asked.result.close(), done());
        };
      }),
  );
  await one.page.close();
  const two = await loaded(context);
  await two.worker.evaluate(async () => {
    const g = globalThis as any;
    const { History } = await import("/src/store.ts" as string);
    const { linkPart } = History.prototype;
    History.prototype.linkPart = async function (...of: unknown[]) {
      // As where they are too many for one part before the first read.
      return g.parts++ ? linkPart.apply(this, of) : of[2];
    };
    g.parts = 0;
    await g.inside.serve({ op: "init" });
  });
  await expect.poll(() => shows(two)).toEqual(["stays", "", "a reply", "another"]);
  // The page hears that one lies before them.
  await expect.poll(() => two.worker.evaluate((room) => (globalThis as any).inside.spans(room)[1]?.before, ROOM)).toBe(1);
});

test("what 0.9.2 kept without its time is asked for again, and goes in time", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(one, HOME, { space: "7", clock: { serverAhead: 0 }, events: [{ type: "ready", channel: 1 }] });
  // As 0.9.2 keeps them: neither their time nor when this device had them.
  await one.worker.evaluate(
    async ([where, all]) => {
      const { inside } = globalThis as any;
      for (const { type, disappearsAfter, ...m } of all as unknown as any[]) {
        for (const k of ["replyTo", "targetRef", "reaction", "edit", "thread"]) if (m[k] === null) delete m[k];
        inside.kept().keep({ where, root: "root 7" }, m);
      }
      await inside.kept().count({ where, root: "root 7" }, 1, 1);
    },
    [ROOM, [day(1, "timed", 86_398), day(2, "gone at the server", 90_000), day(3, "stays", 50)]] as const,
  );
  // One had since, with its time, shows that messages disappear here.
  await says(one, HOME, { space: "7", events: [day(4, "new", 10)] });
  await expect.poll(() => keeps(one)).toHaveLength(4);
  const asking = one.worker.evaluate(() => (globalThis as any).inside.askTimes());
  await expect.poll(() => one.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.asked, ROOM)).toEqual([[3, 2, 1]]);
  // The first is over by the time the answer comes.
  await one.page.waitForTimeout(2_500);
  await says(one, HOME, { space: "7", events: [day(1, "timed", 86_398), day(3, "stays", 50, { disappearsAfter: null }), { type: "historyRead", channel: 1, newest: 3 }] });
  await asking;
  await expect.poll(() => keeps(one)).toEqual(["gone at the server", "new", "stays"]);
  // Once is enough.
  await one.worker.evaluate(() => (globalThis as any).inside.askTimes());
  expect(await one.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.asked, ROOM)).toEqual([[3, 2, 1]]);
});

test("an answer that comes late still gives what 0.9.2 kept its time, and one that never comes is asked for at the next start", async ({ context }) => {
  await device(context);
  const start = async () => {
    const app = await tab(context);
    await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
    await says(app, HOME, { space: "7", clock: { serverAhead: 0 }, events: [{ type: "ready", channel: 1 }] });
    return app;
  };
  const asks = async (app: Tab) => {
    await app.worker.evaluate(() => (globalThis as any).inside.askTimes());
    return app.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.asked, ROOM);
  };
  const one = await start();
  await one.worker.evaluate(
    async ([where, all]) => {
      const { inside } = globalThis as any;
      for (const { type, disappearsAfter, ...m } of all as unknown as any[]) {
        for (const k of ["replyTo", "targetRef", "reaction", "edit", "thread"]) if (m[k] === null) delete m[k];
        inside.kept().keep({ where, root: "root 7" }, m);
      }
      await inside.kept().count({ where, root: "root 7" }, 1, 1);
    },
    [ROOM, [day(1, "old one", 50), day(2, "old two", 50), day(3, "old three", 50)]] as const,
  );
  await one.page.close();
  const two = await start();
  await says(two, HOME, { space: "7", events: [day(4, "new", 10)] });
  await expect.poll(() => shows(two)).toEqual(["old one", "old two", "old three", "new"]);
  await expect.poll(() => keeps(two)).toHaveLength(4);
  // Nobody answers in time.
  expect(await asks(two)).toEqual([[3, 2, 1]]);
  await says(two, HOME, { space: "7", events: [day(1, "old one", 86_500), { type: "historyRead", channel: 1, newest: 1 }] });
  await expect.poll(() => two.worker.evaluate(async (where) => (await (globalThis as any).inside.kept().some({ where, root: "root 7" }, 1, [1]))[0]?.disappearsAfter, ROOM)).toBe(86_400);
  expect(await shows(two)).toEqual(["old one", "old two", "old three", "new"]);
  await two.page.close();
  const three = await start();
  await expect.poll(() => shows(three)).toContain("old two");
  // Two is given again with the first page, before it is asked for.
  await says(three, HOME, { space: "7", events: [day(2, "old two", 50)] });
  const asking = asks(three);
  await expect.poll(() => three.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.asked.length, ROOM)).toBe(1);
  await says(three, HOME, { space: "7", events: [{ type: "historyRead", channel: 1, newest: null }] });
  expect(await asking).toEqual([[3]]);
  expect(await asks(three)).toEqual([[3]]);
});

test("a picture sent is shown and kept without being fetched, and goes with its message", async ({ context }) => {
  await device(context);
  /// Has the server at hand count what is fetched, and answer none of it.
  const counting = ({ worker }: Tab) =>
    worker.evaluate(() => {
      const g = globalThis as any;
      g.fetched = 0;
      // A test's own profile is given little room.
      navigator.storage.estimate = async () => ({ usage: 0, quota: 10e9 });
      g.fetch = (from: unknown) => ((g.fetched += String(from).includes("/media/") ? 1 : 0), Promise.reject(new TypeError("offline")));
      g.XMLHttpRequest = class {
        upload = {};
        status = 204;
        open() {}
        setRequestHeader() {}
        send(this: any) {
          setTimeout(() => this.onload());
        }
      };
    });
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await counting(one);
  const sent = await one.worker.evaluate(async (room) => {
    const { inside } = globalThis as any;
    const file = new File([new Uint8Array(100_000).fill(5)], "p.png", { type: "image/png" });
    const id = await inside.serve({ op: "attach", conversation: room, channel: 1, file, size: { width: 9, height: 9 } });
    await new Promise((done) => setTimeout(done, 300));
    await inside.serve({ op: "send", conversation: room, key: "k1", channel: 1, text: "with it", files: [id] });
    return inside.sessionOf(room).session.texts[0].ref;
  }, ROOM);
  const blob = "BwcHBwcHBwcHBwcHBwcHBw";
  const carried = { blob, readSecret: "s", key: "its key", name: "p.png", type: "image/png", size: 100_000, width: 9, height: 9 };
  await says(one, HOME, { space: "7", takes: "with it", events: [message(1, "with it", { sender: "me", ref: sent, hash: "h1", attachments: [carried] })] });
  await expect.poll(() => shows(one)).toEqual(["with it"]);
  const picture = ({ worker }: Tab) =>
    worker.evaluate(async (room) => {
      const g = globalThis as any;
      const made: Blob | string = await g.inside.serve({ op: "openFile", where: room, channel: 1, message: 1, index: 0 }).catch((e: Error) => e.message);
      const bytes = typeof made === "string" ? made : new Uint8Array(await made.arrayBuffer());
      return typeof bytes === "string" ? bytes : [bytes.length, bytes[0], bytes.at(-1), g.fetched];
    }, ROOM);
  /// How many pictures are on the disk.
  const files = ({ worker }: Tab) =>
    worker.evaluate(
      () =>
        new Promise<number>((done) => {
          const asked = indexedDB.open("moose-history");
          asked.onsuccess = () => {
            const count = asked.result.transaction("meta").objectStore("meta").count(IDBKeyRange.bound(["file"], ["file", []]));
            count.onsuccess = () => (asked.result.close(), done(count.result));
          };
        }),
    );
  expect(await picture(one)).toEqual([100_000, 5, 5, 0]);
  await expect.poll(() => files(one)).toBe(1);
  await one.page.close();
  const two = await tab(context);
  await counting(two);
  await expect.poll(() => shows(two)).toEqual(["with it"]);
  expect(await picture(two)).toEqual([100_000, 5, 5, 0]);
  await says(two, HOME, { space: "7", events: [message(2, "", { targetRef: sent, deletion: { target: 1 } }), message(3, "", { sender: "me", targetRef: sent, deletion: { target: 1 } })] });
  await expect.poll(() => files(two)).toBe(0);
});

test("a photo goes without its hidden data unless that is unticked, and one that can't be read waits for that", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const went = await one.worker.evaluate(async (room) => {
    const g = globalThis as any;
    const { inside } = g;
    const { session, screen } = inside.sessionOf(room);
    const bodies: number[] = [];
    g.XMLHttpRequest = class {
      upload = {};
      status = 204;
      open() {}
      setRequestHeader() {}
      send(this: any, body: Blob) {
        bodies.push(body.size);
        setTimeout(() => this.onload());
      }
    };
    const secret = [...new TextEncoder().encode("GPS 52.3702N")];
    const start = [0xff, 0xd8, 0xff, 0xfe, 0, 2 + secret.length, ...secret];
    // As short as a scan can be: this reads no picture, only its parts.
    const picture = [0xff, 0xda, 0, 3, 1, 9, 9, 9, 0xff, 0xd9];
    const attach = async (bytes: number[], name: string) => {
      const file = new File([new Uint8Array(bytes)], name, { type: "image/jpeg" });
      const id = await inside.serve({ op: "attach", conversation: room, channel: 1, file });
      await new Promise((done) => setTimeout(done, 300));
      return id;
    };
    const id = await attach([...start, ...picture], "p.jpg");
    await inside.serve({ op: "send", conversation: room, key: "k1", channel: 1, text: "clean", files: [id] });
    const files = () => screen.pending.map((p: any) => p.files.map((f: any) => [f.name, f.size]));
    const chips = () => inside.uploadsFor(room).map((u: any) => [u.name, u.hidden, u.clean, u.ready]);
    const sent = files();
    const bad = await attach(start, "bad.jpg");
    const good = await attach([...start, ...picture], "p.jpg");
    const ticked = chips();
    await inside.serve({ op: "cleanUploads", ids: [bad, good], clean: false });
    const early = await inside.serve({ op: "send", conversation: room, key: "k2", channel: 1, text: "", files: [bad, good] }).catch((e: Error) => e.message);
    await new Promise((done) => setTimeout(done, 300));
    const unticked = chips();
    await inside.serve({ op: "send", conversation: room, key: "k2", channel: 1, text: "", files: [bad, good] });
    return { asked: session.roomAsked, bodies, sent, ticked, early, unticked, after: files().at(-1), notice: screen.notice };
  }, ROOM);
  expect(went.asked).toEqual(went.bodies);
  // The bad one only once as it is.
  expect(went.bodies.length).toBe(4);
  // Two bytes for its start, and the picture; and no name of its own.
  expect(went.sent).toEqual([[["photo.jpg", 12]]]);
  expect(went.ticked).toEqual([["bad.jpg", "stuck", true, false], ["photo.jpg", "goes", true, true]]);
  expect(went.early).toBe("Wait for your files to finish uploading.");
  expect(went.unticked).toEqual([["bad.jpg", "goes", false, true], ["p.jpg", "goes", false, true]]);
  expect(went.after).toEqual([["bad.jpg", 18], ["p.jpg", 28]]);
  expect(went.notice).toBe(null);
});

test("a file lost on its way to the server stays in the message and is sent again, a few times", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await one.worker.evaluate(async (room) => {
    const g = globalThis as any;
    const later = g.setTimeout;
    // Five seconds pass in a moment.
    g.setTimeout = (run: any, ms: number, ...rest: unknown[]) => later(run, ms === 5_000 ? 50 : ms, ...rest);
    g.puts = 0;
    g.losing = 1;
    g.XMLHttpRequest = class {
      upload = {};
      status = 204;
      open() {}
      setRequestHeader() {}
      send(this: any) {
        g.puts++;
        later(() => (g.losing-- > 0 ? this.onerror() : this.onload()));
      }
    };
    g.attach = () => g.inside.serve({ op: "attach", conversation: room, channel: 1, file: new File(["words"], "a.txt", { type: "text/plain" }) });
    await g.attach();
  }, ROOM);
  const stands = () =>
    one.worker.evaluate((room) => {
      const g = globalThis as any;
      return { puts: g.puts, files: g.inside.uploadsFor(room).map((u: any) => u.ready), notice: g.inside.sessionOf(room).screen.notice };
    }, ROOM);
  await expect.poll(stands).toEqual({ puts: 2, files: [true], notice: null });
  await one.worker.evaluate(() => {
    const g = globalThis as any;
    Object.assign(g, { puts: 0, losing: 100 });
    return g.attach();
  });
  await expect.poll(stands).toEqual({
    puts: 5,
    files: [true],
    notice: "a.txt: Can't reach the server. Check your connection and attach the file again.",
  });
});

test("a file waits for a server that starts again, and is sent again where its connection died without a word", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await one.worker.evaluate(async (room) => {
    const g = globalThis as any;
    const later = g.setTimeout;
    // Five seconds pass in a moment, and two minutes soon after.
    g.setTimeout = (run: any, ms: number, ...rest: unknown[]) => later(run, ms === 5_000 ? 50 : ms === 120_000 ? 200 : ms, ...rest);
    g.puts = 0;
    g.XMLHttpRequest = class {
      upload = {};
      status = 204;
      responseText = "";
      open() {}
      setRequestHeader() {}
      abort(this: any) {
        this.onabort();
        this.onloadend();
      }
      send(this: any) {
        g.puts++;
        if (g.puts === 2) return;
        if (g.puts === 1) this.status = 502;
        later(() => (this.onload(), this.onloadend()));
      }
    };
    await g.inside.serve({ op: "attach", conversation: room, channel: 1, file: new File(["words"], "a.txt", { type: "text/plain" }) });
  }, ROOM);
  await expect
    .poll(() =>
      one.worker.evaluate((room) => {
        const g = globalThis as any;
        return { puts: g.puts, files: g.inside.uploadsFor(room).map((u: any) => u.ready), notice: g.inside.sessionOf(room).screen.notice };
      }, ROOM),
    )
    .toEqual({ puts: 3, files: [true], notice: null });
});

test("the recovery key used to get back in isn't kept once the account has new keys", async ({ context }) => {
  await device(context, false, { cameBack: { recovery: "the old key", identity: "" } });
  const app = await tab(context);
  const kept = () => app.worker.evaluate(() => (globalThis as any).inside.saved().cameBack ?? null);
  expect(await kept()).not.toBeNull();
  await app.worker.evaluate(() => (globalThis as any).inside.takeNewKeys({ identity: JSON.stringify({ document: btoa("new keys") }), vaultKey: null }));
  expect(await kept()).toBeNull();
});

for (const [code, again] of [["NOT_AUTHENTICATED", true], ["BAD_SIGNATURE", false]] as const) test(`a request that went as another tab renewed the sign-in goes ${again ? "again with the new one" : "once where its proof was refused"}`, async ({ context }) => {
  await device(context, false, { token: "the old", vaultKey: null });
  const app = await tab(context);
  const answer = await app.worker.evaluate(async (code) => {
    const g = globalThis as any;
    const went: string[] = [];
    g.fetch = async (path: string, how: any) => {
      if (path !== "/v1/push/key") throw new TypeError("offline");
      const by = how.headers.authorization;
      went.push(by);
      if (by !== "Bearer the old") return Response.json({ key: "a key" });
      new BroadcastChannel("moose-sign-in").postMessage({ was: "the old", kept: { token: "the new", at: Date.now(), renewed: Date.now() } });
      while (g.inside.saved().token === "the old") await new Promise((done) => setTimeout(done, 20));
      return Response.json({ code, message: "Refused." }, { status: 401 });
    };
    const key = await g.inside.serve({ op: "pushKey" }).catch((e: Error) => e.message);
    return { key, went };
  }, code);
  if (again) expect(answer).toEqual({ key: "a key", went: ["Bearer the old", "Bearer the new"] });
  else expect(answer.went).toEqual(["Bearer the old"]);
});

test("what a person chose shows, and is answered, only once it is kept", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const orders = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    g.marks = true;
    const next = "A".repeat(43);
    g.inside.saved().keyNotices = [{ old: "an old key", next, name: "Bea", at: Date.now(), seen: false }];
    g.inside.push();
    await new Promise((done) => setTimeout(done, 200));
    let seen: string[] = [];
    const at = g.inside.store();
    const save = at.save.bind(at);
    at.save = async (...all: unknown[]) => {
      await new Promise((done) => setTimeout(done, 300));
      await save(...all);
      seen.push("kept");
    };
    const tell = g.postMessage.bind(g);
    g.postMessage = (said: any) => {
      if (said.id === 9_999) seen.push("answered");
      else if (said.type === "screen" || said.type === "changes") seen.push("shown");
      tell(said);
    };
    const orders: Record<string, string[]> = {};
    for (const request of [
      { op: "keyChangeSeen", identity: "00".repeat(32) },
      { op: "block", identity: "ab".repeat(32), name: "Mal" },
      { op: "unblock", identity: "ab".repeat(32) },
    ]) {
      seen = [];
      await g.onmessage({ data: { id: 9_999, request } });
      orders[request.op] = seen;
      await new Promise((done) => setTimeout(done, 500));
    }
    return orders;
  });
  for (const [op, order] of Object.entries(orders)) {
    expect(order[0], op).toBe("kept");
    expect(order, op).toContain("shown");
    expect(order, op).toContain("answered");
  }
});

test("a write that hangs holds up what is asked only once", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const took = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    g.inside.saved().keyNotices = [{ old: "an old key", next: "A".repeat(43), name: "Bea", at: Date.now(), seen: false }];
    g.inside.store().save = () => new Promise(() => {});
    const asks = async (request: object) => {
      const from = performance.now();
      await g.onmessage({ data: { id: 9_999, request } });
      return performance.now() - from;
    };
    return [await asks({ op: "keyChangeSeen", identity: "00".repeat(32) }), await asks({ op: "canTellHome" }), await asks({ op: "canTellHome" })];
  });
  expect(took[0]).toBeGreaterThan(1_900);
  expect(took[1]! + took[2]!).toBeLessThan(1_500);
});

/// Files chosen in `ROOM`, and what the engine is told of those sent.
async function choosing(one: Tab) {
  await one.worker.evaluate((room) => {
    const g = globalThis as any;
    const { inside } = g;
    g.XMLHttpRequest = class {
      upload = {};
      status = 204;
      open() {}
      setRequestHeader() {}
      send(this: any) {
        setTimeout(() => this.onload());
      }
    };
    g.carried = [];
    const { session } = inside.sessionOf(room);
    const send = session.send_content;
    session.send_content = (channel: number, json: string) => {
      g.carried.push(JSON.parse(json).attachments.map((a: any) => [a.name, a.size]));
      return send(channel, json);
    };
    g.attach = async (bytes: number[], name: string, type: string) => {
      const id = await inside.serve({ op: "attach", conversation: room, channel: 1, file: new File([new Uint8Array(bytes)], name, { type }) });
      await new Promise((done) => setTimeout(done, 300));
      return id;
    };
    g.chips = () => inside.uploadsFor(room).map((u: any) => [u.name, u.hidden, u.clean, u.asIs ?? false, u.ready]);
  }, ROOM);
}

test("a photo that can't be cleaned goes as it is, and the one beside it without its place", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await choosing(one);
  const went = await one.worker.evaluate(async (room) => {
    const g = globalThis as any;
    const { serve } = g.inside;
    const secret = [...new TextEncoder().encode("GPS 52.3702N")];
    const start = [0xff, 0xd8, 0xff, 0xfe, 0, 2 + secret.length, ...secret];
    const bad = await g.attach(start, "bad.jpg", "image/jpeg");
    const good = await g.attach([...start, 0xff, 0xda, 0, 3, 1, 9, 9, 9, 0xff, 0xd9], "p.jpg", "image/jpeg");
    const before = g.chips();
    await serve({ op: "uploadAsIs", id: bad });
    // What is chosen for all of them doesn't touch it.
    for (const clean of [false, true]) await serve({ op: "cleanUploads", ids: [bad, good], clean });
    await new Promise((done) => setTimeout(done, 300));
    const after = g.chips();
    await serve({ op: "send", conversation: room, key: "k1", channel: 1, text: "", files: [bad, good] });
    return { before, after, carried: g.carried };
  }, ROOM);
  expect(went).toEqual({
    before: [["bad.jpg", "stuck", true, false, false], ["photo.jpg", "goes", true, false, true]],
    after: [["bad.jpg", "goes", false, true, true], ["photo.jpg", "goes", true, false, true]],
    carried: [[["bad.jpg", 18], ["photo.jpg", 12]]],
  });
});

test("messages and other files go on while one file is cleaned without an end, which then counts as one that can't be", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await choosing(one);
  await one.worker.evaluate(() => {
    const g = globalThis as any;
    const { setInterval } = g;
    // Each second that a file may take passes once the test says so.
    g.seconds = [];
    g.setInterval = (act: () => void, ms: number, ...rest: unknown[]) => (ms === 1_000 ? g.seconds.push(act) : setInterval(act, ms, ...rest));
    const photo = [0xff, 0xd8, 0xff, 0xfe, 0, 4, 71, 80, 0xff, 0xda, 0, 3, 1, 9, 9, 9, 0xff, 0xd9];
    g.choose = (name: string) => g.attach(photo, name, "image/jpeg");
  });
  const choose = (name: string): Promise<string> => one.worker.evaluate((n) => (globalThis as any).choose(n), name);
  const chips = () => one.worker.evaluate(() => (globalThis as any).chips());
  const cleaners = () => one.page.workers().filter((w) => w.url().includes("hidden.worker")).length;
  const pass = (seconds: number) => one.worker.evaluate((n) => { for (let i = 0; i < n; i++) (globalThis as any).seconds[0](); }, seconds);
  const endless = await choose("endless.jpg");
  await choose("p.jpg");
  expect(await chips()).toEqual([["photo.jpg", "goes", true, false, false], ["photo-2.jpg", "goes", true, false, true]]);
  await write(one, "said meanwhile");
  expect(await sends(one)).toEqual(["said meanwhile"]);
  await says(one, HOME, { space: "7", events: [message(1, "heard meanwhile")] });
  expect(await shows(one)).toContain("heard meanwhile");
  await pass(30);
  expect((await chips())[0]).toEqual(["photo.jpg", "goes", true, false, false]);
  expect(cleaners()).toBe(1);
  await pass(1);
  await expect.poll(chips).toEqual([["endless.jpg", "stuck", true, false, false], ["photo-2.jpg", "goes", true, false, true]]);
  await expect.poll(cleaners).toBe(0);
  // Only at the person's word, as it is.
  await ask(one, { op: "uploadAsIs", id: endless });
  await expect.poll(async () => (await chips())[0]).toEqual(["endless.jpg", "goes", false, true, true]);
  // One taken out of the message while it is cleaned is cleaned no longer.
  const again = await choose("endless.jpg");
  expect(cleaners()).toBe(1);
  await ask(one, { op: "unattach", id: again });
  await expect.poll(cleaners).toBe(0);
});

test("a file sent again goes by the name it went by first", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await choosing(one);
  await one.worker.evaluate(async (room) => {
    const g = globalThis as any;
    const id = await g.attach([1, 2, 3], "2026-12-25 Main St.avi", "video/x-msvideo");
    await g.inside.serve({ op: "send", conversation: room, key: "k1", channel: 1, text: "with it", files: [id] });
  }, ROOM);
  await says(one, HOME, { space: "7", refuse: "with it" });
  await expect.poll(() => rows(one)).toEqual([["with it", "not sent"]]);
  await ask(one, { op: "sendAgain", key: "k1" });
  expect(await one.worker.evaluate(() => (globalThis as any).carried)).toEqual([[["video.avi", 3]], [["video.avi", 3]]]);
});

test("a file larger than the server takes is refused before it is looked into", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await choosing(one);
  const attach = (size: number) =>
    one.worker.evaluate(
      async ([room, size]) => {
        const { serve } = (globalThis as any).inside;
        const file = new File([new Uint8Array(size)], "film.mp4", { type: "video/mp4" });
        let read = 0;
        const { arrayBuffer } = file;
        file.arrayBuffer = () => (read++, arrayBuffer.apply(file));
        const how = await serve({ op: "attach", conversation: room, channel: 1, file }).then(() => "taken", (e: Error) => e.message);
        await new Promise((done) => setTimeout(done, 300));
        return [how, read > 0];
      },
      [ROOM, size] as const,
    );
  // One that hasn't said what it takes, as before 0.16.
  expect((await attach(2_000_001))[0]).toBe("taken");
  await says(one, HOME, { space: "7", maxFile: 2_000_000 });
  expect(await attach(2_000_001)).toEqual(["film.mp4 is too large. Files can be up to 2 MB here.", false]);
  expect((await attach(2_000_000))[0]).toBe("taken");
});

test("files too large are named together, and one that is small enough without its hidden data goes", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await choosing(one);
  await says(one, HOME, { space: "7", maxFile: 100_000 });
  const went = await one.worker.evaluate(async (room) => {
    const g = globalThis as any;
    const { serve, sessionOf } = g.inside;
    const note = [0xff, 0xfe, 0xff, 0xff, ...new Array(65_533).fill(65)];
    const jpeg = (notes: number, drawn: number) => [0xff, 0xd8, ...new Array(notes).fill(note).flat(), 0xff, 0xda, 0, 3, 1, ...new Array(drawn).fill(9), 0xff, 0xd9];
    const attach = (bytes: number[], name: string, batch: string, clean = true) =>
      serve({ op: "attach", conversation: room, channel: 1, file: new File([new Uint8Array(bytes)], name, { type: name.endsWith("jpg") ? "image/jpeg" : "" }), clean, batch }).then(() => "taken", (e: Error) => e.message);
    const zeros = new Array(200_000).fill(0);
    const refused = [];
    for (const name of ["a.bin", "b.bin", "c.bin"]) refused.push(await attach(zeros, name, "1"));
    refused.push(await attach(zeros, "d.bin", "2"), await attach(jpeg(3, 50), "e.jpg", "3", false));
    const taken = [await attach(jpeg(3, 50), "small.jpg", "4"), await attach(jpeg(3, 6_000_000), "f.jpg", "5"), await attach(jpeg(3, 150_000), "g.jpg", "5")];
    await new Promise((done) => setTimeout(done, 800));
    return { refused, taken, chips: g.chips(), notice: sessionOf(room).screen.notice };
  }, ROOM);
  const most = "Files can be up to 0 MB here.";
  expect(went).toEqual({
    refused: [`a.bin is too large. ${most}`, `a.bin and b.bin are too large. ${most}`, `a.bin, b.bin and c.bin are too large. ${most}`, `d.bin is too large. ${most}`, `e.jpg is too large. ${most}`],
    taken: ["taken", "taken", "taken"],
    chips: [["photo.jpg", "goes", true, false, true]],
    notice: `f.jpg and g.jpg are too large. ${most}`,
  });
});

test("only a song keeps the name of its file", async ({ context }) => {
  await device(context, false, {});
  const one = await tab(context);
  await choosing(one);
  const names = await one.worker.evaluate(async () => {
    const g = globalThis as any;
    const note = (name: string, said: string) => [...new TextEncoder().encode(name), 0, 0, 0, said.length + 1, 0, 0, 0, ...new TextEncoder().encode(said)];
    const notes = [...note("TIT2", "Adagio"), ...note("TPE1", "Anna")];
    const frame = [0xff, 0xfb, 0x90, 0, ...new Array(413).fill(7)];
    const sound = [...frame, ...frame, ...frame];
    const song = [0x49, 0x44, 0x33, 3, 0, 0, 0, 0, 0, notes.length, ...notes, ...sound];
    await g.attach(sound, "Interview Jane Doe, Kyiv, Main Street 12.mp3", "audio/mpeg");
    await g.attach(song, "07 Adagio.mp3", "audio/mpeg");
    g.inside.saved().strict = [{ choice: "stripMusic", addedAt: 1 }];
    await g.attach(song, "08 Adagio.mp3", "audio/mpeg");
    return g.chips().map((c: any) => c[0]);
  });
  expect(names).toEqual(["recording.mp3", "07 Adagio.mp3", "recording-2.mp3"]);
});

test("a timer that waits is dropped once that isn't chosen any more, and a note of a call has it while it waits", async ({ context }) => {
  const app = await amongFriends(context, { friends: [friendOf(1, "Ann")], strict: [{ choice: "vanishing", addedAt: 2 }] });
  const place = `${HOME}/20`;
  await app.worker.evaluate(
    ([ann, home]) => {
      const g = globalThis as any;
      const { joinConversation, saved } = g.inside;
      const from = saved().friends.find((f: any) => f.identity === ann);
      joinConversation(from, { host: home, space: "20", root: "AA", inviteCode: "AA", kind: "direct", name: "" }, 2000);
      g.fetch = () => Promise.reject(new TypeError("offline"));
    },
    [key(1), HOME] as const,
  );
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await expect.poll(() => app.worker.evaluate((at) => !!(globalThis as any).inside.sessionOf(at), place)).toBe(true);
  await says(app, HOME, { space: "20", hubClears: true, community: { mayChangeTimer: false }, events: [{ type: "signedIn", member: true }] });
  const after = await app.worker.evaluate(async (at) => {
    const g = globalThis as any;
    const { serve, saved, sessionOf } = g.inside;
    g.acts = [];
    sessionOf(at).session.act = (action: string) => void g.acts.push(action);
    await serve({ op: "callNote", where: at, channel: 1, note: "missed" });
    saved().strict = [{ choice: "vanishing", addedAt: 2, removedAt: 3 }];
    await serve({ op: "send", key: "k", conversation: at, channel: 1, text: "stays" });
    return sessionOf(at).session.texts.map((t: any) => [t.text, t.disappearsAfter ?? 0]);
  }, place);
  expect(after).toEqual([["Missed call", 30 * 86_400], ["stays", 0]]);
  await says(app, HOME, { space: "20", community: { mayChangeTimer: true } });
  await says(app, HOME, { space: "20", events: [{ type: "changed" }] });
  expect(await app.worker.evaluate((at) => [(globalThis as any).acts, (globalThis as any).inside.saved().spaces[at].timer ?? 0], place)).toEqual([[], 0]);
});

test("one's own message keeps its time once a clock that was behind is put right", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const [now, behind] = [ago(0), 10 * 86_400];
  await one.worker.evaluate((ms) => {
    const { now } = Date;
    Object.assign(globalThis, { was: now });
    Date.now = () => now() - ms;
  }, behind * 1000);
  const mine = message(1, "mine", { sender: "me", sentAt: now - behind, serverTime: now, disappearsAfter: 86_400 });
  await says(one, HOME, { space: "7", clock: { serverAhead: behind }, events: [mine] });
  await one.worker.evaluate(() => (Date.now = (globalThis as any).was));
  await says(one, HOME, { space: "7", clock: { serverAhead: 0 } });
  await later(one, 80_000);
  expect(await shows(one)).toEqual(["mine"]);
  await later(one, 10_000);
  expect(await shows(one)).toEqual([]);
  expect(await keeps(one)).toEqual([]);
});

test("where this device's clock is behind, what is over isn't shown nor deleted, the person is told, and it goes once the clock is right", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const file = { blob: "b", readSecret: "s", key: "k", name: "f", size: 1, type: "text/plain", paddedSize: 0 };
  const behind = 3 * 86_400;
  await one.worker.evaluate((ms) => {
    const { now } = Date;
    Object.assign(globalThis, { was: now });
    Date.now = () => now() - ms;
  }, behind * 1000);
  // Nothing else that stands with the account.
  await one.worker.evaluate(() => (globalThis as any).inside.warn());
  // Of a right clock's time.
  await says(one, HOME, {
    space: "7",
    clock: { serverAhead: behind, newestSent: 0 },
    events: [day(1, "over", 90_000, { sender: "me", attachments: [file] }), day(2, "a root", 90_000, { sender: "me" }), message(3, "a reply", { thread: { id: 2, hash: "h2" } }), day(4, "not yet", 100), message(5, "stays"), message(7, "a root, edited", { edit: { target: 2 }, targetRef: "r2", sender: "other", disappearsAfter: 86_400 })],
  });
  const wait = (words: string | null) =>
    one.worker.evaluate(
      ([room, words]) => {
        const { keptEdits, keepEdit, editKey } = (globalThis as any).inside;
        return [1, 2].map((id) => {
          const key = editKey(room, 1, id);
          if (words) keepEdit(key, { text: words, ref: `r${id}`, why: "Too late." });
          return keptEdits.get(key)?.text ?? null;
        });
      },
      [ROOM, words] as const,
    );
  await wait("better words");
  // The server's word alone isn't enough.
  await one.worker.evaluate(() => (globalThis as any).inside.sweepDue());
  expect(await shows(one)).toEqual(["over", "a root", "a reply", "not yet", "stays"]);
  expect(await accountWarning(one)).toBe("");
  await says(one, HOME, { space: "7", clock: { newestSent: ago(30) } });
  await one.worker.evaluate(() => (globalThis as any).inside.sweepDue());
  await expect.poll(() => shows(one)).toEqual(["", "a reply", "not yet", "stays"]);
  expect(await keeps(one)).toEqual(["a reply", "a root", "not yet", "over", "stays"]);
  expect(await told(one)).toEqual([1, 2]);
  expect(await wait(null)).toEqual(["better words", "better words"]);
  expect(await accountWarning(one)).toBe(
    "This device's clock is at least 2 days behind: set the right time in its settings, so that messages that have disappeared are deleted from it too.",
  );
  // One that comes now isn't shown either, and is kept.
  await says(one, HOME, { space: "7", events: [day(6, "came late", 90_000)] });
  expect(await shows(one)).not.toContain("came late");
  expect(await keeps(one)).toContain("came late");
  const search = () =>
    one.worker.evaluate(
      async (where) => (await (globalThis as any).inside.kept().search([{ where, root: "root 7", channels: [1] }], "over", 9, () => true)).hits.length,
      ROOM,
    );
  expect(await search()).toBe(0);
  // Put right, which is noticed by itself.
  await one.worker.evaluate(() => (Date.now = (globalThis as any).was));
  await says(one, HOME, { space: "7", clock: { serverAhead: 0 } });
  await expect.poll(() => keeps(one)).toEqual(["", "a reply", "not yet", "stays"]);
  await expect.poll(() => accountWarning(one)).toBe("");
  expect(await shows(one)).toEqual(["", "a reply", "not yet", "stays"]);
  expect(await wait(null)).toEqual([null, null]);
});

test("a message that is over isn't shown again by a read begun before, where this device's clock is behind", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const behind = 3 * 86_400;
  await one.worker.evaluate((ms) => {
    const { now } = Date;
    Date.now = () => now() - ms;
  }, behind * 1000);
  await says(one, HOME, { space: "7", clock: { serverAhead: behind, newestSent: 0 }, events: [day(1, "over", 90_000), message(2, "stays")] });
  await expect.poll(() => keeps(one)).toEqual(["over", "stays"]);
  // Read while nothing said that it is over, and slow to come.
  await one.worker.evaluate((room) => {
    const g = globalThis as any;
    const history = g.inside.kept();
    const { later } = history;
    history.later = async (...args: unknown[]) => {
      history.later = later;
      const page = await later.apply(history, args);
      await new Promise((done) => (g.goOn = done));
      g.read = page.messages.length;
      return page;
    };
    history.linked({ where: room, root: "root 7" }, 1);
  }, ROOM);
  await expect.poll(() => one.worker.evaluate(() => !!(globalThis as any).goOn)).toBe(true);
  await says(one, HOME, { space: "7", clock: { newestSent: ago(30) } });
  await one.worker.evaluate(() => void (globalThis as any).inside.sweepDue());
  await expect.poll(() => shows(one)).toEqual(["stays"]);
  await one.worker.evaluate(() => (globalThis as any).goOn());
  await expect.poll(() => one.worker.evaluate(() => (globalThis as any).read)).toBe(2);
  await one.page.waitForTimeout(500);
  expect(await shows(one)).toEqual(["stays"]);
});

test("messages kept from view by a clock that was ahead come back whole once the server says its time", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await kept(one, [...many(1, 80, (id) => message(id, `stays ${id}`)), ...many(81, 200, (id) => day(id, `timed ${id}`, 80_000)), day(201, "a root", 80_000), message(202, "a reply", { thread: { id: 201, hash: "h201" } }), message(203, "last")]);
  await one.page.close();
  const two = await tab(context);
  await expect.poll(async () => (await shows(two)).length).toBe(50);
  const texts = async (all = false) => (await shows(two)).filter((t) => all || !t.startsWith("stays"));
  await ask(two, { op: "earlier", channel: 1, around: { from: 200, to: 203 } });
  expect(await texts()).toHaveLength(123);
  // A day later by this clock, which nothing else says.
  await later(two, 86_400);
  await expect.poll(() => texts()).toEqual(["", "a reply", "last"]);
  expect((await texts(true)).filter((t) => t.startsWith("stays"))).toHaveLength(80);
  await says(two, HOME, { space: "7", clock: { serverAhead: -86_400 } });
  await expect.poll(() => texts()).toHaveLength(123);
  expect(await texts()).toEqual([...many(81, 200, (id) => message(id, `timed ${id}`)).map((m) => m.text), "a root", "a reply", "last"]);
});

test("one that came while a clock that was ahead kept it from view is shown once the server says its time", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "7", events: [message(1, "first")] });
  await later(one, 86_400);
  // Between two looks at what is due, and the only one there is.
  await one.worker.evaluate(([home, room]) => ((globalThis as any).inside.conns.get(home).spaces.get(room).hidden = 0), [HOME, ROOM] as const);
  await says(one, HOME, { space: "7", events: [day(2, "timed", 80_000)] });
  expect(await shows(one)).toEqual(["first"]);
  await says(one, HOME, { space: "7", clock: { serverAhead: -86_400 } });
  await expect.poll(() => shows(one)).toEqual(["first", "timed"]);
});

test("messages go by the clock on the wall, also after a sleep, and before the page is looked at again", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "7", clock: { serverAhead: 0 }, events: [day(1, "over in an hour", 82_900), day(2, "over later", 72_000), message(3, "stays")] });
  await expect.poll(() => shows(one)).toHaveLength(3);
  await one.worker.evaluate(() => (globalThis as any).inside.sweepDue());
  await pass(one, 3_000);
  await new Promise((done) => setTimeout(done, 200));
  expect(await shows(one)).toHaveLength(3);
  await pass(one, 700);
  await expect.poll(() => shows(one)).toEqual(["over later", "stays"]);
  // The timers slept too; the page is looked at.
  await pass(one, 14_400, { op: "viewing", place: ROOM, channel: 1, visible: true });
  await expect.poll(() => shows(one)).toEqual(["stays"]);
});

test("a message that goes takes its file's secrets and the words of an edit that waits, also off the screen, and one deleted goes too", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const file = { blob: "b", readSecret: "s", key: "k", name: "f", size: 1, type: "text/plain", paddedSize: 0 };
  await kept(one, [day(1, "not on screen", 86_390, { sender: "me" }), ...many(2, 60, (id) => message(id, `stays ${id}`))]);
  await one.page.close();
  const two = await tab(context);
  await says(two, HOME, { space: "7", clock: { serverAhead: 0 }, events: [day(61, "with a file", 86_390, { attachments: [file], sender: "me" }), day(62, "taken back", 86_390)] });
  await says(two, HOME, { space: "7", events: [message(63, "", { targetRef: "r62", deletion: { target: 62 } })] });
  const waits = () =>
    two.worker.evaluate((room) => {
      const { inside } = globalThis as any;
      return [!!inside.fileSecrets.get(room, 1, 61, 0), ...[1, 61].map((id) => inside.keptEdits.has(inside.editKey(room, 1, id)))];
    }, ROOM);
  await two.worker.evaluate((room) => {
    const { keepEdit, editKey } = (globalThis as any).inside;
    for (const id of [1, 61]) keepEdit(editKey(room, 1, id), { text: "better", ref: `r${id}`, why: "Too late." });
  }, ROOM);
  expect(await waits()).toEqual([true, true, true]);
  expect(await shows(two)).toContain("");
  expect(await shows(two)).not.toContain("not on screen");
  await later(two, 20);
  expect(await waits()).toEqual([false, false, false]);
  expect(await told(two)).toEqual([1, 61, 62]);
  expect(await shows(two)).not.toContain("");
  const left = await two.worker.evaluate((where) => (globalThis as any).inside.kept().count({ where, root: "root 7" }, 1, Infinity), ROOM);
  expect(left).toBe(59);
});

test("what lies before the messages shown is counted anew once some of it went", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await kept(one, [...many(1, 20, (id) => message(id, `stays ${id}`)), ...many(21, 30, (id) => day(id, "goes", 86_390)), ...many(31, 90, (id) => message(id, `stays ${id}`))]);
  await one.page.close();
  const two = await tab(context);
  await says(two, HOME, { space: "7", clock: { serverAhead: 0 } });
  await expect.poll(() => shows(two)).toHaveLength(50);
  await ask(two, { op: "viewing", place: ROOM, channel: 1, visible: true });
  const before = () => two.worker.evaluate((room) => (globalThis as any).inside.spans(room)[1]?.before, ROOM);
  await expect.poll(before).toBe(40);
  await later(two, 20);
  await expect.poll(before).toBe(30);
});

test("a pinned message that is over isn't shown among the pins", async ({ context }) => {
  const times = { addedAt: 1, sealedRecovery: "" };
  await device(context, true, {
    list: [{ server: HOME, root: "root", ...times }],
    members: [{ root: "root", seed: "", recovery: "", ...times }],
  });
  const one = await tab(context);
  await expect.poll(() => connections(one, HUB)).toBe(1);
  await kept(one, [day(1, "over", 90_000), message(2, "pinned"), day(3, "a root", 90_000), ...many(4, 60, (id) => message(id, "more", { thread: { id: 3, hash: "h3" } }))], HOME, "root 9");
  await says(one, HUB, { space: "9", clock: { serverAhead: 0 }, events: [{ type: "pins", channel: 1, pins: [1, 2, 3].map((id) => ({ id, hash: `h${id}` })) }] });
  const pinned = () =>
    one.worker.evaluate((home) => ((globalThis as any).inside.conns.get(home).screen.loaded[1] ?? []).map((m: any) => m.text), HOME);
  await expect.poll(pinned).toEqual(["pinned"]);
});

test("a thread's place stays where its replies came while the app was closed, as its server counts them", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "7", clock: { serverAhead: 0 }, events: [day(1, "a root", 80_000), day(2, "alone", 80_000)] });
  await save(one);
  await one.page.close();
  const two = await tab(context);
  await expect.poll(() => shows(two)).toEqual(["a root", "alone"]);
  // The page of history: the replies themselves aren't in it.
  await says(two, HOME, { space: "7", clock: { serverAhead: 0 }, events: [day(1, "a root", 80_000, { replies: 2, lastReplyAt: ago(100) }), day(2, "alone", 80_000)] });
  await save(two);
  await later(two, 10_000);
  await expect.poll(() => keeps(two)).toEqual([""]);
  expect(await shows(two)).toEqual([""]);
});

test("a message its server still gives after its time is neither shown nor kept", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, {
    space: "7",
    clock: { serverAhead: 0 },
    events: [day(1, "over", 90_000), day(2, "a root", 90_000, { replies: 2 }), day(3, "not yet", 80_000)],
  });
  expect(await shows(one)).toEqual(["", "not yet"]);
  expect(await keeps(one)).toEqual(["", "not yet"]);
});

test("a reaction or edit says how long its message stays, and a text tried again what its first try had", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "7", events: [day(1, "goes", 80_000, { sender: "me" }), message(2, "stays")] });
  const sent = () =>
    one.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.map((t: any) => [t.disappearsAfter, t.targetTime]), ROOM);
  await ask(one, { op: "react", channel: 1, target: 1, targetRef: "r1", emoji: "x", remove: false });
  await ask(one, { op: "edit", channel: 1, target: 1, targetRef: "r1", text: "goes too" });
  await ask(one, { op: "react", channel: 1, target: 2, targetRef: "r2", emoji: "x", remove: false });
  const [reaction, edit, other] = await sent();
  expect(reaction[0]).toBe(86_400);
  expect(edit).toEqual(reaction);
  expect(other).toEqual([0, 2]);
  expect(Math.abs(reaction[1] - ago(80_000))).toBeLessThan(60);
  // The timer was on as it was written, and is off as it is tried again.
  const timer = (seconds: number) =>
    one.worker.evaluate(
      ([room, seconds]) => ((globalThis as any).inside.sessionOf(room).screen.view.community.messageTimer = seconds),
      [ROOM, seconds] as const,
    );
  await timer(604_800);
  await write(one, "a week");
  await says(one, HOME, { space: "7", refuse: "a week" });
  await timer(0);
  await ask(one, { op: "sendAgain", key: "a week" });
  expect((await sent()).at(-1)[0]).toBe(604_800);
});

test("trying again a message that is no longer here says so", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await expect(ask(one, { op: "sendAgain", key: "gone meanwhile" })).rejects.toThrow("no longer here to send");
});

test("a message tried again in two tabs at once is sent by one of them", async ({ context }) => {
  await device(context);
  const first = await tab(context);
  await write(first, "once");
  await says(first, HOME, { space: "7", refuse: "once" });
  await save(first);
  const [one, two] = [await tab(context), await tab(context)];
  await first.page.close();
  for (const each of [one, two]) await expect.poll(() => rows(each)).toEqual([["once", "not sent"]]);
  const again = { op: "send", key: "once", channel: 1, text: "once" };
  const answers = await Promise.allSettled([ask(one, again), ask(two, again)]);
  expect(answers.map((a) => a.status).sort()).toEqual(["fulfilled", "rejected"]);
  expect([...(await sends(one)), ...(await sends(two))]).toEqual(["once"]);
});

test("a message each of two tabs still holds, tried again in both at once, is sent by one of them", async ({ context }) => {
  await device(context);
  const first = await tab(context);
  await write(first, "once");
  await says(first, HOME, { space: "7", refuse: "once" });
  await save(first);
  const [one, two] = [await tab(context), await tab(context)];
  await first.page.close();
  for (const each of [one, two]) await expect.poll(() => rows(each)).toEqual([["once", "not sent"]]);
  await Promise.all([one, two].map((each) => ask(each, { op: "sendAgain", key: "once" })));
  expect([...(await sends(one)), ...(await sends(two))]).toEqual(["once"]);
  // The other tab shows it no more, rather than as on its way there too.
  expect([...(await rows(one)), ...(await rows(two))]).toEqual([["once", "on its way"]]);
});

test("a device that keeps no messages keeps none of those it shows", async ({ context }) => {
  await device(context);
  const one = await tab(context, "/src/worker.ts?keeps-none");
  await says(one, HOME, { space: "7", events: [message(1, "only shown")] });
  expect(await shows(one)).toEqual(["only shown"]);
  await save(one);
  await one.page.close();
  const next = await tab(context);
  expect(await keeps(next)).toEqual([]);
});

test("what a tab was still sending as it closed is sent and shown by one of those that stay, and by the last", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context);
  const [one, two, three] = [await tab(context), await tab(context), await tab(context)];
  await write(one, "note");
  await ask(one, { op: "react", target: 5, targetRef: "r", emoji: "x", channel: 1, remove: false });
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  // They save their own accounts over the one that has it.
  for (const each of [two, three]) await save(each);
  await one.page.close();
  const stay = [two, three];
  const all = async () => (await Promise.all(stay.map((each) => sends(each)))).flat().sort();
  await expect.poll(all, { timeout: 20_000 }).toEqual(["", "note"]);
  const shown = async () => (await Promise.all(stay.map((each) => rows(each)))).flat();
  await expect.poll(shown).toEqual([["note", "on its way"]]);
  // Nor does the other take it a while later.
  await two.page.waitForTimeout(1_000);
  expect(await all()).toEqual(["", "note"]);
  const has = (await rows(two)).length > 0 ? two : three;
  const last = has === two ? three : two;
  await has.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await has.page.close();
  await expect.poll(() => rows(last), { timeout: 20_000 }).toEqual([["note", "on its way"]]);
  expect((await sends(last)).sort()).toEqual(["", "note"]);
});

test("a text taken over that this device had seen arrive, though not on the screen, doesn't stay on its way", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "note");
  const ref = await one.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts[0].ref, ROOM);
  await says(two, HOME, { space: "7", events: [message(1, "note", { sender: "me", ref })] });
  // So many came after it that it left the list.
  await two.worker.evaluate((room) => ((globalThis as any).inside.sessionOf(room).screen.messages[1] = []), ROOM);
  await one.page.close();
  await expect.poll(() => sends(two), { timeout: 20_000 }).toEqual(["note"]);
  expect(await rows(two)).toEqual([["note", "on its way"]]);
  // The server knows it again; the engine doesn't give it a second time.
  await says(two, HOME, { space: "7", takes: "note", events: [{ type: "stored", channel: 1, ref }] });
  expect(await rows(two)).toEqual([]);
  await two.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await two.page.close();
  expect(await rows(await tab(context))).toEqual([]);
});

test("what a tab sent before it closed isn't sent again by another that has it, and what it can't tell apart is shown as not sent", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "arrived");
  await write(one, "unknown");
  const ref = await one.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts[0].ref, ROOM);
  // The server had it, and the tab ended before it kept the answer.
  await says(two, HOME, { space: "7", events: [message(1, "arrived", { sender: "me", ref })] });
  // As an app from before tabs took over keeps the other.
  await two.worker.evaluate(async () => {
    const store = (globalThis as any).inside.store();
    await store.changeUnsent("me", (unsent: any, _drafts: any, _gone: any, waits: any) => delete waits[unsent.unknown.request.sendId]);
  });
  await one.page.close();
  await expect.poll(() => rows(two), { timeout: 20_000 }).toEqual([["unknown", "not sent"]]);
  expect(await sends(two)).toEqual([]);
  expect(await shows(two)).toEqual(["arrived"]);
  await ask(two, { op: "sendAgain", key: "unknown" });
  expect(await sends(two)).toEqual(["unknown"]);
});

test("what a tab that only stands still was sending is left to it", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "mine");
  const still = one.worker.evaluate(() => {
    const until = Date.now() + 4_000;
    while (Date.now() < until);
  });
  // One that starts meanwhile leaves it too.
  const three = await tab(context);
  await two.page.waitForTimeout(1_500);
  expect(await sends(two)).toEqual([]);
  expect(await rows(three)).toEqual([["mine", "on its way"]]);
  await still;
  const kept = await one.worker.evaluate(async () => Object.values((await (globalThis as any).inside.store().written("me")).waits as Record<string, any>).length);
  expect(kept).toBe(1);
  expect(await sends(one)).toEqual(["mine"]);
  expect(await sends(two)).toEqual([]);
});

test("what a tab was sending is shown as not sent, once, where an older app beside it kept no word of who sends it", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "note");
  // As 0.17.1 writes the record: with the fields it knows.
  await two.worker.evaluate(async () => {
    const store = (globalThis as any).inside.store();
    await store.changeUnsent("me", (_unsent: any, _drafts: any, _gone: any, waits: any) => {
      for (const id of Object.keys(waits)) delete waits[id];
    });
  });
  await save(two);
  await one.page.close();
  await expect.poll(() => rows(two), { timeout: 20_000 }).toEqual([["note", "not sent"]]);
  expect(await sends(two)).toEqual([]);
  // The next to start shows it too, and so does an older app.
  const three = await tab(context);
  await expect.poll(() => rows(three)).toEqual([["note", "not sent"]]);
  await ask(two, { op: "sendAgain", key: "note" });
  expect([await sends(two), await rows(three)]).toEqual([["note"], []]);
});

test("a tab taken for gone that goes on sends the same message, and leaves nothing to be sent once it arrived", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "note");
  const its = (tab: Tab) => tab.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.map((t: any) => t.sendId), ROOM);
  const name = await one.worker.evaluate(() => (globalThis as any).inside.TAB as string);
  await two.worker.evaluate((name) => (globalThis as any).inside.ended(name), name);
  // The server stores what comes twice under one send id once.
  expect(await its(two)).toEqual(await its(one));
  expect(await its(one)).toHaveLength(1);
  const sent = await one.worker.evaluate((room) => {
    const [text] = (globalThis as any).inside.sessionOf(room).session.texts;
    return { ref: text.ref as string };
  }, ROOM);
  await says(two, HOME, { space: "7", takes: "note", events: [message(1, "note", { sender: "me", ref: sent.ref })] });
  // The other wakes, saves what it had, and hears of it last.
  await save(one);
  await says(one, HOME, { space: "7", takes: "note", events: [message(1, "note", { sender: "me", ref: sent.ref })] });
  for (const each of [one, two]) {
    expect(await rows(each)).toEqual([]);
    expect(await shows(each)).toEqual(["note"]);
  }
  await Promise.all([one, two].map(({ page }) => page.close()));
  const next = await tab(context);
  await next.page.waitForTimeout(500);
  expect([await sends(next), await rows(next)]).toEqual([[], []]);
});

test("what one tab wrote is sent by another in the order it was written in", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  const names = ["first", "second", "third", "fourth", "fifth"];
  for (const each of names) await write(one, each);
  await ask(one, { op: "react", target: 5, targetRef: "r", emoji: "x", channel: 1, remove: false });
  await write(one, "sixth");
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await write(two, "own");
  await one.page.close();
  await expect.poll(() => sends(two), { timeout: 20_000 }).toEqual(["own", ...names, "", "sixth"]);
  await expect.poll(async () => (await rows(two)).map(([text, how]) => `${text} ${how}`).sort()).toEqual([...names, "own", "sixth"].map((text) => `${text} on its way`).sort());
});

test("a text whose answer never came isn't sent by itself once the server may no longer know it", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "old");
  await write(one, "newer");
  const ages = (tab: Tab, days: number) =>
    tab.worker.evaluate(async (days) => {
      await (globalThis as any).inside.store().changeUnsent("me", (unsent: any) => {
        unsent.old.pending.at -= days * 86_400;
      });
    }, days);
  await ages(two, 171);
  await one.page.close();
  await expect.poll(async () => (await rows(two)).sort(), { timeout: 20_000 }).toEqual([["newer", "on its way"], ["old", "not sent"]]);
  expect(await sends(two)).toEqual(["newer"]);
  // Nor by the tab that has it itself, once it starts again.
  await ages(two, -171);
  await two.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await write(two, "own");
  await save(two);
  await two.worker.evaluate(async () => {
    await (globalThis as any).inside.store().changeUnsent("me", (unsent: any) => {
      unsent.own.pending.at -= 171 * 86_400;
    });
  });
  await two.page.close();
  const next = await tab(context);
  await expect.poll(async () => (await rows(next)).filter(([text]) => text === "own"), { timeout: 20_000 }).toEqual([["own", "not sent"]]);
  expect(await sends(next)).not.toContain("own");
});

test("on a full disk a message isn't said to be kept, and is once there is room, for whoever sends it then", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  const long = "long ".repeat(700);
  for (let i = 0; i < 30; i++) await write(one, `${i} ${long}`);
  await fills(one, true);
  await write(one, "one more").catch(() => undefined);
  await expect.poll(() => one.worker.evaluate(() => (globalThis as any).inside.accountWarning())).toMatch(/stor|space/i);
  // None of those before it is gone from the record.
  const held = () => two.worker.evaluate(async () => Object.values((await (globalThis as any).inside.store().written("me")).waits as Record<string, { message?: string }>).map((w) => w.message!.slice(0, 8)));
  expect(await held()).toHaveLength(30);
  // Its person has the words, and no tab sends them by itself.
  expect((await rows(one)).at(-1)).toEqual(["one more", "not sent"]);
  await fills(one, false);
  await save(one);
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  expect(await held()).toHaveLength(30);
  await one.page.close();
  await expect.poll(async () => (await sends(two)).length, { timeout: 20_000 }).toBe(30);
  await expect.poll(() => rows(two)).toContainEqual(["one more", "not sent"]);
  await ask(two, { op: "sendAgain", key: "one more" });
  expect((await sends(two)).at(-1)).toBe("one more");
});

test("messages one tab was given the keys of show in another that still lacks them", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  const lacks = { type: "lacksKeys", channel: 1, lacks: true };
  for (const each of [one, two]) await says(each, HOME, { space: "7", events: [lacks, message(3, "after")] });
  await says(one, HOME, { space: "7", events: [message(1, "first"), message(2, "second"), { ...lacks, lacks: false }] });
  await expect.poll(() => shows(two)).toEqual(["first", "second", "after"]);
  // One that meets them later asks.
  const three = await tab(context);
  await three.worker.evaluate((room) => ((globalThis as any).inside.sessionOf(room).screen.messages = {}), ROOM);
  await says(three, HOME, { space: "7", events: [lacks] });
  await expect.poll(() => shows(three)).toEqual(["first", "second", "after"]);
});

test("what waits in one tab is sent after a start though another tab saved its account last", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "note");
  await ask(one, { op: "react", target: 5, targetRef: "r", emoji: "x", channel: 1, remove: false });
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await save(two);
  // Both at once, as when the browser ends.
  await Promise.all([two, one].map(({ page }) => page.close()));
  const next = await tab(context);
  await expect.poll(async () => (await sends(next)).sort(), { timeout: 20_000 }).toEqual(["", "note"]);
  await expect.poll(() => rows(next)).toEqual([["note", "on its way"]]);
});

test("a message removed in one tab isn't sent by another tab's account, opened after", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "taken back");
  // On a busy machine the first tab saves once more after the second one, and
  // a tab opened then sends the message too.
  let third = two;
  await expect(async () => {
    await save(two);
    third = await tab(context);
    if ((await sends(third)).length > 0) {
      await third.page.close();
      throw new Error("the first tab saved last");
    }
  }).toPass({ timeout: 60_000 });
  // The account on disk is now one that still sends it.
  await save(one);
  await one.page.close();
  await two.page.close();
  // The browser ends a closed tab's worker, and its lock, in its own time.
  await expect.poll(() => sends(third), { timeout: 20_000 }).toEqual(["taken back"]);
  expect(await rows(third)).toEqual([["taken back", "on its way"]]);
  await ask(third, { op: "discard", key: "taken back" });
  await third.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await third.page.close();
  const next = await tab(context);
  expect([await rows(next), await sends(next)]).toEqual([[], []]);
});

test("a message another tab is to send is removed from any of them, for good", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await write(one, "taken back");
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  const [two, three] = [await tab(context), await tab(context)];
  for (const each of [one, two, three]) await expect.poll(() => rows(each)).toEqual([["taken back", "on its way"]]);
  await ask(two, { op: "discard", key: "taken back" });
  for (const each of [one, two, three]) await expect.poll(async () => [await rows(each), await sends(each)]).toEqual([[], []]);
  await two.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await one.page.close();
  await two.page.waitForTimeout(1_000);
  for (const each of [two, three]) expect([await rows(each), await sends(each)]).toEqual([[], []]);
  for (const each of [two, three]) await each.page.close();
  const next = await tab(context);
  expect([await rows(next), await sends(next)]).toEqual([[], []]);
});

test("a message removed as the tab that was to send it closes isn't sent by the one that goes on", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "taken back");
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await save(two);
  const three = await tab(context);
  await expect.poll(() => rows(three)).toEqual([["taken back", "on its way"]]);
  await Promise.all([one.page.close(), two.page.close(), ask(three, { op: "discard", key: "taken back" })]);
  expect([await rows(three), await sends(three)]).toEqual([[], []]);
  await three.page.waitForTimeout(1_000);
  expect([await rows(three), await sends(three)]).toEqual([[], []]);
  await three.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await three.page.close();
  const next = await tab(context);
  expect([await rows(next), await sends(next)]).toEqual([[], []]);
});

test("a message that can't be taken back any more stays, and the person is told why", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await write(one, "gone out");
  await one.worker.evaluate((room) => {
    const g = globalThis as any;
    g.inside.sessionOf(room).session.take_back = () => undefined;
    return g.inside.saver.settled();
  }, ROOM);
  const two = await tab(context);
  await expect.poll(() => rows(two)).toEqual([["gone out", "on its way"]]);
  for (const each of [one, two]) await expect(ask(each, { op: "discard", key: "gone out" })).rejects.toThrow("This message is being sent already. Once it is there, you can delete it.");
  // As a tab of an earlier version, or one the system has put to sleep.
  await one.worker.evaluate(() => {
    BroadcastChannel.prototype.postMessage = () => {};
  });
  await expect(ask(two, { op: "discard", key: "gone out" })).rejects.toThrow("This message is being sent from another tab of this app, which doesn't answer. Remove it there.");
  for (const each of [one, two]) expect(await rows(each)).toEqual([["gone out", "on its way"]]);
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
        const asked = indexedDB.open("moose-history");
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
  page.evaluate(() => new Promise<void>((held) => void navigator.locks.request("moose-search-index", () => (held(), new Promise(() => {})))));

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
        const asked = indexedDB.open("moose-history");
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

/// Has the next start delete the kept messages before it opens any, and a
/// tab of `page` keep them open, so that it can't.
const forgetHeld = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const store = indexedDB.open("moose");
        store.onsuccess = () => {
          const put = store.result.transaction("kv", "readwrite").objectStore("kv").put(true, "forgetting");
          put.onsuccess = () => {
            store.result.close();
            const asked = indexedDB.open("moose-history");
            asked.onsuccess = () => {
              (globalThis as any).held = asked.result;
              resolve();
            };
          };
        };
      }),
  );

test("what is received while no messages can be kept waits beside the account, less what is deleted, for the next start", async ({ context }) => {
  await device(context);
  const holder = await context.newPage();
  await holder.goto(origin);
  await forgetHeld(holder);
  const app = await tab(context);
  expect(await accountWarning(app)).toContain("kept until the app is opened again");
  const reaction = { reaction: { target: 2, emoji: "👍", remove: false }, targetRef: "r2" };
  await says(app, HOME, { space: "7", events: [message(1, "kept"), message(2, "deleted"), message(3, "👍", reaction)] });
  await says(app, HOME, { space: "7", events: [{ type: "deleted", channel: 1, id: 2 }] });
  await save(app);
  // Opened again where it couldn't be kept: it still waits.
  await app.page.close();
  const again = await tab(context);
  expect(await accountWarning(again)).toContain("can't be stored");
  await save(again);
  await again.page.close();
  await holder.close();
  const next = await tab(context);
  expect(await accountWarning(next)).not.toContain("can't be stored");
  expect(await keeps(next)).toEqual(["kept"]);
});

test("a message its sender deletes while none can be kept is not there at the next start", async ({ context }) => {
  await device(context);
  const holder = await context.newPage();
  await holder.goto(origin);
  await forgetHeld(holder);
  const app = await tab(context);
  expect(await accountWarning(app)).toContain("kept until the app is opened again");
  const edit = { targetRef: "r1", edit: { target: 1 } };
  const deletion = { targetRef: "r1", deletion: { target: 1 } };
  await says(app, HOME, { space: "7", events: [message(1, "regretted"), message(2, "regretted, edited", edit)] });
  await says(app, HOME, { space: "7", events: [message(3, "", deletion), message(4, "said after")] });
  await save(app);
  await app.page.close();
  await holder.close();
  const next = await tab(context);
  expect(await keeps(next)).toEqual(["", "said after"]);
});

test("a message that is due while none can be kept is not there at the next start", async ({ context }) => {
  await device(context);
  const holder = await context.newPage();
  await holder.goto(origin);
  await forgetHeld(holder);
  const app = await tab(context);
  expect(await accountWarning(app)).toContain("kept until the app is opened again");
  await says(app, HOME, { space: "7", clock: { serverAhead: 0 }, events: [day(1, "over", 86_390), day(2, "not yet", 80_000)] });
  await later(app, 20);
  expect(await shows(app)).toEqual(["not yet"]);
  await save(app);
  await app.page.close();
  await holder.close();
  const next = await tab(context);
  expect(await keeps(next)).toEqual(["not yet"]);
});

test("an edit the engine refuses at once is answered with its refusal", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await one.worker.evaluate((room) => {
    const { session } = (globalThis as any).inside.sessionOf(room);
    session.send_content = () => void (session.events = [{ type: "failed", channel: 1, message: "That is too long.", unsent: null }]);
  }, ROOM);
  await expect(ask(one, { op: "edit", channel: 1, target: 1, targetRef: "r1", text: "longer" })).rejects.toThrow("That is too long.");
});

/// The engine's word that the edit of message `target` wasn't taken.
const refusedEdit = (target: number, targetRef = `r${target}`) => ({
  type: "editRefused",
  message: "Too late.",
  edit: { channel: 1, target, targetRef, text: `better ${target}`, emoji: [], previews: [] },
});
/// The words each message's editor stands open with, in order.
const unsaved = ({ worker }: Tab): Promise<(string | null)[]> =>
  worker.evaluate((room) => ((globalThis as any).inside.sessionOf(room).screen.messages[1] ?? []).map((m: any) => m.unsaved?.text ?? null), ROOM);
const keptEdits = ({ worker }: Tab): Promise<string[]> =>
  worker.evaluate(async () => Object.keys((await (globalThis as any).inside.store().written("me")).drafts));

test("the words of an edit refused later are kept over a restart, until it is made again or its message goes", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const mine = [1, 2, 3, 4].map((id) => message(id, `was ${id}`, { sender: "me" }));
  // On its way: an edit of another message that had the id of the second.
  await one.worker.evaluate((room) => {
    const queued = JSON.stringify([{ channel: 1, target: 2, targetRef: "other", text: "not this", emoji: [], previews: [] }]);
    (globalThis as any).inside.sessionOf(room).session.edits_queued = () => queued;
  }, ROOM);
  // The last is of another message than the one the server gives that id.
  await says(one, HOME, { space: "7", events: [...mine, refusedEdit(1), refusedEdit(2), refusedEdit(3), refusedEdit(4, "other")] });
  expect(await unsaved(one)).toEqual(["better 1", "better 2", "better 3", null]);
  expect(await notice(one, ROOM)).toBe("Your edit wasn't saved. Too late.");
  await one.worker.evaluate((room) => {
    delete (globalThis as any).inside.sessionOf(room).session.edits_queued;
  }, ROOM);
  await ask(one, { op: "edit", channel: 1, target: 1, targetRef: "r1", text: "best 1" });
  await says(one, HOME, { space: "7", takes: "best 1", events: [{ type: "deleted", channel: 1, id: 3 }] });
  // One refused as its message goes says nothing afterwards.
  await says(one, HOME, { space: "7", events: [refusedEdit(3)] });
  await save(one);
  await one.page.close();
  const next = await tab(context);
  await expect.poll(() => unsaved(next)).toEqual([null, "better 2", null]);
  expect(await keptEdits(next)).toEqual([2, 4].map((id) => `${ROOM}\u00001\u0000edit ${id}`));
});

test("an edit refused in one tab and made again or given up in another comes back in neither", async ({ context }) => {
  await device(context);
  // The first opens before the edits are refused, the third after.
  const [first, second] = [await tab(context), await tab(context)];
  const mine = [1, 2].map((id) => message(id, `was ${id}`, { sender: "me" }));
  await says(first, HOME, { space: "7", events: mine });
  await says(second, HOME, { space: "7", events: [...mine, refusedEdit(1), refusedEdit(2)] });
  await expect.poll(() => keptEdits(second)).toHaveLength(2);
  const third = await tab(context);
  await expect.poll(() => unsaved(third)).toEqual(["better 1", "better 2"]);
  await ask(first, { op: "edit", channel: 1, target: 1, targetRef: "r1", text: "best 1" });
  await says(first, HOME, { space: "7", takes: "best 1" });
  await expect.poll(() => keptEdits(first)).toHaveLength(1);
  await expect.poll(() => Promise.all([unsaved(second), unsaved(third)])).toEqual([[null, "better 2"], [null, "better 2"]]);
  await ask(third, { op: "dropEdit", channel: 1, id: 2 });
  await expect.poll(() => unsaved(second)).toEqual([null, null]);
  await save(second);
  await second.page.close();
  expect(await keptEdits(first)).toEqual([]);
  const last = await tab(context);
  await expect.poll(() => unsaved(last)).toEqual([null, null]);
});

test("an edit still on its way as its tab closes is sent by another", async ({ context }) => {
  await device(context);
  const mine = [1, 2, 3, 5].map((id) => message(id, `was ${id}`, { sender: "me" }));
  // The other tab is there before the edits are made.
  const [one, two] = [await tab(context), await tab(context)];
  for (const each of [one, two]) await says(each, HOME, { space: "7", events: mine });
  // The other tab alone heard that the last was deleted.
  await says(two, HOME, { space: "7", events: [{ type: "deleted", channel: 1, id: 5 }] });
  for (const id of [1, 2, 3, 5]) await ask(one, { op: "edit", channel: 1, target: id, targetRef: `r${id}`, text: `better ${id}` });
  await expect.poll(() => keptEdits(two)).toHaveLength(4);
  expect(await unsaved(two)).toEqual([null, null, null]);
  // One reached the server, which told the other tab.
  const [sent] = await one.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.map((t: any) => t.ref), ROOM);
  await says(two, HOME, { space: "7", events: [message(4, "better 1", { sender: "me", ref: sent, targetRef: "r1", edit: { target: 1 } })] });
  // Closed sooner, as Firefox may still be writing, it leaves only the draft.
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await one.page.close();
  // Not what had arrived, nor the one whose message is gone.
  await expect.poll(() => sends(two)).toEqual(["better 2", "better 3"]);
  expect(await unsaved(two)).toEqual([null, null, null, null]);
  expect(await notice(two, ROOM)).toBeNull();
  await expect.poll(() => keptEdits(two)).toHaveLength(2);
  await two.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await two.page.close();
  const next = await tab(context);
  expect(await sends(next)).toEqual(["better 2", "better 3"]);
  expect(await keptEdits(next)).toEqual([2, 3].map((id) => `${ROOM}\u00001\u0000edit ${id}`));
});

test("an edit whose answer never came isn't sent by itself once the server may no longer know it", async ({ context }) => {
  await device(context);
  const mine = [1, 2].map((id) => message(id, `was ${id}`, { sender: "me" }));
  const [one, two] = [await tab(context), await tab(context)];
  for (const each of [one, two]) await says(each, HOME, { space: "7", events: mine });
  const edits = async (tab: Tab, id: number, days: number) => {
    await tab.worker.evaluate((days) => ((globalThis as any).queuedAt = Math.floor(Date.now() / 1000) - days * 86_400), days);
    await ask(tab, { op: "edit", channel: 1, target: id, targetRef: `r${id}`, text: `better ${id}` });
  };
  await edits(one, 1, 171);
  await edits(one, 2, 169);
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await one.page.close();
  await expect.poll(() => sends(two), { timeout: 20_000 }).toEqual(["better 2"]);
  // The person has its words.
  await expect.poll(() => unsaved(two)).toEqual(["better 1", null]);
  // Nor by the tab that made it, once it starts again.
  await ask(two, { op: "dropEdit", channel: 1, id: 1 });
  await edits(two, 1, 171);
  await save(two);
  await two.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await two.page.close();
  const next = await tab(context);
  await expect.poll(() => unsaved(next)).toEqual(["better 1", null]);
  expect(await sends(next)).toEqual(["better 2"]);
});

test("what a closed tab was sending goes on once there is room, where the disk was full as it closed", async ({ context }) => {
  test.setTimeout(40_000);
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await write(one, "note");
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await fills(two, true);
  await one.page.close();
  await expect.poll(() => two.worker.evaluate(() => (globalThis as any).refused), { timeout: 20_000 }).toBeGreaterThan(0);
  await save(two).catch(() => undefined);
  expect(await sends(two)).toEqual([]);
  await fills(two, false);
  await save(two);
  await expect.poll(() => sends(two), { timeout: 30_000 }).toEqual(["note"]);
  expect(await rows(two)).toEqual([["note", "on its way"]]);
});

test("what was taken over for a place goes as the person leaves it", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const left = await app.worker.evaluate(
    ([room, other]) => {
      const { owed, forgetKept } = (globalThis as any).inside;
      for (const [id, place] of [["a", room], ["b", other]]) owed.set(id, { place, tab: "t", text: "" });
      forgetKept(room);
      return [...owed.keys()];
    },
    [ROOM, OTHER] as const,
  );
  expect(left).toEqual(["b"]);
});

test("a message deleted in one tab takes along its edit that waits in another", async ({ context }) => {
  await device(context);
  const mine = [1, 2].map((id) => message(id, `was ${id}`, { sender: "me" }));
  const [one, two] = [await tab(context), await tab(context)];
  for (const each of [one, two]) await says(each, HOME, { space: "7", events: mine });
  // Edited before the other tab deletes it, and after.
  await ask(one, { op: "edit", channel: 1, target: 1, targetRef: "r1", text: "better 1" });
  await expect.poll(() => keptEdits(two)).toHaveLength(1);
  // Past the word of it that the other tab answers with its deletions.
  await two.page.waitForTimeout(300);
  await ask(two, { op: "deleteMessage", channel: 1, id: 1 });
  await ask(two, { op: "deleteMessage", channel: 1, id: 2 });
  await ask(one, { op: "edit", channel: 1, target: 2, targetRef: "r2", text: "better 2" });
  await expect.poll(() => sends(one)).toEqual(["delete 1", "delete 2"]);
  expect(await sends(two)).toEqual(["delete 1", "delete 2"]);
});

test("an edit goes on from an engine that has it, and one no engine has after a key change is there to copy", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "7", events: [message(1, "was 1", { sender: "me" })] });
  await ask(one, { op: "edit", channel: 1, target: 1, targetRef: "r1", text: "better 1" });
  await save(one);
  await one.page.close();
  const next = await tab(context);
  expect(await sends(next)).toEqual(["better 1"]);
  await next.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await expect.poll(() => unsaved(next)).toEqual([null]);
  await next.worker.evaluate(() => (globalThis as any).inside.takeNewKeys({ identity: JSON.stringify({ document: btoa("new keys") }), vaultKey: null }));
  await expect.poll(() => unsaved(next)).toEqual(["better 1"]);
  expect(await notice(next, ROOM)).toContain("your account has new keys");
  // The message's editor says why too: saved again, it would be refused.
  const why = await next.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).screen.messages[1][0].unsaved.why, ROOM);
  expect(why).toContain("your account has new keys");
});

test("a message goes to the community it was written in, also where another was opened meanwhile", async ({ context }) => {
  const community = { snapshot: snapshotOf(""), intent: null, inviteLink: null };
  await device(context, false, { servers: { [HOME]: community, [HUB]: community } });
  const app = await tab(context);
  await ask(app, { op: "switch", host: HOME });
  // Opened from a notification, say, before the page shows it.
  await ask(app, { op: "switch", host: HUB });
  await ask(app, { op: "send", key: "k1", channel: 1, text: "for those at home", community: HOME, conversation: undefined });
  expect(await rows(app, HOME)).toEqual([["for those at home", "on its way"]]);
  expect(await rows(app, HUB)).toEqual([]);
  // What the page asks of no place in particular is asked of the one shown.
  await ask(app, { op: "send", key: "k2", channel: 1, text: "for the others", conversation: undefined });
  expect(await rows(app, HUB)).toEqual([["for the others", "on its way"]]);
});

test("a ban pressed as another community opens bans nobody there, and says so", async ({ context }) => {
  const community = { snapshot: snapshotOf(""), intent: null, inviteLink: null };
  await device(context, false, { servers: { [HOME]: community, [HUB]: community } });
  const app = await tab(context);
  const bans = await app.worker.evaluate(
    async ([home, hub]) => {
      const { conns, serve } = (globalThis as any).inside;
      const acts: string[] = [];
      for (const host of [home, hub]) {
        const c = conns.get(host);
        Object.assign(c, { signedIn: true });
        c.screen.connection = "online";
        c.session.act = (action: string) => void acts.push(`${JSON.parse(action).kind} at ${host}`);
      }
      const ban = { op: "act", action: { kind: "ban", member: "ab", reason: "" } };
      await serve({ op: "switch", host: home });
      await serve(ban, home);
      await serve({ op: "switch", host: hub });
      const removal = { member: "ab", ban: true, reason: "", invites: false, cameBy: false, webhooks: false, since: null };
      const why = [];
      for (const request of [ban, { op: "remove", removal }]) why.push(await serve(request, home).then(() => "done", (e: Error) => e.message));
      return { acts, why };
    },
    [HOME, HUB] as const,
  );
  const meanwhile = "Another community was opened meanwhile. Nothing was changed.";
  expect(bans).toEqual({ acts: [`ban at ${HOME}`], why: [meanwhile, meanwhile] });
});

test("a message whose file is gone isn't sent without it", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  // A file chosen for it failed, or was taken out in another tab, before
  // the page knew.
  const refused = await ask(app, { op: "send", key: "k1", channel: 1, text: "with the file", files: ["gone"] }).then(
    () => null,
    (e: Error) => e.message,
  );
  expect(refused).toContain("A file chosen for this message is gone");
  // The page keeps the row it drew, marked not sent.
  expect(await sends(app)).toEqual([]);
});

test("a request the browser's storage fails is answered in a plain sentence", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const reply = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    // A write that throws inside a storage callback aborts its whole
    // transaction, which answers in the browser's words.
    IDBObjectStore.prototype.put = function () {
      throw new Error("crashed while writing");
    };
    const posted: any[] = [];
    const post = g.postMessage;
    g.postMessage = (m: any) => posted.push(m);
    try {
      await g.onmessage({ data: { id: 1, request: { op: "keepEmoji", used: ["x"] } } });
    } finally {
      g.postMessage = post;
    }
    return posted.find((m) => m.id === 1)?.reply;
  });
  expect(reply).toEqual({ ok: false, message: "This browser couldn't do that just now. Try again, and reload the app if it goes on." });
});

test("only an error of the browser's storage says that this device can't store", async ({ context }) => {
  await device(context);
  for (const [name, storage] of [
    ["OperationError", false],
    ["DataCloneError", false],
    ["AbortError", true],
    ["AbortError once", false],
    ["UnknownError", true],
    ["NotReadableError", true],
    ["InvalidStateError", true],
    ["TransactionInactiveError", true],
    ["QuotaExceededError", true],
  ] as const) {
    const app = await tab(context);
    const warns = () => app.worker.evaluate(() => /nothing is sent or received/.test((globalThis as any).inside.accountWarning()));
    const [said, warned, dials] = await app.worker.evaluate(async (name) => {
      const g = globalThis as any;
      const encrypt = SubtleCrypto.prototype.encrypt;
      const [kind, once] = name.split(" ");
      SubtleCrypto.prototype.encrypt = () => {
        if (once) SubtleCrypto.prototype.encrypt = encrypt;
        return Promise.reject(new DOMException("Not this time.", kind));
      };
      const said = await g.inside.saver.save().then(() => null, (error: Error) => error.name);
      SubtleCrypto.prototype.encrypt = encrypt;
      const warned = /nothing is sent or received/.test(g.inside.accountWarning());
      // Whether a connection lost now is made again.
      const c = [...g.inside.conns.values()].find((c) => c.socket);
      const before = g.sockets.length;
      c.socket.onclose({ code: 1006, reason: "" });
      for (let i = 0; i < 40 && g.sockets.length === before; i++) await new Promise((r) => setTimeout(r, 100));
      return [said, warned, g.sockets.length > before];
    }, name);
    // Tried once more by itself.
    expect(said).toBe(name.endsWith("once") ? null : name);
    expect(warned, name).toBe(storage);
    expect(dials, name).toBe(true);
    await expect.poll(warns, { timeout: 10_000 }).toBe(false);
    await app.page.close();
  }
});

test("a message received is shown once it is on the disk, not before", async ({ context }) => {
  // The conversation is listed at home, where the page shows it.
  const listed = { conversation: ROOM, host: HOME, space: "7", kind: "direct", name: "Bea", root: "root 7", addedAt: 1 };
  await device(context, false, { conversations: [listed] });
  // What the worker tells the page.
  await context.addInitScript(() => {
    const Started = Worker;
    (globalThis as any).Worker = class extends Started {
      constructor(...args: ConstructorParameters<typeof Worker>) {
        super(...args);
        this.addEventListener("message", (e) => ((globalThis as any).posted ??= []).push(JSON.stringify(e.data)));
      }
    };
  });
  const app = await tab(context);
  await ask(app, { op: "home", conversation: ROOM });
  // The write beside the account is held open until let go.
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.letGo = false;
    const { put, get } = IDBObjectStore.prototype;
    IDBObjectStore.prototype.put = function (value, key) {
      if (typeof key === "string" && key.startsWith("unkept+")) {
        const hold = () => {
          if (!g.letGo) get.call(this, "lock").onsuccess = hold;
        };
        hold();
      }
      return put.call(this, value, key);
    };
  });
  const posted = () => app.page.evaluate(() => ((globalThis as any).posted ?? []).join("\n") as string);
  await expect.poll(posted).toContain('"type":"screen"');
  await says(app, HOME, { space: "7", events: [message(1, "arrived")] });
  await expect.poll(() => shows(app)).toEqual(["arrived"]);
  await app.page.waitForTimeout(300);
  expect(await posted()).not.toContain("arrived");
  await app.worker.evaluate(() => ((globalThis as any).letGo = true));
  await expect.poll(posted).toContain("arrived");
});

test("a message received is shown though what follows it goes wrong", async ({ context }) => {
  // Listed with no root yet: noting it in the list, after the message,
  // fails, as the stand-in for the engine has no `mark_entry`.
  const listed = { conversation: ROOM, host: HOME, space: "7", kind: "direct", name: "Bea", addedAt: 1 };
  await device(context, false, { conversations: [listed] });
  await context.addInitScript(() => {
    const Started = Worker;
    (globalThis as any).Worker = class extends Started {
      constructor(...args: ConstructorParameters<typeof Worker>) {
        super(...args);
        this.addEventListener("message", (e) => ((globalThis as any).posted ??= []).push(JSON.stringify(e.data)));
      }
    };
  });
  const app = await tab(context);
  const errors: string[] = [];
  app.worker.on("console", async (m) => m.type() === "error" && errors.push(await saidIn(m)));
  await ask(app, { op: "home", conversation: ROOM });
  const posted = () => app.page.evaluate(() => ((globalThis as any).posted ?? []).join("\n") as string);
  await expect.poll(posted).toContain('"type":"screen"');
  await says(app, HOME, { space: "7", events: [message(1, "arrived")] });
  await expect.poll(() => errors.join("\n")).toContain("mark_entry");
  await expect.poll(posted).toContain("arrived");
});

test("search finds one's own messages on their way, and kept ones after them", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "7", events: [message(1, "kettle that came")] });
  await write(app, "kettle on its way");
  await write(app, "nothing to find");
  // The conversation's one channel, as the engine names it.
  await app.worker.evaluate((room) => {
    const { screen } = (globalThis as any).inside.sessionOf(room);
    screen.view = { ...screen.view, community: { ...screen.view.community, channels: [{ id: 1, kind: "text", name: "", canView: true }] } };
  }, ROOM);
  expect(await rows(app)).toEqual([
    ["kettle on its way", "on its way"],
    ["nothing to find", "on its way"],
  ]);
  const found = (await ask(app, { op: "search", query: "kettle", everywhere: false, limit: 50 })) as { hits: { text: string; pending?: { failed: boolean } }[] };
  expect(found.hits.map((h) => [h.text, h.pending ? (h.pending.failed ? "not sent" : "on its way") : "kept"])).toEqual([
    ["kettle on its way", "on its way"],
    ["kettle that came", "kept"],
  ]);
});

for (const [when, table] of [
  ["the index is read", "chunks"],
  ["the kept ones are read", "messages"],
] as const)
  test(`search finds one's own message that arrives while ${when}, once`, async ({ context }) => {
    await device(context);
    const app = await tab(context);
    await says(app, HOME, { space: "7", events: [message(1, "kettle that came")] });
    await write(app, "kettle on its way");
    await app.worker.evaluate((room) => {
      const { screen } = (globalThis as any).inside.sessionOf(room);
      screen.view = { ...screen.view, community: { ...screen.view.community, channels: [{ id: 1, kind: "text", name: "", canView: true }] } };
    }, ROOM);
    // It arrives as soon as the first read of `table` is over.
    await app.worker.evaluate(
      ([home, room, table, arrived]) => {
        const { screen } = (globalThis as any).inside.sessionOf(room);
        const [sent] = screen.pending;
        sent.ref ??= "on its way";
        const { openCursor, getAll } = IDBObjectStore.prototype;
        let read = false;
        const soon = (store: IDBObjectStore, request: IDBRequest) => {
          if (store.name === table && !read) {
            read = true;
            const data = new TextEncoder().encode(JSON.stringify([{ space: "7", events: [{ ...arrived, ref: sent.ref }] }])).buffer;
            request.addEventListener("success", () => (globalThis as any).sockets.findLast((s: any) => s.host === home).onmessage({ data }));
          }
          return request;
        };
        IDBObjectStore.prototype.openCursor = function (...args) {
          return soon(this, openCursor.apply(this, args)) as IDBRequest<IDBCursorWithValue | null>;
        };
        IDBObjectStore.prototype.getAll = function (...args) {
          return soon(this, getAll.apply(this, args)) as IDBRequest<any[]>;
        };
      },
      [HOME, ROOM, table, message(2, "kettle on its way", { sender: "me" })] as const,
    );
    const found = (await ask(app, { op: "search", query: "kettle", everywhere: false, limit: 50 })) as { hits: { text: string }[] };
    expect(found.hits.map((h) => h.text)).toEqual(["kettle on its way", "kettle that came"]);
    expect(await rows(app)).toEqual([]);
  });

test("the person is told once that drafts and messages not sent couldn't be opened", async ({ context }) => {
  await device(context);
  const before = await tab(context);
  await write(before, "unsent");
  // A byte of the record changes, so it doesn't open.
  await before.page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const asked = indexedDB.open("moose");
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
  // Behind being signed out and storing failing: what is on screen first is
  // the way back in, and what was set aside isn't said while it waits.
  const behind = await tab(context);
  const warn = (w: { signedOut?: boolean; storing?: boolean } | null) =>
    behind.worker.evaluate((w) => (globalThis as any).inside.warn(w), w);
  await warn({ signedOut: true, storing: true });
  expect(await accountWarning(behind)).toContain("signed out");
  await ask(behind, { op: "warningSeen", warning: await accountWarning(behind) });
  await warn({ storing: true });
  expect(await accountWarning(behind)).toContain("can't be stored");
  await ask(behind, { op: "warningSeen", warning: await accountWarning(behind) });
  await warn(null);
  // What it saved while it stood in for signed out isn't what stays.
  await save(behind);
  await behind.page.close();
  const seen = await tab(context);
  expect(await accountWarning(seen)).toContain("couldn't be opened");
  await ask(seen, { op: "warningSeen", warning: await accountWarning(seen) });
  await expect.poll(() => seen.worker.evaluate(() => (globalThis as any).inside.store().untold())).toEqual([]);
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
  const made = await connections(app, HOME);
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
  // The connection it broke off on brings nothing more: the next does.
  await expect.poll(() => connections(app, HOME)).toBeGreaterThan(made);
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

test("the home hears whether this device is used from the account itself, not from its member key there", async ({ context }) => {
  const community = { snapshot: snapshotOf(""), intent: null, inviteLink: null };
  const root = "root of the home's";
  await device(context, false, {
    list: [{ server: HOME, root, addedAt: 1 }],
    members: [{ root, seed: "AA", recovery: "AA", addedAt: 1 }],
    servers: { [HOME]: community },
  });
  const app = await tab(context);
  await ask(app, { op: "idle", idle: true });
  const heard = await app.worker.evaluate((home) => {
    const { conns, spaceConn } = (globalThis as any).inside;
    const [member, own] = [conns.get(home), spaceConn(home)];
    return { apart: member !== own, member: member.member && member.session.idles, own: own.session.idles.at(-1) };
  }, HOME);
  expect(heard).toEqual({ apart: true, member: [], own: true });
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

test("a community followed elsewhere is shown as it is when its connection is lost and the server here says something", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await says(app, HUB, { space: "9", events: [{ type: "signedIn", member: true }] });
  const shown = () => app.worker.evaluate((home) => (globalThis as any).inside.conns.get(home).screen.view?.reading ?? null, HOME);
  // Its session reads no more once the connection is lost, which it gives
  // only when next taken.
  await app.worker.evaluate((home) => {
    const { session } = (globalThis as any).inside.conns.get(home).community;
    const view = JSON.parse(session.view());
    session.disconnected = () => {
      session.view = () => JSON.stringify({ ...view, reading: "no more" });
      session.view_pending = () => true;
    };
  }, HOME);
  await app.worker.evaluate((hub) => (globalThis as any).sockets.findLast((s: any) => s.host === hub).onclose({ code: 1006, reason: "" }), HUB);
  await says(app, HOME, { space: "", events: [{ type: "failed", channel: null, message: "Slow down." }] });
  await expect.poll(shown).toBe("no more");
});

test("a change of the community while its server can't be reached is refused, and says so", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const act = () => ask(app, { op: "act", action: { kind: "setMessageTimer", seconds: 86_400 } });
  const why = "This community can't be reached right now. Try again in a moment.";
  expect(await act()).toBe(false);
  expect(await notice(app, HOME)).toBe(why);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  expect(await act()).toBe(true);
  expect(await notice(app, HOME)).toBeNull();
  await app.worker.evaluate((home) => (globalThis as any).sockets.findLast((s: any) => s.host === home).onclose({ code: 1006, reason: "" }), HOME);
  expect(await act()).toBe(false);
  expect(await notice(app, HOME)).toBe(why);
});

test("a move still reaches the new server when the old one is signed in to again meanwhile", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const NEW = "there.example";
  await app.worker.evaluate(
    ([home, to]) => {
      const { inside } = globalThis as any;
      const lists = { channels: [], categories: [], roles: [], members: [], webhooks: [], bans: [], invited: [], automod: [] };
      const community = { ...lists, name: "Book club", permissions: "2", replicaServers: [to], revealingInvites: 0 };
      const view = { member: true, community, me: "me", hiding: false };
      const c = inside.conns.get(home);
      const own: Record<string, unknown> = {
        view: () => JSON.stringify(view),
        root_hash: () => "root",
        move_hub: (...asked: unknown[]) => ((globalThis as any).moved = asked.slice(0, 2)),
      };
      c.session = new Proxy(c.session, { get: (s, name) => own[name as string] ?? s[name] });
      c.screen.view = view;
      for (const host of [home, to]) inside.communityCards.set(host, { at: Date.now(), copies: true });
      void inside.serve({ op: "moveCommunity", to });
    },
    [HOME, NEW] as const,
  );
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(app, NEW, { space: "", events: [{ type: "signedIn", member: false }] });
  const moved = async () => {
    await says(app, NEW, { space: "", events: [{ type: "replicaProgress", from: HOME, space: "0", stage: "ready", to: "5" }] });
    return app.worker.evaluate(() => (globalThis as any).moved);
  };
  await expect.poll(moved).toEqual([NEW, "5"]);
});

test("a conversation isn't moved to another server while a call goes on in it", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const tries = (calls: boolean) =>
    app.worker.evaluate(
      async ([home, room, calls]) => {
        const { inside } = globalThis as any;
        const c = inside.conns.get(home);
        const s = c.spaces.get(room);
        const person = { id: "ana", name: "Ana", nickname: "", address: "ana@there.example" };
        const channel = { id: 1, kind: "text", canView: true, voice: calls ? [{ identity: "ana", device: "d" }] : [], callStarted: 1 };
        const lists = { categories: [], roles: [], webhooks: [], bans: [], invited: [], automod: [], replicaServers: [] };
        s.screen.view = { member: true, me: "me", community: { ...lists, name: "", channels: [channel], members: [person] } };
        s.screen.messages = { 1: [{ serverTime: Date.now() / 1000 }] };
        let asked = 0;
        const own: Record<string, unknown> = {
          root_hash: () => "root",
          measure_due: () => false,
          hub_contenders: () => JSON.stringify(["there.example"]),
          hub_choice: () => void asked++,
        };
        const { session } = s;
        s.session = new Proxy(session, { get: (at, name) => own[name as string] ?? at[name] });
        await inside.placeConversation(c, s, async () => null);
        const refused = await inside.serve({ op: "moveConversation", key: room, to: "nowhere.example" }).catch((e: Error) => e.message);
        s.session = session;
        return { asked, refused };
      },
      [HOME, ROOM, calls] as const,
    );
  expect(await tries(false)).toEqual({ asked: 1, refused: "A conversation moves only to the home of one of its members." });
  expect(await tries(true)).toEqual({ asked: 0, refused: "There's a call here now. Move the conversation once the call is over." });
});

test("the engine is told which channel is open", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const open = () => app.worker.evaluate((home) => (globalThis as any).inside.conns.get(home).session.open, HOME);
  await ask(app, { op: "viewing", place: HOME, channel: 5, visible: true });
  expect(await open()).toBe(5);
  await ask(app, { op: "viewing", place: HOME, channel: 6, visible: false });
  expect(await open()).toBe(6);
  await ask(app, { op: "viewing", place: null, channel: null, visible: false });
  expect(await open()).toBe(null);
});

test("another channel is opened, shown and saved as read where the engine broke off", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await ask(app, { op: "viewing", place: HOME, channel: 5, visible: true });
  await app.worker.evaluate((home) => {
    const { inside } = globalThis as any;
    const c = inside.conns.get(home);
    const breaks = () => {
      throw new Error("recursive use of an object detected");
    };
    c.session = new Proxy(c.session, { get: (s, name) => (name === "set_open_channel" || name === "changes_waiting" ? breaks : s[name]) });
  }, HOME);
  // Left and come to.
  for (const [place, channel] of [[HOME, 6], [ROOM, 1], [HOME, 5]] as const) {
    expect(await ask(app, { op: "viewing", place, channel, visible: true })).toBeNull();
  }
});

test("a conversation started again as its engine breaks is told which channel is open", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await ask(app, { op: "viewing", place: ROOM, channel: 1, visible: true });
  const room = () =>
    app.worker.evaluate((at) => {
      const g = globalThis as any;
      const now = g.inside.sessionOf(at)?.session;
      g.first ??= now;
      return !now || now === g.first ? "the first" : now.open;
    }, ROOM);
  expect(await room()).toBe("the first");
  await says(app, HOME, { space: "7", breaks: "taking" });
  await expect.poll(room).not.toBe("the first");
  expect(await room()).toBe(1);
});

test("an account that owns its server's community is told how the machine does, and nobody else asks", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const as = (owner: boolean, permissions = "0") =>
    app.worker.evaluate(
      ([home, owner, permissions]) => {
        const c = (globalThis as any).inside.conns.get(home);
        const lists = { channels: [], categories: [], roles: [], webhooks: [], bans: [], invited: [], automod: [], replicaServers: [] };
        const view = { member: true, community: { ...lists, name: "Book club", permissions, members: [{ id: "me", owner, name: "Bea" }, { id: "ada", owner: !owner, name: "Ada" }] }, me: "me" };
        c.session = new Proxy(c.session, { get: (s, name) => (name === "view" ? () => JSON.stringify(view) : s[name]) });
        c.screen.view = view;
      },
      [HOME, owner, permissions] as const,
    );
  const asked = () => app.worker.evaluate((home) => (globalThis as any).inside.conns.get(home).session.hostAsked, HOME);
  const shown = () => app.worker.evaluate(() => (globalThis as any).inside.homeScreen()?.hostState ?? null);
  const state = { now: 9, written: 8, backup: 7, stale: false, backupFailed: { at: 6, reason: "disk-full" }, copyFailed: null, runs: "0.11.0", newer: "", updatesAtNight: true, updateFailed: null, updateStuck: 0, undone: 0, goesOnAt: [], gap: null, diskUsed: 40,
    ...{ copied: 0, away: false, nightly: true, encrypted: false, backupAt: "03:30", backupWeeks: 4, calls: "ok", held: false, notice: false, blindSince: 0 },
    ...{ offer: "0.11.1", offerDue: 5, updateDays: 3, callNights: 0, hears: true, backupAsked: false, updateAsked: false, askedNothing: 0, certificateEnds: 0 } };
  await as(false);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(app, HOME, { space: "", events: [{ type: "hostState", ...state }] });
  expect([await asked(), await shown()]).toEqual([0, null]);
  await as(true);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(app, HOME, { space: "", events: [{ type: "hostState", ...state }] });
  expect([await asked(), await shown()]).toEqual([1, state]);
  // A community it took over is called as this device knows it.
  const on = { domain: "old.example", space: "7" };
  await app.worker.evaluate((home) => {
    const { conns, saved } = (globalThis as any).inside;
    const screen = { view: { member: true, community: { name: "Quilts" } } };
    conns.set("old.example", { ...conns.get(home), host: "old.example", screen });
    saved().servers["old.example"] = { at: { host: home, space: "7" } };
  }, HOME);
  await says(app, HOME, { space: "", events: [{ type: "hostState", ...state, goesOnAt: [{ ...on, name: "Type this" }] }] });
  expect((await shown()).goesOnAt).toEqual([{ ...on, name: "Quilts" }]);
  await app.worker.evaluate(() => {
    const { conns, saved } = (globalThis as any).inside;
    conns.delete("old.example");
    delete saved().servers["old.example"];
  });
  // Nothing else a server says of it gets into the app's words.
  await says(app, HOME, { space: "", events: [{ type: "hostState", ...state, newer: "1`sudo sh`", undone: 1e18 }] });
  expect(await shown()).toEqual(state);

  // Asked again as it signs in again, at most once a minute, else each hour.
  const minutesOn = (minutes: number) =>
    app.worker.evaluate(
      ([home, ms]) => {
        const { inside } = globalThis as any;
        inside.conns.get(home).hostStateAsked -= ms;
        inside.askHostState();
      },
      [HOME, minutes * 60_000] as const,
    );
  await minutesOn(2);
  expect(await asked()).toBe(1);
  await minutesOn(60);
  expect(await asked()).toBe(2);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  expect(await asked()).toBe(2);
  await minutesOn(2);
  expect(await asked()).toBe(3);

  // What the owner asks of the machine, and what the server says to it.
  const wish = (wish: string) =>
    app.worker.evaluate((wish) => {
      (globalThis as any).wished = (globalThis as any).inside.askHost(wish).then(() => "done", (e: Error) => e.message);
    }, wish);
  const ended = () => app.worker.evaluate(() => (globalThis as any).wished);
  await wish("backup");
  await says(app, HOME, { space: "", events: [{ type: "hostState", ...state, backupAsked: true }] });
  expect([await ended(), (await shown()).backupAsked]).toEqual(["done", true]);
  await wish("update");
  await says(app, HOME, { space: "", events: [{ type: "failed", channel: null, message: "That was asked for less than an hour ago.", unsent: null }] });
  expect(await ended()).toBe("That was asked for less than an hour ago.");
  expect(await app.worker.evaluate((home) => (globalThis as any).inside.conns.get(home).session.hostWishes, HOME)).toEqual([false, true]);

  // Another administrator is only told that the owner is needed.
  const needs = () => app.worker.evaluate(() => { const h = (globalThis as any).inside.homeScreen(); return [h.hostState ?? null, h.needsOwner ?? null]; });
  await as(false, "1");
  await says(app, HOME, { space: "", events: [{ type: "hostState", ...state, needsOwner: true }] });
  expect(await needs()).toEqual([null, { owner: "Ada" }]);
  await wish("backup");
  await ended();
  expect(await app.worker.evaluate((home) => (globalThis as any).inside.conns.get(home).session.hostWishes.length, HOME)).toBe(2);
  await as(false);
  expect(await needs()).toEqual([null, null]);
});

test("the servers named to keep a community's copy say how it is, and one that doesn't answer holds up none", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const [ONE, TWO, GONE] = ["one.example", "two.example", "gone.example"];
  await app.worker.evaluate(
    ([home, ...named]) => {
      const { inside } = globalThis as any;
      const lists = { channels: [], categories: [], roles: [], members: [], webhooks: [], bans: [], invited: [], automod: [] };
      const community = { ...lists, name: "Book club", permissions: "2", replicaServers: named, revealingInvites: 0 };
      const view = { member: true, community, me: "me", hiding: false };
      const c = inside.conns.get(home);
      const own: Record<string, unknown> = { view: () => JSON.stringify(view), root_hash: () => "root" };
      c.session = new Proxy(c.session, { get: (s, name) => own[name as string] ?? s[name] });
      c.screen.view = view;
      for (const host of [home, ...named]) inside.communityCards.set(host, { at: Date.now(), copies: true });
      void inside.serve({ op: "copyStates" }).then((states: unknown) => ((globalThis as any).states = states));
    },
    [HOME, ONE, TWO, GONE] as const,
  );
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  for (const host of [ONE, TWO]) await says(app, host, { space: "", events: [{ type: "signedIn", member: false }] });
  await app.page.waitForTimeout(500);
  await says(app, ONE, { space: "", events: [{ type: "replicaProgress", from: HOME, space: "0", stage: "ready", to: "5" }] });
  await says(app, TWO, { space: "", events: [{ type: "replicaRefused", from: HOME, space: "0", message: "Too large." }] });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).states), { timeout: 15_000 }).toEqual({ [ONE]: "ready", [TWO]: "none", [GONE]: "unknown" });
});

test("copies can still be stopped once the community's server keeps none for its network, and none are added", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await app.worker.evaluate((home) => {
    const { inside } = globalThis as any;
    const post = globalThis.postMessage;
    globalThis.postMessage = (m: any, ...rest: any[]) => {
      if (m?.type === "screen" && m.change?.set && "copies" in m.change.set) (globalThis as any).copies = m.change.set.copies;
      return (post as any).call(globalThis, m, ...rest);
    };
    const lists = { channels: [], categories: [], roles: [], members: [], webhooks: [], bans: [], invited: [], automod: [] };
    const community = { ...lists, name: "Book club", permissions: "2", replicaServers: ["one.example"], revealingInvites: 0 };
    const view = { member: true, community, me: "me", hiding: false };
    const c = inside.conns.get(home);
    c.session = new Proxy(c.session, { get: (s, name) => (name === "view" ? () => JSON.stringify(view) : s[name]) });
    c.screen.view = view;
    for (const [host, copies] of [[home, false], ["one.example", true]]) inside.communityCards.set(host, { at: Date.now(), copies });
  }, HOME);
  await ask(app, { op: "viewing", place: HOME, channel: 5, visible: true });
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).copies)).toMatchObject({ named: ["one.example"], network: [], moveTo: [] });
});

test("a move says while the new server can't be reached, and stops saying it once moved", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const NEW = "there.example";
  await app.worker.evaluate(
    ([home, to]) => {
      const { inside } = globalThis as any;
      // What the page is told of moves that wait.
      const post = globalThis.postMessage;
      globalThis.postMessage = (m: any, ...rest: any[]) => {
        if (m?.type === "screen" && m.change?.set && "moveWaits" in m.change.set) (globalThis as any).waits = m.change.set.moveWaits;
        return (post as any).call(globalThis, m, ...rest);
      };
      const lists = { channels: [], categories: [], roles: [], members: [], webhooks: [], bans: [], invited: [], automod: [] };
      const community = { ...lists, name: "Book club", permissions: "2", replicaServers: [to], revealingInvites: 0 };
      const view = { member: true, community, me: "me", hiding: false };
      const c = inside.conns.get(home);
      const own: Record<string, unknown> = {
        view: () => JSON.stringify(view),
        root_hash: () => "root",
        move_hub: (...asked: unknown[]) => ((globalThis as any).moved = asked.slice(0, 2)),
      };
      c.session = new Proxy(c.session, { get: (s, name) => own[name as string] ?? s[name] });
      c.screen.view = view;
      for (const host of [home, to]) inside.communityCards.set(host, { at: Date.now(), copies: true });
      void inside.serve({ op: "moveCommunity", to });
    },
    [HOME, NEW] as const,
  );
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const waits = () => app.worker.evaluate(() => (globalThis as any).waits ?? null);
  // Nothing is said while the new server is still being reached.
  expect(await waits()).toEqual(null);
  await app.worker.evaluate(
    (to) => (globalThis as any).sockets.findLast((s: any) => s.host === to).onclose({ code: 1006, reason: "" }),
    NEW,
  );
  await expect.poll(waits).toEqual({ [NEW]: `${NEW} can't be reached right now. Trying again…` });
  // Reached again after its wait, nothing is said, and the move goes on.
  await expect.poll(() => connections(app, NEW)).toBe(2);
  await says(app, NEW, { space: "", events: [{ type: "signedIn", member: false }] });
  await expect.poll(waits).toEqual({});
  await says(app, NEW, { space: "", events: [{ type: "replicaRefused", from: HOME, space: "0", message: "No copy here." }] });
});

test("a connection that has sent nothing for a minute asks its server something, once a minute", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  // The worker's clock, moved on by `later` from the sign-in.
  const at = (later: number) =>
    app.worker.evaluate(
      ([home, later]) => {
        const g = globalThis as any;
        g.from ??= g.inside.conns.get(home).signedInAt;
        Date.now = () => g.from + later;
        g.sockets.findLast((s: any) => s.host === home).readyState = 1;
        g.inside.keepOpen();
        return (g.keptOpen ?? []).length;
      },
      [HOME, later] as const,
    );
  expect(await at(59_000)).toBe(0);
  expect(await at(60_000)).toBe(1);
  // Not again until another minute has passed without a frame.
  expect(await at(119_000)).toBe(1);
  expect(await at(120_000)).toBe(2);
});

test("a new message notifies and counts as unread on a device whose clock is ten minutes fast", async ({ context }) => {
  await device(context, false, {
    notify: { on: true, text: true, levels: {}, push: null, tokens: {} },
    conversations: [{ conversation: ROOM, host: HOME, space: "7", kind: "direct", name: "Bea", root: "root 7", addedAt: 1 }],
  });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const { postMessage: tell } = globalThis;
    globalThis.postMessage = ((m: any, ...more: []) => (m?.type === "notify" && ((globalThis as any).notified ??= []).push(m.body), tell(m, ...more))) as typeof tell;
    // As where this device just came into the conversation.
    delete (globalThis as any).inside.saved().read;
  });
  const now = ago(0) - 600;
  await says(app, HOME, { space: "7", clock: { serverAhead: -600 } });
  await says(app, HOME, { space: "7", events: [message(1, "written before", { serverTime: now - 300 }), message(2, "just now", { serverTime: now + 60 })] });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).notified ?? [])).toEqual(["just now"]);
  await expect.poll(() => app.worker.evaluate((room) => (globalThis as any).inside.homeScreen().conversations.find((c: any) => c.key === room)?.count, ROOM)).toBe(1);
});

test("the page is told of a deleted message that is only on this device's disk, as a search may show it", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "7", events: [message(1, "far back"), message(2, "also far back"), message(3, "the last")] });
  await expect.poll(async () => (await keeps(app)).length).toBe(3);
  await app.worker.evaluate((room) => {
    const { messages } = (globalThis as any).inside.sessionOf(room).screen;
    messages[1] = messages[1].filter((m: any) => m.id === 3);
  }, ROOM);
  // The second isn't theirs by its ref, and stays until a moderator deletes it.
  const deleted = (id: number, target: number, ref: string) => message(id, "", { deletion: { target }, targetRef: ref });
  await says(app, HOME, { space: "7", events: [deleted(4, 1, "r1"), deleted(5, 2, "another"), deleted(6, 3, "r3")] });
  await expect.poll(() => told(app)).toEqual([1, 3]);
  expect((await keeps(app)).filter(Boolean)).toEqual(["also far back"]);
  expect(await app.worker.evaluate(() => (globalThis as any).told.length)).toBe(2);
  await says(app, HOME, { space: "7", events: [{ type: "deleted", channel: 1, id: 2 }] });
  await expect.poll(() => told(app)).toEqual([1, 2, 3]);
  expect((await keeps(app)).filter(Boolean)).toEqual([]);
});

test("a notification never has the words of a message that disappears", async ({ context }) => {
  await device(context, false, {
    notify: { on: true, text: true, levels: {}, push: null, tokens: {} },
    conversations: [{ conversation: ROOM, host: HOME, space: "7", kind: "direct", name: "Bea", root: "root 7", addedAt: 1 }],
  });
  const app = await tab(context);
  await app.worker.evaluate((room) => {
    const { postMessage: tell } = globalThis;
    globalThis.postMessage = ((m: any, ...more: []) => (m?.type === "notify" && ((globalThis as any).notified ??= []).push(m.body), tell(m, ...more))) as typeof tell;
    (globalThis as any).inside.sessionOf(room).session.mentions_me = (_: number, __: string, text: string) => text.includes("@you");
  }, ROOM);
  const serverTime = ago(0);
  const goes = { serverTime, disappearsAfter: 3600 };
  await says(app, HOME, {
    space: "7",
    events: [
      message(1, "stays", { serverTime }),
      message(2, "goes", goes),
      message(3, "stays, @you", { serverTime }),
      message(4, "goes, @you", goes),
      message(5, "goes, put right @you", { ...goes, edit: { target: 2 }, targetRef: "r2" }),
      message(6, "the last", { serverTime }),
    ],
  });
  await expect
    .poll(() => app.worker.evaluate(() => (globalThis as any).notified ?? []))
    .toEqual(["stays", "New message", "stays, @you", "Mentioned you", "the last"]);
});

test("a connection whose server no longer answers is closed and made again", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const asks = (answered: boolean) =>
    app.worker.evaluate(
      async ([home, answered]) => {
        const g = globalThis as any;
        const socket = g.sockets.findLast((s: any) => s.host === home);
        socket.readyState = 1;
        // The waits for an answer, over at once.
        const { setTimeout: wait } = g;
        const waits: (() => void)[] = [];
        g.setTimeout = (act: () => void, ms: number) => (ms === 160_000 ? waits.push(act) : wait(act, ms));
        const c = g.inside.conns.get(home);
        c.sentAt = c.signedInAt = Date.now() - 61_000;
        g.inside.keepOpen();
        await new Promise((done) => wait(done, 100));
        if (answered) socket.onmessage({ data: new TextEncoder().encode(JSON.stringify([])).buffer });
        for (const over of waits) over();
        g.setTimeout = wait;
        return { waited: waits.length, closed: socket.closed === true };
      },
      [HOME, answered] as const,
    );
  expect(await asks(true)).toEqual({ waited: 1, closed: false });
  expect(await asks(false)).toEqual({ waited: 1, closed: true });
});

test("a call that is back asks at once whether its server still answers, on what may be another network", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const tells = (back: boolean) =>
    app.worker.evaluate(
      async ([home, back]) => {
        const g = globalThis as any;
        const socket = g.sockets.findLast((s: any) => s.host === home);
        socket.readyState = 1;
        const { setTimeout: wait } = g;
        const waits: (() => void)[] = [];
        g.setTimeout = (act: () => void, ms: number) => (ms === 4_000 ? waits.push(act) : wait(act, ms));
        g.inside.conns.get(home).session.call_room = () => {};
        await g.inside.serve({ op: "callRoom", where: home, channel: 1, devices: [], back });
        await new Promise((done) => wait(done, 100));
        for (const over of waits) over();
        g.setTimeout = wait;
        return { waited: waits.length, closed: socket.closed === true };
      },
      [HOME, back] as const,
    );
  expect(await tells(false)).toEqual({ waited: 0, closed: false });
  expect(await tells(true)).toEqual({ waited: 1, closed: true });
});

test("a call that is back hurries only its own connection, not one with much on its way, and not twice in a row", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const seen = await app.worker.evaluate(async (home) => {
    const g = globalThis as any;
    const own = g.inside.conns.get(home);
    // Another server's connection, as this one's but for its name.
    const other = { ...own, host: "other.example", socket: { readyState: 1, bufferedAmount: 0, send() {}, close() {} }, spaces: new Map() };
    const { setTimeout: wait } = g;
    let waits: [number, () => void][] = [];
    g.setTimeout = (act: () => void, ms: number) => (ms >= 4_000 ? waits.push([ms, act]) : wait(act, ms));
    own.session.call_room = () => {};
    let much = false;
    own.session.awaits_much = () => much;
    /// How long each is given; `dies`: the call's own says nothing.
    const back = async (dies: boolean) => {
      waits = [];
      own.socket.readyState = 1;
      await g.inside.serve({ op: "callRoom", where: home, channel: 1, devices: [], back: true });
      await new Promise((done) => wait(done, 50));
      const given = waits.map(([ms]) => ms);
      const { socket } = own;
      if (!dies) own.heard += 1;
      for (const [, act] of waits) act();
      await new Promise((done) => wait(done, 50));
      own.socket = socket;
      own.signedIn = true;
      return given;
    };
    const seen: Record<string, number[]> = {};
    g.inside.conns.set("other.example", other);
    seen.both = await back(false);
    g.inside.conns.delete("other.example");
    seen.dead = await back(true);
    seen.again = await back(true);
    seen.thrice = await back(false);
    seen.answered = await back(false);
    much = true;
    seen.much = await back(true);
    seen.muchAgain = await back(true);
    seen.muchStill = await back(true);
    seen.muchLast = await back(false);
    g.setTimeout = wait;
    return seen;
  }, HOME);
  expect(seen).toEqual({
    both: [4_000, 10_000],
    dead: [4_000],
    again: [10_000],
    thrice: [30_000],
    answered: [4_000],
    much: [10_000],
    muchAgain: [30_000],
    muchStill: [90_000],
    muchLast: [160_000],
  });
});

test("a call that is back has a connection that waits, or was begun before, made at once", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await expect.poll(() => connections(app, HOME)).toBe(1);
  const back = (drops: boolean) =>
    app.worker.evaluate(
      async ([home, drops]) => {
        const g = globalThis as any;
        const c = g.inside.conns.get(home);
        c.session.call_room = () => {};
        c.backoff = 30_000;
        if (drops) c.socket.onclose({ code: 1006, reason: "" });
        await new Promise((done) => setTimeout(done, 300));
        await g.inside.serve({ op: "callRoom", where: home, channel: 1, devices: [], back: true });
      },
      [HOME, drops] as const,
    );
  await back(true);
  await expect.poll(() => connections(app, HOME)).toBe(2);
  // That one is still being made.
  await back(false);
  await expect.poll(() => connections(app, HOME), { timeout: 5_000 }).toBe(3);
});

test("a connection that still sends what waits isn't taken for a dead one", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const closed = await app.worker.evaluate(async (home) => {
    const g = globalThis as any;
    const socket = g.sockets.findLast((s: any) => s.host === home);
    socket.readyState = 1;
    const { setTimeout: wait } = g;
    const looks: [number, () => void][] = [];
    g.setTimeout = (act: () => void, ms: number) => (ms === 160_000 || ms === 5_000 ? looks.push([ms, act]) : wait(act, ms));
    const c = g.inside.conns.get(home);
    c.sentAt = c.signedInAt = Date.now() - 61_000;
    g.inside.keepOpen();
    await new Promise((done) => wait(done, 100));
    const seen: [number, boolean][] = [];
    for (const left of [8_000_000, 5_000_000, 0, 0]) {
      socket.bufferedAmount = left;
      const [ms, act] = looks.shift()!;
      act();
      seen.push([ms, socket.closed === true]);
    }
    g.setTimeout = wait;
    return seen;
  }, HOME);
  expect(closed).toEqual([[160_000, false], [5_000, false], [5_000, false], [160_000, true]]);
});

test("the network back, a lost connection is made again at once, unless the server asked for a longer wait", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const drop = (code: number, reason: string) =>
    app.worker.evaluate(
      async ([home, code, reason]) => {
        const g = globalThis as any;
        g.inside.conns.get(home).backoff = 30_000;
        g.sockets.findLast((s: any) => s.host === home).onclose({ code, reason });
        await new Promise((done) => setTimeout(done, 300));
      },
      [HOME, code, reason] as const,
    );
  const back = () => app.worker.evaluate(() => void dispatchEvent(new Event("online")));
  await expect.poll(() => connections(app, HOME)).toBe(1);
  await drop(1006, "");
  expect(await connections(app, HOME)).toBe(1);
  await back();
  await expect.poll(() => connections(app, HOME)).toBe(2);
  await drop(1013, "600 seconds");
  await back();
  await app.page.waitForTimeout(300);
  expect(await connections(app, HOME)).toBe(2);
});

test("an app that got a message tells its server so, where this device has a wake set", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await app.worker.evaluate((home) => {
    const g = globalThis as any;
    g.sockets.findLast((s: any) => s.host === home).readyState = 1;
    // These frames are none of the stand-in's.
    const c = g.inside.conns.get(home);
    for (const { session } of [c, ...c.spaces.values()]) session.receive = () => {};
  }, HOME);
  const asked = () => app.worker.evaluate(() => ((globalThis as any).keptOpen ?? []).length);
  const gets = (...frame: number[]) =>
    app.worker.evaluate(
      async ([home, frame]) => {
        const g = globalThis as any;
        // Later than what the app said last.
        await new Promise((done) => setTimeout(done, 5));
        g.sockets.findLast((s: any) => s.host === home).onmessage({ data: Uint8Array.from(frame).buffer });
        await new Promise<void>((done) => g.inside.afterKept(done));
      },
      [HOME, frame] as const,
    );
  // A length of two bytes, then the event's kind (gateway.proto).
  const message = [0x1a, 0x80, 0x01, 0x32, 0x00];
  const presence = [0x1a, 0x02, 0x3a, 0x00];
  const wake = (level: string, room: string | null) =>
    app.worker.evaluate(
      ([home, level, room]) => {
        const c = (globalThis as any).inside.conns.get(home);
        (room ? c.spaces.get(room) : c).wakeAsked = level;
      },
      [HOME, level, room] as const,
    );
  const quiet = async (so: number) => {
    await app.page.waitForTimeout(1500);
    expect(await asked()).toBe(so);
  };
  // No wake is set there.
  await wake("none", null);
  await gets(...message);
  await quiet(0);
  // Set for the community: once for two together, and not for what is no
  // message.
  await wake("mentions", null);
  await gets(...message);
  await gets(...message);
  await quiet(1);
  await gets(0x12, 0x00);
  await gets(...presence);
  await quiet(1);
  // For a conversation alone.
  await wake("none", null);
  await wake("all", ROOM);
  await gets(...message);
  await quiet(2);
  // Not for what comes from another server through this one.
  await gets(0x2a, 0x07, ...message);
  await quiet(2);
  await app.worker.evaluate(([home, room]) => ((globalThis as any).inside.conns.get(home).spaces.get(room).relayed = true), [HOME, ROOM] as const);
  await gets(...message);
  await quiet(2);
});

test("what a community followed at another server says is kept, shown at the next start, and goes when it is due", async ({ context }) => {
  const times = { addedAt: 1, sealedRecovery: "" };
  await device(context, true, {
    list: [{ server: HOME, root: "root", ...times }],
    members: [{ root: "root", seed: "", recovery: "", ...times }],
  });
  const seen = (tab: Tab) =>
    tab.worker.evaluate((home) => ((globalThis as any).inside.conns.get(home).screen.messages[1] ?? []).map((m: any) => m.text), HOME);
  const onDisk = (tab: Tab) =>
    tab.worker.evaluate(async (where) => {
      const { messages } = await (globalThis as any).inside.kept().newest({ where, root: "root 9" }, 50);
      return messages.map((m: any) => m.text);
    }, HOME);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await says(app, HUB, { space: "9", clock: { serverAhead: 0 }, events: [day(1, "over soon", 86_390), message(2, "stays")] });
  expect(await seen(app)).toEqual(["over soon", "stays"]);
  expect(await onDisk(app)).toEqual(["over soon", "stays"]);
  await save(app);
  await app.page.close();
  const next = await tab(context);
  await expect.poll(() => connections(next, HUB)).toBe(1);
  await says(next, HUB, { space: "9", clock: { serverAhead: 0 }, events: [{ type: "changed" }] });
  await expect.poll(() => seen(next)).toEqual(["over soon", "stays"]);
  await later(next, 20);
  expect(await seen(next)).toEqual(["stays"]);
  expect(await onDisk(next)).toEqual(["stays"]);
});

test("what a community followed at another server says is kept, and its threads, pins, commands and reports go there", async ({ context }) => {
  const times = { addedAt: 1, sealedRecovery: "" };
  await device(context, true, {
    list: [{ server: HOME, root: "root", ...times }],
    members: [{ root: "root", seed: "", recovery: "", ...times }],
  });
  const seen = (tab: Tab) =>
    tab.worker.evaluate((home) => ((globalThis as any).inside.conns.get(home).screen.messages[1] ?? []).map((m: any) => m.text), HOME);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await says(app, HUB, { space: "9", events: [message(1, "first"), message(2, "second")] });
  await ask(app, { op: "switch", host: HOME });
  const asked = await app.worker.evaluate(async (home) => {
    const { conns, serve } = (globalThis as any).inside;
    const asked: string[] = [];
    const session = conns.get(home).community.session;
    for (const call of ["load_thread", "set_pins", "send_command", "report", "fetch_reports", "close_report"]) session[call] = () => void asked.push(call);
    await serve({ op: "openThread", channel: 1, root: 1 });
    await serve({ op: "setPins", channel: 1, pins: [] });
    await serve({ op: "command", community: home, channel: 1, bot: "b", name: "n", args: "" });
    await serve({ op: "report", channel: 1, id: 1, reason: "spam", comment: "" });
    await serve({ op: "fetchReports" });
    await serve({ op: "closeReport", id: 1 });
    return asked;
  }, HOME);
  expect(asked).toEqual(["load_thread", "set_pins", "send_command", "report", "fetch_reports", "close_report"]);
  await save(app);
  await app.page.close();
  const next = await tab(context);
  await expect.poll(() => connections(next, HUB)).toBe(1);
  await says(next, HUB, { space: "9", events: [{ type: "changed" }] });
  await expect.poll(() => seen(next)).toEqual(["first", "second"]);
});

test("a file added in a thread stays that thread's, and goes with no message elsewhere", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await says(app, HUB, { space: "9", events: [message(5, "first")] });
  const went = await app.worker.evaluate(async (home) => {
    const { serve, uploadsFor } = (globalThis as any).inside;
    const file = new File([new Uint8Array([0xff, 0xd8, 0xff, 0xfe, 0, 4, 71, 80, 0xff, 0xda, 0, 3, 1, 9, 9, 9, 0xff, 0xd9])], "p.jpg", { type: "image/jpeg" });
    const id = await serve({ op: "attach", community: home, channel: 1, root: 5, file });
    const roots = () => uploadsFor(home).map((u: any) => u.root);
    const added = roots();
    const send = (key: string, thread?: object) =>
      serve({ op: "send", community: home, key, channel: 1, text: "with it", files: [id], ...(thread ? { thread } : {}) }).then(() => "sent", (e: Error) => e.message);
    const elsewhere = [await send("k1"), await send("k2", { id: 6, hash: "h6" })];
    // Made anew with its hidden data, it is the thread's still.
    await serve({ op: "cleanUploads", ids: [id], clean: false });
    return { added, elsewhere, anew: roots(), there: await send("k3", { id: 5, hash: "h5" }) };
  }, HOME);
  expect(went).toMatchObject({ added: [5], elsewhere: Array(2).fill("Those files belong to another conversation."), anew: [5] });
  // It may be on its way to the server still.
  expect(went.there).not.toContain("another conversation");
});

/// The first message of the open thread in the community at home, where it is
/// here; what the page hears of its being gone; and what the engine there was
/// asked: threads, and messages by id.
const openThread = ({ worker }: Tab, root: number) =>
  worker.evaluate(
    ([home, root]) => {
      const { conns, goneThread } = (globalThis as any).inside;
      const c = conns.get(home);
      const { messages, loaded } = c.screen;
      const m = [...(messages[1] ?? []), ...(loaded[1] ?? [])].find((m: any) => m.id === root);
      const { threads, asked } = c.community.session;
      return { text: m?.text ?? null, gone: goneThread(c), threads, asked };
    },
    [HOME, root] as const,
  );

test("a thread open as its engine breaks and starts again is fetched again, though it began long ago", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  const many = Array.from({ length: 60 }, (_, i) => message(i + 1, `message ${i + 1}`));
  await says(app, HUB, { space: "9", events: [...many, { type: "ready", channel: 1 }] });
  await ask(app, { op: "switch", host: HOME });
  await expect
    .poll(() => app.worker.evaluate(async (where) => (await (globalThis as any).inside.kept().newest({ where, root: "root 9" }, 100)).messages.length, HOME))
    .toBe(60);
  await ask(app, { op: "openThread", channel: 1, root: 1 });
  expect(await openThread(app, 1)).toMatchObject({ text: "message 1", gone: null, threads: [1] });
  const before = await connections(app, HUB);
  await says(app, HUB, { space: "9", breaks: "taking" });
  await expect.poll(() => connections(app, HUB)).toBe(before + 1);
  // What this device kept of it shows before the server answers.
  await expect.poll(() => openThread(app, 1)).toMatchObject({ text: "message 1", gone: null });
  await says(app, HUB, { space: "9", events: [{ type: "ready", channel: 1 }] });
  await expect.poll(() => openThread(app, 1)).toMatchObject({ text: "message 1", gone: null, threads: [1] });
  await says(app, HUB, { space: "9", events: [{ type: "deleted", channel: 1, id: 1, sender: "bea", ref: "r1" }] });
  await expect.poll(() => openThread(app, 1)).toMatchObject({ gone: "1:1" });
  // Left, it is looked after no more; another's end doesn't end it.
  await ask(app, { op: "openThread", channel: 1, root: 60 });
  await ask(app, { op: "closeThread", community: HOME, channel: 1, root: 1 });
  const root = () => app.worker.evaluate((home) => (globalThis as any).inside.conns.get(home).thread?.root ?? null, HOME);
  expect(await root()).toBe(60);
  await ask(app, { op: "closeThread", community: HOME, channel: 1, root: 60 });
  expect(await root()).toBeNull();
});

test("a thread whose first message isn't here is asked for, and is gone only once the server twice has none", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await says(app, HUB, { space: "9", events: [message(9, "newest"), { type: "ready", channel: 1 }] });
  await ask(app, { op: "switch", host: HOME });
  const answer = (newest: number | null, ...more: unknown[]) => says(app, HUB, { space: "9", events: [...more, { type: "historyRead", channel: 1, newest }] });
  await ask(app, { op: "openThread", channel: 1, root: 3 });
  await expect.poll(() => openThread(app, 3)).toEqual({ text: null, gone: null, threads: [3], asked: [[3]] });
  // There, though this device can't open it.
  await answer(3);
  await ask(app, { op: "openThread", channel: 1, root: 4 });
  await expect.poll(() => openThread(app, 4)).toEqual({ text: null, gone: null, threads: [3, 4], asked: [[3], [4]] });
  await answer(4, message(4, "from long ago"));
  await expect.poll(() => openThread(app, 4)).toMatchObject({ text: "from long ago", gone: null });
  await ask(app, { op: "openThread", channel: 1, root: 5 });
  await expect.poll(() => openThread(app, 5)).toMatchObject({ asked: [[3], [4], [5]] });
  await answer(null);
  await expect.poll(() => openThread(app, 5)).toMatchObject({ gone: null, asked: [[3], [4], [5], [5]] });
  await answer(null);
  await expect.poll(() => openThread(app, 5)).toMatchObject({ gone: "1:5" });
  // A file that waits in it goes as it is left, and one in another stays.
  const waiting = await app.worker.evaluate(async (home) => {
    const { serve, uploadsFor } = (globalThis as any).inside;
    for (const root of [4, 5]) await serve({ op: "attach", community: home, channel: 1, root, file: new File(["x"], "a.txt", { type: "text/plain" }) });
    const roots = () => uploadsFor(home).map((u: any) => u.root);
    const before = roots();
    await serve({ op: "closeThread", community: home, channel: 1, root: 5 });
    return [before, roots()];
  }, HOME);
  expect(waiting).toEqual([[4, 5], [4]]);
  // Deleted, but its replies keep it in the list: people get back to it, so
  // what waits there stays. Without replies nothing leads there.
  const deleted = (id: number, more: object) => ({ ...message(id, ""), deleted: true, ...more });
  const left = await app.worker.evaluate(
    async ([home, answered, bare, going]) => {
      const { serve, uploadsFor, conns, goneThread } = (globalThis as any).inside;
      const c = conns.get(home);
      const kept: [number, boolean, boolean][] = [];
      for (const m of [answered, bare, going] as any[]) {
        await serve({ op: "openThread", community: home, channel: 1, root: m.id });
        c.screen = { ...c.screen, messages: { ...c.screen.messages, 1: [...c.screen.messages[1], m] } };
        await serve({ op: "attach", community: home, channel: 1, root: m.id, file: new File(["x"], "b.txt", { type: "text/plain" }) });
        const gone = !!goneThread(c);
        await serve({ op: "closeThread", community: home, channel: 1, root: m.id });
        kept.push([m.id, gone, uploadsFor(home).some((u: any) => u.root === m.id)]);
      }
      return kept;
    },
    [HOME, deleted(6, { replies: 2 }), deleted(7, {}), { ...message(8, "mine"), deleting: true }] as const,
  );
  expect(left).toEqual([[6, true, true], [7, true, false], [8, true, true]]);
});

test("a community read from a copy goes back to its server, however often that couldn't be reached", async ({ context }) => {
  const COPY = "copy.example";
  const times = { addedAt: 1, sealedRecovery: "" };
  // Known to its servers by a key of its own, as communities away from home.
  await device(context, true, {
    list: [{ server: HOME, root: "root", ...times }],
    members: [{ root: "root", seed: "", recovery: "", ...times }],
  });
  const app = await tab(context);
  await app.worker.evaluate(
    ([home, copy]) => {
      const lists = { channels: [], categories: [], roles: [], members: [], webhooks: [], bans: [], invited: [], automod: [] };
      const community = { ...lists, name: "Book club", root: "root", permissions: "0", replicaServers: [copy], revealingInvites: 0 };
      const s = (globalThis as any).inside.sessionOf(home);
      s.session.view = () => JSON.stringify({ member: true, community, me: "me", hiding: false });
      s.session.back_to_hub = () => true;
    },
    [HOME, COPY] as const,
  );
  const lost = (host: string) =>
    app.worker.evaluate((from) => (globalThis as any).sockets.findLast((s: any) => s.host === from).onclose({ code: 1006, reason: "" }), host);
  const at = () => app.worker.evaluate((home) => (globalThis as any).inside.sessionOf(home).host, HOME);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: false }] }, { space: "9", events: [{ type: "changed" }] });
  await lost(HUB);
  await expect.poll(() => connections(app, COPY), { timeout: 15_000 }).toBe(1);
  await says(app, COPY, { space: "", events: [{ type: "signedIn", member: false }] });
  await says(app, COPY, { space: "", events: [{ type: "replicaProgress", from: HUB, space: "9", stage: "ready", to: "3" }] });
  expect(await at()).toBe(COPY);
  // Tried again meanwhile, and lost before it signed in.
  const tried = await connections(app, HUB);
  expect(tried).toBeGreaterThan(1);
  await lost(HUB);
  await expect.poll(() => connections(app, HUB), { timeout: 15_000 }).toBe(tried + 1);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: false }] });
  expect(await at()).toBe(HUB);
});

test("a conversation is reached at a server whose own community moved away", async ({ context }) => {
  const OLD = "old.example";
  const snapshot = snapshotOf("9");
  await device(context, false, {
    servers: { [OLD]: { snapshot, intent: null, inviteLink: null, at: { host: HUB, space: "9" } } },
    spaces: { [`${OLD}/7`]: { snapshot, intent: null, invites: [] } },
  });
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  expect(await connections(app, OLD)).toBe(1);
});

/// An invite to the community at the hub, and the member key this account has
/// for it already.
const ROOT_THERE = Buffer.alloc(32, 9).toString("base64url");
const INVITE_THERE = `code.${ROOT_THERE}`;
const MEMBER_THERE = { root: ROOT_THERE, seed: "AA", recovery: "AA", addedAt: 1 };

test("joining is tried again while many join from one network, and ends at once when it is refused", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context, false, { members: [MEMBER_THERE] });
  const app = await tab(context);
  const join = () =>
    app.worker.evaluate(([host, inviteCode]) => {
      const g = globalThis as any;
      g.joined = "waiting";
      g.inside.serve({ op: "join", host, inviteCode }).then(
        () => (g.joined = "in"),
        (e: any) => (g.joined = [e.message, e.code]),
      );
    }, [HUB, INVITE_THERE] as const);
  const joined = () => app.worker.evaluate(() => (globalThis as any).joined);
  const waits = () => app.worker.evaluate((host) => (globalThis as any).inside.conns.get(host)?.screen.joinWaits ?? null, HUB);
  const refused = async (message: string) => {
    await says(app, HUB, { space: "", events: [{ type: "failed", channel: null, message, unsent: null }] });
    await app.worker.evaluate(
      (from) => (globalThis as any).sockets.findLast((s: any) => s.host === from).onclose?.({ code: 1005, reason: "" }),
      HUB,
    );
  };
  const card = (there: boolean) =>
    app.worker.evaluate((ok) => {
      globalThis.fetch = async () => {
        if (!ok) throw new TypeError("away");
        return new Response("card");
      };
    }, there);
  const lost = () =>
    app.worker.evaluate(
      (from) => (globalThis as any).sockets.findLast((s: any) => s.host === from).onclose({ code: 1006, reason: "" }),
      HUB,
    );
  const full = "Too many connections are open from your network. Try again in a moment.";
  await join();
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await refused(full);
  expect(await joined()).toBe("waiting");
  expect(await waits()).toBe("Many people are joining from your network. Trying again…");
  await expect.poll(() => connections(app, HUB), { timeout: 10_000 }).toBe(2);
  // Cancelled: not tried again.
  await refused(full);
  await ask(app, { op: "cancelJoin", host: HUB, inviteCode: INVITE_THERE });
  expect(await waits()).toBe(null);
  // A slow machine may have tried once more before it was cancelled.
  const tried = await connections(app, HUB);
  await app.page.waitForTimeout(3000);
  expect(await connections(app, HUB)).toBe(tried);
  // A refusal that doesn't pass ends it.
  await join();
  await expect.poll(() => connections(app, HUB)).toBe(tried + 1);
  await refused("You're banned from this community.");
  await expect.poll(joined).toEqual(["You're banned from this community.", undefined]);
  // A connection that fails is one refused if the server answers otherwise.
  await card(true);
  await join();
  await expect.poll(() => connections(app, HUB)).toBe(tried + 2);
  await lost();
  await expect.poll(waits).toBe("Many people are joining from your network. Trying again…");
  await expect.poll(() => connections(app, HUB), { timeout: 10_000 }).toBe(tried + 3);
  // Else it's away, and isn't tried again.
  await card(false);
  await lost();
  await expect.poll(joined).toEqual(["hub.example can't be reached right now. Try again later.", "JOIN_WAITED"]);
  // After three minutes it says so.
  await join();
  await expect.poll(() => connections(app, HUB)).toBe(tried + 4);
  await app.worker.evaluate(() => {
    const now = Date.now;
    Date.now = () => now() + 3 * 60_000;
  });
  await refused(full);
  await expect
    .poll(joined)
    .toEqual(["Too many people are joining from your network at the moment. Try again in a few minutes.", "JOIN_WAITED"]);
});

test("a join begun again as the network changed doesn't speak of others joining", async ({ context }) => {
  await device(context, false, { members: [MEMBER_THERE] });
  const app = await tab(context);
  await app.worker.evaluate(([host, inviteCode]) => {
    const g = globalThis as any;
    g.fetch = async () => new Response("card");
    g.inside.serve({ op: "join", host, inviteCode }).catch(() => undefined);
  }, [HUB, INVITE_THERE] as const);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  const closed = await app.worker.evaluate((host) => {
    const g = globalThis as any;
    dispatchEvent(new Event("online"));
    const socket = g.sockets.findLast((s: any) => s.host === host);
    socket.onclose({ code: 1006, reason: "" });
    return socket.closed === true;
  }, HUB);
  expect(closed).toBe(true);
  await expect.poll(() => connections(app, HUB), { timeout: 10_000 }).toBe(2);
  expect(await app.worker.evaluate((host) => (globalThis as any).inside.conns.get(host).screen.joinWaits ?? null, HUB)).toBe(null);
  // Nor once its time went by asleep.
  await app.worker.evaluate((host) => {
    const g = globalThis as any;
    g.inside.conns.get(host).joining.reject = ((reject) => (e: any) => {
      g.ended = e.message;
      reject(e);
    })(g.inside.conns.get(host).joining.reject);
    const now = Date.now;
    Date.now = () => now() + 3 * 60_000;
    dispatchEvent(new Event("online"));
    g.sockets.findLast((s: any) => s.host === host).onclose({ code: 1006, reason: "" });
  }, HUB);
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).ended)).toBe("hub.example can't be reached right now. Try again later.");
});

test("a join closed for those signing in from everywhere says the server is busy, not that many join from the network", async ({
  context,
}) => {
  test.setTimeout(60_000);
  await device(context, false, { members: [MEMBER_THERE] });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    globalThis.fetch = async () => {
      throw new TypeError("away");
    };
  });
  await app.worker.evaluate(([host, inviteCode]) => {
    const g = globalThis as any;
    g.joined = "waiting";
    g.inside.serve({ op: "join", host, inviteCode }).then(
      () => (g.joined = "in"),
      (e: any) => (g.joined = [e.message, e.code]),
    );
  }, [HUB, INVITE_THERE] as const);
  const joined = () => app.worker.evaluate(() => (globalThis as any).joined);
  const waits = () => app.worker.evaluate((host) => (globalThis as any).inside.conns.get(host)?.screen.joinWaits ?? null, HUB);
  const evicted = () =>
    app.worker.evaluate(
      (from) =>
        (globalThis as any).sockets
          .findLast((s: any) => s.host === from)
          .onclose({ code: 1013, reason: "1 Too many connections are signing in." }),
      HUB,
    );
  await expect.poll(() => connections(app, HUB)).toBe(1);
  // It answered: tried again without asking for its card, which here fails.
  await evicted();
  await expect.poll(waits).toBe("hub.example is busy. Trying again…");
  expect(await joined()).toBe("waiting");
  await expect.poll(() => connections(app, HUB), { timeout: 10_000 }).toBe(2);
  await app.worker.evaluate(() => {
    const now = Date.now;
    Date.now = () => now() + 3 * 60_000;
  });
  await evicted();
  await expect.poll(joined).toEqual(["hub.example is busy at the moment. Try again in a few minutes.", "JOIN_WAITED"]);
});

test("a leave whose answer was lost with the connection counts, unless somebody else took them out first", async ({ context }) => {
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } }, list: [{ server: HUB, addedAt: 1 }] });
  const app = await tab(context);
  const leave = (kicked: boolean) =>
    app.worker.evaluate(
      async ([hub, kicked]) => {
        const { inside } = globalThis as any;
        await inside.serve({ op: "switch", host: hub });
        await inside.serve({ op: "leave" }, hub);
        const c = inside.conns.get(hub);
        const view = JSON.parse(c.session.view());
        c.session.view = () => JSON.stringify({ ...view, member: false, removed: true });
        if (kicked) c.session.audit = () => JSON.stringify([{ kind: "kicked", author: "other", target: view.me }]);
      },
      [HUB, kicked] as const,
    );
  const listed = () => app.worker.evaluate((hub) => hub in (globalThis as any).inside.saved().servers, HUB);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
  await leave(true);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: false }] });
  expect(await listed()).toBe(true);
  await leave(false);
  await app.worker.evaluate((hub) => void ((globalThis as any).inside.conns.get(hub).session.audit = () => "[]"), HUB);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: false }] });
  expect(await listed()).toBe(false);
});

const COLLECTING =
  "This server was put back to a backup and is still collecting what changed since. Try again in a few minutes.";

test("a group whose server collects what changed since a backup is joined later, and nobody hears that it is full", async ({ context }) => {
  const group = { conversation: ROOM, host: HOME, space: "7", kind: "group", name: "Far", addedAt: 1 };
  const joins = { snapshot: null, intent: '{"join":{"inviteCode":"AA"}}', invites: [] };
  await device(context, false, { conversations: [group], spaces: { [ROOM]: joins } });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.marks = true;
    g.outOf = ["7"];
    const wait = g.setTimeout;
    g.setTimeout = (act: any, ms = 0, ...more: any[]) => wait(act, ms >= 60_000 && ms <= 61_000 ? ms / 100 : ms, ...more);
  });
  const stands = () => app.worker.evaluate(([home, room]) => (globalThis as any).inside.joiningOf((globalThis as any).inside.conns.get(home).spaces.get(room)), [HOME, ROOM] as const);
  const refused = async () => {
    await says(app, HOME, { space: "7", events: [{ type: "signedIn", member: false }] });
    await app.worker.evaluate((room) => void ((globalThis as any).tried = (globalThis as any).inside.sessionOf(room).session), ROOM);
    await says(app, HOME, { space: "7", events: [{ type: "admissionRefused", message: COLLECTING }] });
  };
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  for (let i = 0; i < 10; i++) {
    await refused();
    expect(await stands()).toBe("waiting");
    await expect
      .poll(() => app.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session !== (globalThis as any).tried, ROOM))
      .toBe(true);
  }
});

test("the first join of the home's own community is tried again while its server collects what changed since a backup", async ({ context }) => {
  const joins = { snapshot: null, intent: '{"join":{"inviteCode":"AA"}}', inviteLink: null };
  await device(context, false, { servers: { [HOME]: joins }, list: [{ server: HOME, addedAt: 1 }] });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.marks = true;
    g.outOf = [""];
    const wait = g.setTimeout;
    g.setTimeout = (act: any, ms = 0, ...more: any[]) => wait(act, ms >= 60_000 && ms <= 61_000 ? ms / 100 : ms, ...more);
  });
  for (let i = 0; i < 3; i++) {
    const tried = await connections(app, HOME);
    await says(app, HOME, { space: "", events: [{ type: "signedIn", member: false }] });
    await says(app, HOME, { space: "", events: [{ type: "admissionRefused", message: COLLECTING }] });
    expect(await notice(app, HOME)).toBe(COLLECTING);
    await expect.poll(() => connections(app, HOME)).toBe(tried + 1);
  }
});

test("an account isn't deleted while a server that collects what changed since a backup can't let it leave", async ({ context }) => {
  const servers = { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } };
  await device(context, false, { token: "a token", servers, list: [{ server: HUB, addedAt: 1 }] });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.marks = true;
    g.documents = { AQ: { recovery: "public of my key" } };
    g.inside.saved().identity = JSON.stringify({ document: "AQ" });
    g.deletes = [];
    g.fetch = async (url: string, init: RequestInit = {}) => {
      if (!url.endsWith("/v1/account/delete")) throw new TypeError("offline");
      g.deletes.push(JSON.parse(String(init.body)).check === true ? "asked" : "deleted");
      return Response.json({});
    };
  });
  const members = [{ id: "me", name: "Bea", owner: false, roles: [] }, { id: "other", name: "Ada", owner: true, roles: [] }];
  await says(app, HUB, { space: "", community: { name: "Quilting", members }, events: [{ type: "signedIn", member: true }] });
  await expect.poll(() => app.worker.evaluate((hub) => (globalThis as any).inside.conns.get(hub).screen.view.community.name, HUB)).toBe("Quilting");
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.answer = null;
    g.inside.serve({ op: "deleteAccount", recovery: "my key", confirmed: [] }).then(
      (done: unknown) => (g.answer = done),
      (e: Error) => (g.answer = e.message),
    );
  });
  const leaves = () => app.worker.evaluate((hub) => (globalThis as any).inside.conns.get(hub).leaving, HUB);
  await expect.poll(leaves).toBe(true);
  await says(app, HUB, { space: "", events: [{ type: "failed", channel: null, message: COLLECTING, unsent: null }] });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).answer), { timeout: 20_000 }).not.toBeNull();
  const answer = await app.worker.evaluate(() => (globalThis as any).answer);
  expect(await app.worker.evaluate(() => (globalThis as any).deletes)).toEqual(["asked"]);
  expect(answer).toContain("isn't deleted yet");
  expect(answer).toContain("Quilting");
  expect(answer).toContain("Try again in a few minutes.");
});

test("leaving a community that can't be reached says so at once, and isn't taken for a leave later", async ({ context }) => {
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } }, list: [{ server: HUB, addedAt: 1 }] });
  const app = await tab(context);
  const told = () => app.worker.evaluate((hub) => (globalThis as any).inside.conns.get(hub).screen.notice, HUB);
  await app.worker.evaluate(async (hub) => {
    const { inside } = globalThis as any;
    await inside.serve({ op: "switch", host: hub });
    await inside.serve({ op: "leave" }, hub);
  }, HUB);
  expect(await told()).toBe("This community can't be reached right now. Try again in a moment.");
  await app.worker.evaluate((hub) => void ((globalThis as any).inside.conns.get(hub).screen.notice = null), HUB);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
  expect(await told()).toBeNull();
});

test("someone removed, for whom the server has no place, isn't tried again and again", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
  const ended = () =>
    app.worker.evaluate(
      (from) =>
        (globalThis as any).sockets
          .findLast((s: any) => s.host === from)
          .onclose({ code: 1013, reason: "0 Too many connections are open from your network." }),
      HUB,
    );
  // A member comes back soon.
  await ended();
  await expect.poll(() => connections(app, HUB), { timeout: 10_000 }).toBe(2);
  await app.worker.evaluate((at) => {
    const { session } = (globalThis as any).inside.sessionOf(at);
    const view = JSON.parse(session.view());
    session.view = () => JSON.stringify({ ...view, member: false, removed: true });
  }, HUB);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: false }] });
  expect(await app.worker.evaluate((at) => (globalThis as any).inside.sessionOf(at).screen.view.removed, HUB)).toBe(true);
  await ended();
  await app.page.waitForTimeout(5000);
  expect(await connections(app, HUB)).toBe(2);
});

test("a community whose server is back before a copy is found goes on there", async ({ context }) => {
  const COPY = "copy.example";
  await device(context, false, { servers: { [HOME]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  await app.worker.evaluate(
    ([home, copy]) => {
      const { session } = (globalThis as any).inside.sessionOf(home);
      const view = JSON.parse(session.view());
      view.community.replicaServers = [copy];
      session.view = () => JSON.stringify(view);
    },
    [HOME, COPY] as const,
  );
  const signedIn = { space: "", events: [{ type: "signedIn", member: true }] };
  const lost = () =>
    app.worker.evaluate((from) => (globalThis as any).sockets.findLast((s: any) => s.host === from).onclose({ code: 1006, reason: "" }), HOME);
  await says(app, HOME, signedIn);
  await lost();
  await expect.poll(() => connections(app, COPY), { timeout: 15_000 }).toBe(1);
  // Back while the copy's server is still being reached: the connection,
  // which only signed in, is made anew for the community.
  const before = await connections(app, HOME);
  // Only the connection's own engine answers its server there: the
  // community's, waiting for a copy, would sign in a second time.
  await app.worker.evaluate((home) => {
    const g = globalThis as any;
    const engine = g.inside.conns.get(home).community.session;
    const receive = engine.receive;
    g.communityHeard = 0;
    engine.receive = (...args: unknown[]) => (g.communityHeard++, receive(...args));
  }, HOME);
  await says(app, HOME, signedIn);
  expect(await app.worker.evaluate(() => (globalThis as any).communityHeard)).toBe(0);
  await expect.poll(() => connections(app, HOME)).toBe(before + 1);
  await says(app, HOME, signedIn);
  // Nothing needs the copy's server now.
  const left = () => app.worker.evaluate((to) => (globalThis as any).sockets.filter((s: any) => s.host === to && !s.closed).length, COPY);
  await expect.poll(left).toBe(0);
  // The next time it is away, a copy is looked for as at first.
  await lost();
  await expect.poll(() => connections(app, COPY), { timeout: 15_000 }).toBe(2);
});

/// A conversation another server hosts, which the home relays.
const FAR = "far.example/7";
/// The app with `FAR` open, relayed, and what it sends its home from then on.
async function relayed(context: BrowserContext) {
  await device(context, false, {
    spaces: { [FAR]: { snapshot: snapshotOf("7"), intent: null, invites: [], replica: { host: HOME, space: "5" } } },
  });
  const app = await tab(context);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: false }] });
  await app.worker.evaluate(() => (globalThis as any).sockets.forEach((s: any) => (s.readyState = 1)));
  const sent = () => app.worker.evaluate((home) => (globalThis as any).sockets.findLast((s: any) => s.host === home).sent ?? [], HOME);
  return { app, sent };
}

test("a call in a conversation relayed through the home goes over the home's connection", async ({ context }) => {
  const { app, sent } = await relayed(context);
  await ask(app, { op: "joinCall", where: FAR, channel: 1 });
  await ask(app, { op: "leaveCall", where: FAR, channel: 1 });
  await expect.poll(sent).toEqual(['{"joins":"7"}', '{"leaves":"7"}']);
});

test("a conversation relayed through the home can name the servers in a network with its own", async ({ context }) => {
  const { app, sent } = await relayed(context);
  await app.worker.evaluate(() => {
    globalThis.fetch = (url) =>
      Promise.resolve(String(url).endsWith("//far.example/v1/network") ? Response.json({ servers: ["peer.example"] }) : new Response(null, { status: 404 }));
  });
  // The first ask reads that server's list; one after it has it.
  await expect(async () => void (await ask(app, { op: "setNetworkCopies", key: FAR, on: true }))).toPass({ timeout: 10_000 });
  expect(await sent()).toContain('{"names":["peer.example"],"drops":[]}');
});

test("a save that fails once doesn't stop later direct conversations from starting", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const start = (full: boolean) =>
    app.worker.evaluate(async (full) => {
      const { inside } = globalThis as any;
      const { save } = inside.saver;
      if (full) inside.saver.save = () => Promise.reject(new DOMException("The quota has been exceeded.", "QuotaExceededError"));
      // No longer a friend, so it is done once that is saved.
      inside.saved().dmsToStart = ["someone"];
      const how = await inside.startDms().then(() => "done", (e: Error) => e.name);
      inside.saver.save = save;
      return [how, inside.saved().dmsToStart];
    }, full);
  expect((await start(true))[0], "whoever asked hears of it").toBe("QuotaExceededError");
  expect(await start(false)).toEqual(["done", []]);
});

test("kept messages open while the home takes requests and answers none, and nothing connects before they end", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "7", events: [message(1, "kept")] });
  await save(one);
  await one.page.close();
  const next = await loaded(context);
  // The home accepts each request; its time is up when the test says so.
  await next.worker.evaluate(() => {
    const limits: AbortController[] = ((globalThis as any).limits = []);
    AbortSignal.timeout = () => {
      const limit = new AbortController();
      limits.push(limit);
      return limit.signal;
    };
    globalThis.fetch = (_, options) =>
      new Promise((_, reject) => options?.signal?.addEventListener("abort", () => reject(new DOMException("too long", "TimeoutError"))));
    const from = performance.now();
    void (globalThis as any).inside.serve({ op: "init" }).then(() => ((globalThis as any).shown = performance.now() - from));
  });
  await expect.poll(() => next.worker.evaluate(() => (globalThis as any).shown), { timeout: 10_000 }).toBeGreaterThan(0);
  // A tunnel, say: what is kept isn't held back for longer than this.
  expect(await next.worker.evaluate(() => (globalThis as any).shown)).toBeLessThan(2_000);
  await expect.poll(() => shows(next)).toEqual(["kept"]);
  expect(await connections(next, HOME)).toBe(0);
  await next.worker.evaluate(() => (globalThis as any).limits.forEach((l: AbortController) => l.abort()));
  await expect.poll(() => connections(next, HOME)).toBe(1);
});

test("what a server says at the start waits until what is kept shows, and not for ever", async ({ context }) => {
  await device(context, false, { conversations: [{ conversation: ROOM, host: HOME, space: "7", kind: "direct", name: "Bea", root: "root 7", addedAt: 1 }] });
  const one = await tab(context);
  await ask(one, { op: "remember", step: "here", place: { conversation: ROOM } });
  await says(one, HOME, { space: "7", events: [message(1, "kept")] });
  await save(one);
  await one.page.close();
  /// Opens the app where what is kept opens only once the test says so, with
  /// a server that says something at once.
  const opens = async () => {
    const next = await loaded(context);
    await next.worker.evaluate(async () => {
      const g = globalThis as any;
      const { decrypt } = SubtleCrypto.prototype;
      const read = new Promise<void>((done) => (g.read = done));
      SubtleCrypto.prototype.decrypt = async function (...of) {
        if (g.sockets.length > 0) await read;
        return decrypt.apply(this, of);
      };
      await g.inside.serve({ op: "init" });
    });
    await expect.poll(() => connections(next, HOME)).toBe(1);
    await says(next, HOME, { space: "7", events: [message(2, "said now")] });
    return next;
  };
  const next = await opens();
  expect(await shows(next)).toEqual([]);
  await next.worker.evaluate(() => (globalThis as any).read());
  await expect.poll(() => shows(next)).toEqual(["kept", "said now"]);
  await next.page.close();
  const stuck = await opens();
  expect(await shows(stuck)).toEqual([]);
  await expect.poll(() => shows(stuck), { timeout: 10_000 }).toEqual(["said now"]);
});

test("the account's own document is read once, not at each change of the screen", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const read = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    const before = g.documentsRead;
    for (let i = 0; i < 20; i++) {
      g.inside.push();
      await new Promise((done) => setTimeout(done));
    }
    return [before > 0, g.documentsRead - before];
  });
  expect(read).toEqual([true, 0]);
});

test("what can be large is read from the home however long it takes, and the rest within a limit", async ({ context }) => {
  await device(context, false, { token: "a session", vaultKey: "a key" });
  const app = await loaded(context);
  await app.worker.evaluate(() => {
    const limited: Record<string, boolean> = ((globalThis as any).limited = {});
    // Those that end at a time whatever arrives, not once nothing does.
    const timed = new WeakSet<AbortSignal>();
    const { timeout } = AbortSignal;
    AbortSignal.timeout = (ms) => {
      const signal = timeout.call(AbortSignal, ms);
      timed.add(signal);
      return signal;
    };
    globalThis.fetch = async (path, options) => {
      limited[String(path)] = !!options?.signal && timed.has(options.signal);
      throw new TypeError("offline");
    };
    return (globalThis as any).inside.serve({ op: "init" });
  });
  const limited = (path: string) => app.worker.evaluate((p) => (globalThis as any).limited[p], path);
  await expect.poll(() => limited("/v1/account/session")).toBe(true);
  await expect.poll(() => limited("/v1/account/vault")).toBe(false);
});

test("a connection on which nothing is said before it is signed in is closed and made again", async ({ context }) => {
  await device(context);
  const app = await loaded(context);
  await app.worker.evaluate(async () => {
    const g = globalThis as any;
    const { setTimeout: wait, clearTimeout: stop } = g;
    const waits = new Map<number, () => void>();
    let next = -1;
    g.setTimeout = (act: () => void, ms: number, ...rest: unknown[]) => (ms === 45_000 ? (waits.set(next, act), next--) : wait(act, ms, ...rest));
    g.clearTimeout = (id: number) => waits.delete(id) || stop(id);
    /// Three quarters of a minute in which nothing came.
    g.quiet = () => {
      const all = [...waits.values()];
      waits.clear();
      for (const over of all) over();
    };
    await g.inside.serve({ op: "init" });
  });
  await expect.poll(() => connections(app, HOME)).toBe(1);
  await app.worker.evaluate(() => (globalThis as any).quiet());
  expect(await closed(app)).toBe(1);
  // The browser says nothing of its end, as it waits for the other side.
  await expect.poll(() => connections(app, HOME)).toBe(2);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await app.worker.evaluate(() => (globalThis as any).quiet());
  expect(await closed(app)).toBe(1);
});

for (const [what, made] of [["found dead", true], ["still being made as the network changes", false]] as const)
  test(`a connection ${what} is made again before the browser says it ended, and brings nothing any more`, async ({ context }) => {
    await device(context);
    const app = await tab(context);
    await expect.poll(() => connections(app, HOME)).toBe(1);
    if (made) await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
    await app.worker.evaluate(
      ([home, made]) => {
        const g = globalThis as any;
        const wait = g.setTimeout;
        g.setTimeout = (act: () => void, ms: number, ...rest: unknown[]) => wait(act, ms === 10_000 ? 0 : ms, ...rest);
        g.old = g.sockets.findLast((s: any) => s.host === home);
        g.old.readyState = made ? 1 : 0;
        dispatchEvent(new Event("online"));
      },
      [HOME, made] as const,
    );
    // Its close is never told of.
    await expect.poll(() => connections(app, HOME)).toBe(2);
    expect(await closed(app)).toBe(1);
    await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
    await app.worker.evaluate((late) => {
      const { old } = globalThis as any;
      old.onmessage({ data: new TextEncoder().encode(late).buffer });
      old.onclose({ code: 1006, reason: "" });
    }, JSON.stringify([{ space: "7", events: [message(9, "too late")] }]));
    await says(app, HOME, { space: "7", events: [message(1, "in time")] });
    await expect.poll(() => shows(app)).toEqual(["in time"]);
    await app.page.waitForTimeout(2_000);
    expect(await connections(app, HOME)).toBe(2);
  });

test("a connection that died is noticed though its person goes on writing, and by a clock that was put back too", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const asked = (later: number, sent: number) =>
    app.worker.evaluate(
      ([home, later, sent]) => {
        const g = globalThis as any;
        const c = g.inside.conns.get(home);
        g.from ??= c.signedInAt;
        Date.now = () => g.from + later;
        c.sentAt = g.from + sent;
        g.sockets.findLast((s: any) => s.host === home).readyState = 1;
        g.inside.keepOpen();
        return (g.keptOpen ?? []).length;
      },
      [HOME, later, sent] as const,
    );
  expect(await asked(59_000, 58_000)).toBe(0);
  expect(await asked(61_000, 60_500)).toBe(1);
  // Once, while the answer may still come.
  expect(await asked(70_000, 69_000)).toBe(1);
  // Sent by a clock an hour ahead of what it is now.
  expect(await asked(140_000, 3_600_000)).toBe(2);
});

test("a message posted without a session goes again where no answer comes", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const limited = await app.worker.evaluate(async (home) => {
    const g = globalThis as any;
    let limit: AbortSignal | undefined;
    g.fetch = (url: string, init: RequestInit) =>
      String(url).endsWith("/v1/sealed")
        ? new Promise((_, lost) => {
            limit = init.signal!;
            // Its time is over at once.
            if (limit) lost(new DOMException("over", "TimeoutError"));
          })
        : Promise.reject(new TypeError("offline"));
    const socket = g.sockets.findLast((s: any) => s.host === home);
    socket.readyState = 1;
    const say = (part: unknown) => socket.onmessage({ data: new TextEncoder().encode(JSON.stringify([part])).buffer });
    say({ space: "", events: [{ type: "signedIn", member: true }] });
    say({ space: "", posts: 1 });
    await new Promise((done) => setTimeout(done, 300));
    return [!!limit, g.unposted ?? 0];
  }, HOME);
  expect(limited).toEqual([true, 1]);
});

test("a save that fails and that nobody waits for is no error that nothing catches", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const lost = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    const lost: string[] = [];
    g.addEventListener("unhandledrejection", (e: PromiseRejectionEvent) => lost.push(String(e.reason)));
    g.inside.store().save = () => Promise.reject(new DOMException("closing", "UnknownError"));
    g.inside.enqueue("cy@here.example", "cc", { kind: "nothing" });
    await g.inside.saver.settled();
    const history = g.inside.kept();
    history.run = () => Promise.reject(new DOMException("closing", "UnknownError"));
    history.forget("nowhere.example");
    await new Promise((over) => setTimeout(over, 200));
    return lost;
  });
  expect(lost).toEqual([]);
});

test("what nobody waits for as the storage fails is no error that nothing catches, and the person is told", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.lost = [];
    // After the app's own, which may have taken it.
    g.addEventListener("unhandledrejection", (e: PromiseRejectionEvent) => e.defaultPrevented || g.lost.push(String(e.reason)));
  });
  const failed = () => app.worker.evaluate(() => [(globalThis as any).lost, (globalThis as any).inside.accountWarning()]);
  const [, before] = await failed();
  const unawaited = () =>
    app.worker.evaluate((where) => {
      const { kept } = (globalThis as any).inside;
      void (async () => {
        await kept().count({ where, root: "root" }, 1, 9);
      })();
    }, ROOM);
  // Only a read fails: the app goes on, as storing works.
  await app.worker.evaluate(async () => {
    const { kept, saver } = (globalThis as any).inside;
    kept().count = () => Promise.reject(new DOMException("closing", "UnknownError"));
    void (async () => {
      await kept().count();
    })();
    await new Promise((over) => setTimeout(over, 500));
    await saver.settled();
    delete kept().count;
  });
  expect(await failed()).toEqual([[], before]);
  // What was aborted while storing works isn't the storage's: it isn't hidden.
  // Counted, as each engine words it otherwise.
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.wrong = 0;
    g.addEventListener("error", (e: ErrorEvent) => {
      e.preventDefault();
      g.wrong++;
    });
    void Promise.reject(new DOMException("given up", "AbortError"));
  });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).wrong)).toBe(1);
  // The browser deleted it all, and a read is the first to find out.
  await app.worker.evaluate(() => {
    const { transaction } = IDBDatabase.prototype;
    IDBDatabase.prototype.transaction = function (...args) {
      this.close();
      return transaction.apply(this, args);
    };
    const { open } = IDBFactory.prototype;
    IDBFactory.prototype.open = function (name, version) {
      return open.call(this, `no longer ${name}`, version);
    };
  });
  await unawaited();
  await expect.poll(failed).toEqual([[], expect.stringContaining("What the app stored on this device was deleted, so nothing is sent or received.")]);
});

test("signing out again after its deletion failed deletes the account", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await one.worker.evaluate(() => {
    const { delete: remove } = IDBObjectStore.prototype;
    // All of them: which comes first isn't the same in every browser.
    IDBObjectStore.prototype.delete = function () {
      throw new DOMException("The disk is busy.", "UnknownError");
    };
    Object.assign(globalThis, { heal: () => (IDBObjectStore.prototype.delete = remove) });
  });
  const out = { op: "signOutHere", anyway: true };
  await expect(ask(one, out)).rejects.toThrow();
  await one.worker.evaluate(() => void (globalThis as any).heal());
  await ask(one, out);
  await one.page.close();
  const next = await loaded(context);
  expect(await next.worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }))).toEqual({ account: false, fresh: false });
});

test("the home in between asks the person once the account is back at the home it came from", async ({ context }) => {
  const cameFrom = { host: HUB, name: "ada" };
  await device(context, false, { cameFrom, servers: { [HUB]: { snapshot: snapshotOf("0"), intent: null, inviteLink: null } } });
  const app = await loaded(context);
  const back = (address: string, text: string) =>
    app.worker.evaluate(
      async ([hub, address, text]) => {
        const g = globalThis as any;
        const [bytes, me] = [Uint8Array.from(atob(text), (c) => c.charCodeAt(0)), { devices: [{ device: "device", label: "", issuedAt: 1 }] }];
        g.documents = { "": { ...me, address: "ada@here.example" }, [text]: { ...me, address, version: 3 } };
        g.asked = [];
        g.fetch = async (url: string) => {
          g.asked.push(String(url));
          return String(url).includes(`${hub}/.well-known/moose/id/ada`) ? new Response(bytes) : Promise.reject(new TypeError("offline"));
        };
        if (!g.inside.saved()) await g.inside.serve({ op: "init" });
        g.intervals.find(([act]: [() => void]) => String(act).includes("lookBack"))[0]();
        await new Promise((done) => setTimeout(done, 300));
        return g.inside.saved().heardMove ?? null;
      },
      [HUB, address, text] as const,
    );
  // It speaks for itself only.
  expect(await back("ada@elsewhere.example", "AQID")).toBe(null);
  expect(await back(`ada@${HUB}`, "BAUG")).toBe("BAUG");
});

test("the home an account came from is known on a device that signs in later", async ({ context }) => {
  const signsIn = async (cameFrom: unknown) => {
    const app = await loaded(context);
    const known = await app.worker.evaluate(async (cameFrom) => {
      const g = globalThis as any;
      await g.inside.serve({ op: "init" });
      g.documents = { "": { address: `ada@${location.hostname}`, devices: [{ device: "device", label: "", issuedAt: 1 }] } };
      const held = { identitySeed: "seed", document: "", list: [], friends: [], conversations: [], cameFrom };
      const items = g.inside.sealedLists("a vault key", held, "a seed").map((i: object) => ({ version: 1, ...i }));
      await g.inside.signInWith({ token: "t", name: "ada" }, { deviceSeed: "s", deviceKey: "device", certificate: "c", certified: "ada" }, "a vault key", items, { anyway: true });
      return g.inside.saved().cameFrom ?? null;
    }, cameFrom);
    await ask(app, { op: "signOutHere", anyway: true });
    await app.page.close();
    return known;
  };
  expect(await signsIn({ host: HUB, name: "ada" })).toEqual({ host: HUB, name: "ada" });
  expect(await signsIn(undefined)).toBe(null);
  expect(await signsIn({ host: 5 })).toBe(null);
});

test("what was written to rid the files of an old key goes though there is no room to write it again", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const filler = (add: boolean) =>
    app.worker.evaluate(
      (add) =>
        new Promise<number>((done) => {
          const asked = indexedDB.open("moose");
          asked.onsuccess = () => {
            const kv = asked.result.transaction("kv", "readwrite").objectStore("kv");
            if (add) kv.put(new Uint8Array(9), "traces/filler/0");
            const count = kv.count(IDBKeyRange.bound("traces/filler/", "traces/filler/~"));
            count.onsuccess = () => (asked.result.close(), done(count.result));
          };
        }),
      add,
    );
  expect(await filler(true)).toBe(1);
  await app.worker.evaluate(() => {
    const { inside } = globalThis as any;
    inside.store().hasTraces = async () => true;
    void inside.wipeTraces();
  });
  await expect.poll(() => filler(false)).toBe(0);
});

for (const [what, said, more, goes] of [
  ["the account it was made for", {}, {}, "on"],
  ["another account than the one it was made for", { identity: "another" }, {}, "made for another account"],
  ["another than the one it was made for, which the person takes", { identity: "another" }, { anyway: true }, "on"],
  ["one that nobody with the key named", { forged: true }, {}, "wasn't written with your recovery key"],
  ["one that nobody with the key named, which the person takes", { forged: true }, { anyway: true }, "on"],
  ["one that nobody with the key named, which friends know", { forged: true }, { identity: "device" }, "on"],
  ["another than the one friends know", { forged: true }, { identity: "other", anyway: true }, "another account than the one your friends know"],
  ["one nothing names, with another warning taken", null, { anyway: "another warning" }, "UNCONFIRMED"],
  ["one nothing names", null, {}, "UNCONFIRMED"],
  ["one nothing names, which the person takes", null, { anyway: true }, "on"],
  ["one an earlier recovery key named", { by: "key before" }, {}, "UNCONFIRMED"],
  ["one named for another server", { home: "b.example" }, {}, "UNCONFIRMED"],
  ["one of another name", { name: "bob" }, {}, "UNCONFIRMED"],
] as const) {
  test(`a recovery key given ${what} ${goes === "on" ? "sets a password" : "sets nothing"}`, async ({ context }) => {
    const app = await tab(context);
    const after = await app.worker.evaluate(
      async ([said, more]) => {
        const g = globalThis as any;
        const sealed = (of: unknown) => btoa(JSON.stringify(of)).replace(/=+$/, "").replaceAll("+", "-").replaceAll("/", "_");
        const items = [
          { item: "wrap/recovery", ciphertext: "AAAA", version: 1 },
          { item: "identity", ciphertext: sealed(JSON.stringify({ identitySeed: "seed", document: "" })), version: 1 },
          ...(said ? [{ item: "wrap/recovery/identity", ciphertext: sealed({ by: "key one", home: location.hostname, name: "ada", identity: "device", number: 1, ...said }), version: 1 }] : []),
        ];
        const asked: string[] = [];
        g.fetch = async (url: string, init: RequestInit = {}) => {
          const { pathname } = new URL(url, "http://home.example");
          asked.push(pathname);
          if (pathname.endsWith("/recovery/login/start")) return Response.json({ ceremony: "c", challenge: "AA" });
          if (pathname.endsWith("/recovery/login/finish")) return Response.json({ token: "t", name: "ada" });
          if (pathname === "/v1/account/vault" && init.method === "GET") return Response.json({ items });
          return Response.json({ message: "closed" }, { status: 503 });
        };
        const { identity, anyway } = more as { identity?: string; anyway?: string | true };
        const signIn = (warned?: string) => g.inside.signInRecovery("ada", "key one", "correct horse battery staple", undefined, identity, warned);
        const why = await signIn(anyway === true ? undefined : anyway)
          .catch((e: any) => {
            if (anyway === true && e.code === "UNCONFIRMED") return signIn(e.message);
            throw e;
          })
          .then(
            () => "signed in",
            (e: any) => `${e.code ?? ""} ${e.message}`,
          );
        return { why, sets: asked.includes("/v1/account/password/change/start") };
      },
      [said, more] as const,
    );
    expect(after.sets).toBe(goes === "on");
    if (goes !== "on") expect(after.why).toContain(goes);
  });
}

test("a mistyped recovery key is said to be none, and asks the server nothing", async ({ context }) => {
  const app = await tab(context);
  const after = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    let asked = 0;
    g.fetch = async () => (asked++, Response.json({}, { status: 503 }));
    const why = await g.inside.signInRecovery("ada", "key ?ne", "correct horse battery staple").catch((e: Error) => e.message);
    return { why, asked };
  });
  expect(after).toEqual({ why: "That isn't a recovery key. Check it for a missing or mistyped character.", asked: 0 });
});

for (const [what, said, asks] of [
  ["its own word", {}, false],
  ["nothing", null, true],
  ["a word nobody with the key gave", { forged: true }, true],
  ["another account's word", { identity: "another" }, true],
  ["another server's word", { home: "b.example" }, true],
  ["another name's word", { name: "bob" }, true],
] as const) {
  test(`a device not shown whose account it is ${asks ? "asks" : "doesn't ask"} once the recovery key is typed, with ${what} there`, async ({ context }) => {
    const app = await amongFriends(context, { friends: [], accountUnsure: true }, {});
    const after = await app.worker.evaluate(async (said) => {
      const g = globalThis as any;
      const { serve, saved, lockToRecovery } = g.inside;
      g.documents = { AQ: { recovery: "public of key one" } };
      saved().identity = JSON.stringify({ document: "AQ" });
      const text = btoa(JSON.stringify({ by: "key one", home: location.hostname, name: "ada", identity: "me", number: 1, ...said }));
      const items = [
        { item: "wrap/recovery", ciphertext: "AAAA", version: 1 },
        { item: "identity", ciphertext: btoa(JSON.stringify("{}")).replace(/=+$/, ""), version: 1 },
        ...(said ? [{ item: "wrap/recovery/identity", ciphertext: text.replace(/=+$/, "").replaceAll("+", "-").replaceAll("/", "_"), version: 1 }] : []),
      ];
      const { fetch } = g;
      let wrote = 0;
      g.fetch = async (url: string, init: RequestInit = {}) => {
        if (String(url).includes("/id/")) return new Response(new Uint8Array([1]));
        if (String(url).endsWith("/v1/account/vault")) return Response.json({ items });
        if (String(url).endsWith("/wrap/recovery/identity")) wrote++;
        return fetch(url, init);
      };
      // Not while it is being typed, nor by another key.
      const early = [await serve({ op: "askCompared", recovery: "key ?" }), await serve({ op: "askCompared", recovery: "key other" })];
      const marked = saved().accountUnsure;
      const asks = await serve({ op: "askCompared", recovery: "key one" });
      // "Check…" looks for itself, and says it too.
      saved().accountUnsure = true;
      const checked = await serve({ op: "checkRecovery", recovery: "key one" });
      await lockToRecovery("key one");
      return { early, marked, asks, checked, still: !!saved().accountUnsure, wrote };
    }, said);
    expect(after).toEqual({ early: [false, false], marked: true, asks, checked: asks, still: asks, wrote: 0 });
  });
}

test("a vault that never comes holds up neither a move nor what the recovery key does", async ({ context }) => {
  const app = await amongFriends(context, { friends: [], accountUnsure: true }, {});
  const after = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    const { serve, saved, saidForMove } = g.inside;
    const devices = [{ device: "device", label: "", issuedAt: 1 }];
    g.documents = { AQ: { recovery: "public of key one", devices }, BQ: { recovery: "public of key fresh", version: 2, devices } };
    saved().identity = JSON.stringify({ document: "AQ" });
    // Time runs fifty times as fast.
    const { fetch, setTimeout: later } = g;
    const limit = AbortSignal.timeout.bind(AbortSignal);
    g.setTimeout = (run: () => void, ms = 0, ...more: unknown[]) => later(run, ms / 50, ...more);
    AbortSignal.timeout = (ms) => limit(ms / 50);
    let silent = "/v1/account/vault";
    let asked = 0;
    g.fetch = async (url: string, init: RequestInit = {}) => {
      if (String(url).includes("/id/")) return new Response(new Uint8Array([1]));
      if (!String(url).endsWith(silent)) return fetch(url, init);
      asked++;
      return new Promise((_, stop) => init.signal?.addEventListener("abort", () => stop(new DOMException("too late", "TimeoutError"))));
    };
    const does = (request: object) =>
      Promise.race([
        serve(request).then(
          (answer: unknown) => answer,
          (e: Error) => e.message,
        ),
        new Promise((done) => later(done, 8000, "still waits")),
      ]);
    const move = { op: "moveAllow", host: "new.example", way: { recovery: "key one" } };
    const moved = [await does(move), saidForMove()];
    const looked = asked > 0;
    silent = "/.well-known/moose/server";
    const left = [await does(move), saidForMove()];
    silent = "/v1/account/vault";
    const password = "correct horse battery staple";
    return {
      moved,
      looked,
      left,
      checked: await does({ op: "checkRecovery", recovery: "key one" }),
      password: await does({ op: "changePassword", current: "", next: password, recovery: "key one" }),
      keys: await does({ op: "changeKeysStart", recovery: "key one", passkey: false, password }),
      recovery: await does({ op: "changeRecovery", recovery: "key one" }),
      now: saved().recovery,
      marked: saved().accountUnsure,
    };
  });
  const unreachable = "Can't reach your server. Check your connection and try again.";
  expect(after).toEqual({
    ...{ moved: [true, null], looked: true, left: [false, null] },
    ...{ checked: unreachable, password: null, keys: unreachable, recovery: null, now: "key fresh", marked: true },
  });
});

test("a recovery key just typed says which account it is for, once", async ({ context }) => {
  const app = await amongFriends(context, { friends: [] }, {});
  const said = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    g.documents = { AQ: { recovery: "public of key one" } };
    g.inside.saved().identity = JSON.stringify({ document: "AQ" });
    const { fetch } = g;
    const said: any[] = [];
    g.fetch = async (url: string, init: RequestInit = {}) => {
      if (String(url).includes("/id/")) return new Response(new Uint8Array([1]));
      if (String(url).endsWith("/v1/account/vault/wrap/recovery/identity"))
        said.push(JSON.parse(atob(JSON.parse(init.body as string).ciphertext.replaceAll("-", "+").replaceAll("_", "/"))));
      return fetch(url, init);
    };
    await g.inside.lockToRecovery("key other");
    await g.inside.lockToRecovery();
    // Nor while nothing showed whose account it is.
    g.inside.saved().accountUnsure = true;
    await g.inside.lockToRecovery("key one");
    const before = said.length;
    await g.inside.sureOfAccount(true);
    for (let i = 0; i < 2; i++) await g.inside.lockToRecovery("key one");
    return { before, said: said.map(({ number, ...rest }) => ({ ...rest, dated: number > 1 })), here: location.hostname };
  });
  expect(said).toEqual({ before: 0, said: [{ by: "key one", home: said.here, name: "ada", identity: "me", dated: true }], here: said.here });
});

test("a profile just saved isn't replaced by an answer from before", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const status = await app.worker.evaluate(async () => {
    const { inside } = globalThis as any;
    const saved = inside.saved();
    saved.token = "t";
    let answer = (_: Response) => {};
    globalThis.fetch = (_path, options) =>
      options?.method === "PUT" ? Promise.resolve(new Response()) : new Promise((resolve) => (answer = resolve));
    const read = inside.readProfile("ada@here.example");
    await inside.storeProfile({ status: "Out sailing", about: "", picture: null, pictureType: null });
    answer(new Response(null, { status: 404 }));
    await read;
    return inside.profiles.get("ada@here.example")?.profile?.status;
  });
  expect(status).toBe("Out sailing");
});

test("many profiles that come at once are told to the page together", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const told = await app.worker.evaluate(async () => {
    const { inside } = globalThis as any;
    inside.saved().profileKeys = Object.fromEntries(Array.from({ length: 50 }, (_, i) => [`f${i}@here.example`, "AA"]));
    globalThis.fetch = () => Promise.resolve(new Response(null, { status: 404 }));
    let told = 0;
    globalThis.postMessage = (m: { type: string }) => void (m.type === "profiles" && told++);
    await Promise.all(Array.from({ length: 50 }, (_, i) => inside.readProfile(`f${i}@here.example`)));
    await new Promise((r) => setTimeout(r, 300));
    return { told, read: Array.from({ length: 50 }, (_, i) => inside.profiles.has(`f${i}@here.example`)).filter(Boolean).length };
  });
  expect(told).toEqual({ told: 1, read: 50 });
});

test("a page that signs out isn't emptied before it hears how that went", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const emptied = await app.worker.evaluate(async () => {
    const { inside } = globalThis as any;
    let screens = 0;
    globalThis.postMessage = (m: { type: string }) => void (m.type === "screen" && inside.saved() === null && screens++);
    await inside.serve({ op: "signOutHere", anyway: true });
    inside.push();
    await new Promise((r) => setTimeout(r, 100));
    return { screens, out: inside.saved() === null };
  });
  expect(emptied).toEqual({ screens: 0, out: true });
});

const FIRST = "11111111111111111111111111111111";
const SECOND = "22222222222222222222222222222222";
/// Every server answers as a private one does to who comes without a door
/// that leads in, as `doors` are; what was asked is kept.
const walled = ({ worker }: Tab, ...doors: string[]) =>
  worker.evaluate((doors) => {
    const g = globalThis as any;
    g.asked = [];
    g.fetch = async (url: string, init: RequestInit = {}) => {
      g.asked.push(`${url} ${init.body ?? ""}`);
      if (doors.some((door) => url.includes(`/${door}/`))) return new Response(null, { status: 204 });
      if (init.mode === "no-cors") return new Response("");
      if (url.endsWith("/v1/account/doors")) return Response.json({ doors: {} });
      throw new TypeError("closed");
    };
  }, doors);

test("the home is asked for the door of a server a conversation leads to, and never hears of a community's", async ({ context }) => {
  const talk = { conversation: "far.example/3", host: "far.example", space: "3", kind: "group", name: "Far", addedAt: 1 };
  await device(context, false, { token: "a token", conversations: [talk] });
  const app = await tab(context);
  await walled(app);
  for (const host of ["club.example", "far.example"])
    await ask(app, { op: "preview", host, inviteCode: "code" }).catch(() => undefined);
  const asked = (await app.worker.evaluate(() => (globalThis as any).asked)) as string[];
  const doors = asked.filter((a) => a.includes("/v1/account/doors"));
  expect(doors.join()).toContain("far.example");
  expect(doors.join()).not.toContain("club.example");
});

test("a door that no longer leads in never takes another's place in the account's list, which is tried then", async ({ context }) => {
  const entry = { server: HUB, addedAt: 1, door: SECOND };
  await device(context, false, { list: [entry], doors: { [HUB]: { door: FIRST, hidden: true } } });
  const app = await tab(context);
  await walled(app);
  await app.worker.evaluate(() => ((globalThis as any).marks = true));
  const listed = () => app.worker.evaluate((host) => (globalThis as any).inside.saved().list.find((e: any) => e.server === host)?.door, HUB);
  await ask(app, { op: "preview", host: HUB, inviteCode: "code" }).catch(() => undefined);
  expect(await listed()).toBe(SECOND);
  const asked = (await app.worker.evaluate(() => (globalThis as any).asked)) as string[];
  expect(asked.join()).toContain(`/${SECOND}/enter`);
});

test("an invite made before the server was found private has its door", async ({ context }) => {
  const here = { snapshot: snapshotOf("0"), intent: null, inviteLink: null };
  await device(context, false, { servers: { [HOME]: here }, doors: { [HOME]: { door: FIRST, hidden: false } } });
  const app = await tab(context);
  await walled(app, FIRST);
  const link = await app.worker.evaluate((home) => {
    const { conns, serve } = (globalThis as any).inside;
    const { session, screen } = conns.get(home);
    session.create_invite = () => "code";
    screen.view = { ...screen.view, community: { ...screen.view?.community, root: "root" } };
    return serve({ op: "createInvite", hours: null, maxUses: null });
  }, HOME);
  expect(link).toContain(`/${FIRST}/invite#code.root`);
});

/// A friend's key, as an entry has it.
const key = (n: number) => Buffer.alloc(32, n).toString("base64url");
const hex = (n: number) => Buffer.alloc(32, n).toString("hex");
const friendOf = (n: number, name: string, more: Record<string, unknown> = {}) => ({
  ...{ identity: key(n), name, address: `${name.toLowerCase()}@${name.toLowerCase()}.example`, addedAt: 1 },
  ...more,
});
/// A private home whose door is `FIRST` and whose vault holds `vault` (null:
/// it doesn't say), and friends' homes, all open; those named in `old` are
/// of a version that knows no doors.
async function amongFriends(context: BrowserContext, more: Record<string, unknown>, vault: Record<string, unknown[]> | null = {}, old: string[] = []) {
  const known = { token: "a token", vaultKey: "a vault key", blocked: [], places: [], members: [], doors: { [HOME]: { door: FIRST, hidden: false } } };
  await device(context, false, { ...known, ...more });
  const app = await tab(context);
  await app.worker.evaluate(
    ([home, first, vault, old]) => {
      const g = globalThis as any;
      g.marks = true;
      g.asked = [];
      g.posted = [];
      const read = (text: string) => JSON.parse(decodeURIComponent(escape(atob(text.replaceAll("-", "+").replaceAll("_", "/")))));
      const items = new Map<string, { item: string; ciphertext: string; version: number }>();
      const sealed = (of: unknown) => btoa(JSON.stringify(JSON.stringify(of))).replace(/=+$/, "").replaceAll("+", "-").replaceAll("/", "_");
      for (const [item, list] of Object.entries(vault ?? {})) items.set(item, { item, ciphertext: sealed(list), version: 1 });
      g.fetch = async (url: string, init: RequestInit = {}) => {
        // The app asks its home by paths alone, through this page's server.
        const { host, pathname } = new URL(url.startsWith("/") ? `http://${home}/${first}${url}` : url);
        g.asked.push(`${init.method ?? "GET"} ${host}${pathname}`);
        if (host === home) {
          if (init.mode === "no-cors") return new Response("");
          if (!pathname.startsWith(`/${first}/`)) throw new TypeError("closed");
          const path = pathname.slice(first.length + 1);
          if (path === "/enter") return new Response(null, { status: 204 });
          if (path === "/v1/account/vault") return vault ? Response.json({ items: [...items.values()] }) : Response.json({}, { status: 503 });
          if (path.startsWith("/v1/account/vault/")) {
            const item = path.slice("/v1/account/vault/".length);
            const { ciphertext, version } = JSON.parse(init.body as string);
            items.set(item, { item, ciphertext, version: version + 1 });
            return Response.json({ version: version + 1 });
          }
          return Response.json({ items: [] });
        }
        if (pathname === "/.well-known/moose/server") return Response.json({ domain: host, doors: !old.includes(host) });
        if (pathname.startsWith("/v1/inbox/")) {
          g.posted.push([host, read(JSON.parse(init.body as string).item).door]);
          return new Response(null, { status: 204 });
        }
        return Response.json({ message: "nothing" }, { status: 404 });
      };
      // Tried just now, before there was a server: again at once.
      return g.inside.offer(home, first);
    },
    [HOME, FIRST, vault, old] as const,
  );
  return app;
}
const posted = ({ worker }: Tab): Promise<[string, string | null][]> => worker.evaluate(() => (globalThis as any).posted);
/// Has the app tell its friends the door, and waits until what it sends is out.
const tells = ({ worker }: Tab) =>
  worker.evaluate(async () => {
    const { tellFriends, flushOutbox, saved } = (globalThis as any).inside;
    await tellFriends();
    // What waited is due.
    for (const item of saved().outbox) item.nextAt = 0;
    await flushOutbox();
  });

test("the home's door goes to friends and those asked, and to nobody blocked or removed, whatever still waits for them", async ({ context }) => {
  const waits = (n: number, name: string) => ({
    ...{ id: key(100 + n), address: `${name}@${name}.example`, recipient: key(n), kind: { type: "friendAccept", dmsAtHome: true }, firstAt: Date.now(), nextAt: 0, tries: 1 },
  });
  const app = await amongFriends(context, {
    friends: [friendOf(1, "Ann"), friendOf(2, "Bob"), friendOf(3, "Cal", { removedAt: 5 })],
    blocked: [{ identity: hex(2), name: "Bob", addedAt: 5 }],
    asked: { [key(4)]: { address: "dan@dan.example", name: "Dan", at: Date.now() } },
    outbox: [waits(2, "bob"), waits(3, "cal"), waits(4, "dan")],
  });
  await tells(app);
  expect((await posted(app)).sort()).toEqual([
    ["ann.example", FIRST],
    ["dan.example", FIRST],
  ]);
  expect(await app.worker.evaluate(() => (globalThis as any).inside.saved().outbox)).toEqual([]);
});

test("a friend removed or blocked on another device isn't told the door by this one", async ({ context }) => {
  const friends = [friendOf(1, "Ann"), friendOf(2, "Bob"), friendOf(3, "Cal")];
  const app = await amongFriends(
    context,
    { friends },
    { friends: [friends[0], friends[1], { ...friends[2], removedAt: 5 }], blocked: [{ identity: hex(2), name: "Bob", addedAt: 5 }] },
  );
  await tells(app);
  expect(await posted(app)).toEqual([["ann.example", FIRST]]);
});

test("no friend is told the door while the home doesn't say who is one", async ({ context }) => {
  const app = await amongFriends(context, { friends: [friendOf(1, "Ann")] }, null);
  await tells(app);
  expect(await posted(app)).toEqual([]);
});

test("what waits for a friend stays while the home doesn't say who is one, though the account goes on without older lists", async ({ context }) => {
  const waits = { id: key(101), address: "ann@ann.example", recipient: key(1), kind: { type: "friendAccept", dmsAtHome: true }, firstAt: Date.now(), nextAt: 0, tries: 1 };
  const app = await amongFriends(context, { friends: [friendOf(1, "Ann")], outbox: [waits], listsAnyway: true }, null);
  await tells(app);
  expect(await posted(app)).toEqual([]);
  expect(await app.worker.evaluate(() => (globalThis as any).inside.saved().outbox.length)).toBe(1);
});

test("the door of a friend's home is never tried at the home they moved to", async ({ context }) => {
  const app = await amongFriends(context, { friends: [friendOf(1, "Ann")] });
  await app.worker.evaluate(
    async ([sender, door]) => {
      const { doorFrom, setFriend, doorsOfFriends, enter } = (globalThis as any).inside;
      await doorFrom({ sender, address: "ann@ann.example", door });
      setFriend(sender, { address: "ann@new.example" });
      doorsOfFriends();
      await enter("ann.example");
      await enter("new.example");
    },
    [key(1), SECOND] as const,
  );
  const asked = (await app.worker.evaluate(() => (globalThis as any).asked)) as string[];
  expect(asked).toContain(`GET ann.example/${SECOND}/enter`);
  expect(asked.filter((a) => a.includes("new.example"))).toEqual([]);
});

test("a friend's invites never mark a group, or a conversation with somebody else, as replaced", async ({ context }) => {
  const conversation = (space: string, kind: string) => ({ conversation: `${HOME}/${space}`, host: HOME, space, kind, name: "one", addedAt: 1 });
  for (const crossed of [false, true]) {
    const app = await amongFriends(context, {
      // Ann shares the group, and knows the number of the conversation with Bob.
      friends: [friendOf(1, "Ann", crossed ? { dm: `${HOME}/21`, again: `${HOME}/21` } : {}), friendOf(2, "Bob", { dm: `${HOME}/8` })],
      conversations: [conversation("7", "group"), conversation("8", "direct"), conversation("21", "direct")],
    });
    const after = await app.worker.evaluate(
      ([ann, home]) => {
        const { joinConversation, saved } = (globalThis as any).inside;
        const invite = (space: string, sentAt: number) => {
          const from = saved().friends.find((f: any) => f.identity === ann);
          joinConversation(from, { host: home, space, root: "AA", inviteCode: "AA", kind: "direct", name: "" }, sentAt);
        };
        invite("20", 2000);
        for (const at of [1000, 3000]) for (const space of ["7", "8", "20"]) invite(space, at);
        const listed = saved().conversations.filter((e: any) => ["7", "8"].includes(e.space));
        return { replaced: listed.filter((e: any) => e.replaced).map((e: any) => e.space), intent: saved().spaces[`${home}/7`].intent, dms: Object.fromEntries(saved().friends.map((f: any) => [f.name, f.dm])) };
      },
      [key(1), HOME] as const,
    );
    expect(after).toMatchObject({ replaced: [], intent: null });
    expect(after.dms.Ann).not.toBe(`${HOME}/7`);
    expect(after.dms.Bob).toBe(`${HOME}/8`);
    await app.page.close();
  }
});

test("a friend's invite takes no other log to the place of one known here, nor another friend's conversation", async ({ context }) => {
  const app = await amongFriends(context, {
    friends: [friendOf(1, "Ann"), friendOf(2, "Bob", { dm: `${HOME}/8` })],
    conversations: [
      { conversation: `${HOME}/7`, host: HOME, space: "7", kind: "group", name: "one", root: "root 7", addedAt: 1 },
      { conversation: `${HOME}/8`, host: HOME, space: "8", kind: "direct", name: "", root: "root 8", addedAt: 1 },
    ],
  });
  const after = await app.worker.evaluate(
    ([ann, home]) => {
      const { joinConversation, saved } = (globalThis as any).inside;
      const invite = (space: string, kind: string, root: string) => {
        const from = saved().friends.find((f: any) => f.identity === ann);
        joinConversation(from, { host: home, space, root, inviteCode: "AA", kind, name: "" }, 2000);
        return saved().spaces[`${home}/${space}`].intent;
      };
      const other = [invite("7", "group", "AA"), invite("8", "group", "AA"), invite("8", "direct", "AA"), invite("8", "direct", "root 8")];
      const dm = saved().friends.find((f: any) => f.identity === ann).dm ?? null;
      // Added again to the group this device knows.
      return { other, dm, again: JSON.parse(invite("7", "group", "root 7")).root };
    },
    [key(1), HOME] as const,
  );
  expect(after).toEqual({ other: [null, null, null, null], dm: null, again: "root 7" });
});

test("a new conversation given the number of one there is leaves that one as it is and invites nobody", async ({ context }) => {
  const app = await amongFriends(context, { friends: [friendOf(1, "Ann")] });
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const start = (given: string) =>
    app.worker.evaluate(
      async ([ann, home, given]) => {
        const g = globalThis as any;
        const { startConversation, saved, saver } = g.inside;
        g.spaceGiven = given;
        const friend = saved().friends.find((f: any) => f.identity === ann);
        const said = await startConversation("direct", [friend], "chat").catch((e: Error) => e.message);
        await saver.settled();
        const { snapshot, intent, invites } = saved().spaces[`${home}/${given}`];
        return { said, kept: !!snapshot, intent: !!intent, invites: invites.length, dm: saved().friends.find((f: any) => f.identity === ann).dm ?? null };
      },
      [key(1), HOME, given] as const,
    );
  expect(await start("7")).toEqual({ said: expect.stringContaining("the place of one you have already"), kept: true, intent: false, invites: 0, dm: null });
  expect(await start("50")).toMatchObject({ said: `${HOME}/50`, intent: true, dm: `${HOME}/50` });
});

test("a community this device was in stays with its messages where it is joined again at another server", async ({ context }) => {
  const kept = { snapshot: null, intent: JSON.stringify({ rotate: { statement: "s" } }), inviteLink: null, inherit: "{}" };
  await device(context, false, { servers: { [HOME]: kept }, list: [{ server: HOME, root: "its root", addedAt: 1 }] });
  const app = await tab(context);
  const after = await app.worker.evaluate((home) => {
    const { joinAt, conns, saved } = (globalThis as any).inside;
    joinAt(conns.get(home), "b.example", "5");
    return { places: Object.keys(saved().servers), at: saved().servers[home]?.at, root: JSON.parse(saved().servers[home]?.intent ?? "{}").root };
  }, HOME);
  expect(after).toEqual({ places: [HOME], at: { host: "b.example", space: "5" }, root: "its root" });
});

test("a file of a community that moved is asked of the server it is at", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  const asked = await app.worker.evaluate(async (home) => {
    const { inside } = globalThis as any;
    const asked: string[] = [];
    globalThis.fetch = (url) => (asked.push(String(url)), Promise.resolve(new Response(null, { status: 404 })));
    inside.fileSecrets.set(home, 1, 2, 0, { blob: "AAAA", readSecret: "s", key: "k", type: "text/plain", size: 3 });
    const said = await inside.serve({ op: "openFile", where: home, channel: 1, message: 2, index: 0 }).catch((e: Error) => e.message);
    if (said !== "This file is no longer available.") throw new Error(said);
    return asked.filter((url) => url.includes("/v1/media/")).map((url) => url.replace(/^\w+:/, ""));
  }, HOME);
  expect(asked).toEqual([`//${HUB}/v1/media/000000?space=9`]);
});

test("a network's list that isn't one, or names what is no server, is passed over", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const lists = await app.worker.evaluate(async () => {
    const { inside } = globalThis as any;
    const lists = [];
    for (const [i, servers] of [5, null, ["b.example", 7, { a: 1 }, "no server/", "c.example"]].entries()) {
      globalThis.fetch = () => Promise.resolve(Response.json({ servers }));
      const host = `n${i}.example`;
      inside.networkOf(host);
      await new Promise((r) => setTimeout(r, 100));
      lists.push(inside.networkOf(host));
    }
    return lists;
  });
  expect(lists).toEqual([[], [], ["b.example", "c.example"]]);
});

test("a profile key is kept only from whom the address's home names", async ({ context }) => {
  const app = await amongFriends(context, { friends: [] });
  const keys = await app.worker.evaluate(
    async ([ann, bob, annKey]) => {
      const g = globalThis as any;
      g.published = { identity: annKey, address: "ann@here.example", name: "Ann" };
      g.fetch = async () => new Response(new Uint8Array([1]));
      const learn = async (identity: string, key: string) => {
        await g.inside.learnProfileKey("ann@here.example", identity, key);
        return g.inside.profileKeys()["ann@here.example"] ?? null;
      };
      return [await learn(bob, "KB"), await learn(ann, "KA"), await learn(bob, "KB")];
    },
    [hex(1), hex(2), key(1)] as const,
  );
  expect(keys).toEqual([null, "KA", "KA"]);
});

test("whoever asks to be a friend is shown by a name that can be read", async ({ context }) => {
  const app = await amongFriends(context, { friends: [] });
  const names = await app.worker.evaluate(
    async ([one, identity]) => {
      const g = globalThis as any;
      const sealed = (of: unknown) => btoa(unescape(encodeURIComponent(JSON.stringify(of)))).replace(/=+$/, "").replaceAll("+", "-").replaceAll("/", "_");
      const asks = (name: string) => sealed({ sender: identity, senderHex: one, address: "eve@here.example", name, sentAt: 1, recipient: "me", kind: { type: "friendRequest" }, door: null });
      g.published = { identity, address: "eve@here.example", name: "Eve" };
      const { fetch } = g;
      g.fetch = (url: string, init?: RequestInit) => {
        if (String(url).endsWith("/v1/inbox")) return Promise.resolve(Response.json({ items: [{ id: 1, item: asks("\u202Eecila") }, { id: 2, item: asks(" ") }] }));
        if (String(url).includes("/id/")) return Promise.resolve(new Response(new Uint8Array([1])));
        return fetch(url, init);
      };
      await g.inside.syncInbox();
      await new Promise((r) => setTimeout(r, 300));
      return g.inside.requests().map((r: any) => r.name);
    },
    [hex(3), key(3)] as const,
  );
  expect(names).toEqual(["ecila", "No name"]);
});

test("an invite link without its community's root joins at home alone, and none is shown", async ({ context }) => {
  const app = await amongFriends(context, { friends: [] });
  const after = await app.worker.evaluate(async () => {
    const { serve, saved, invitesShown } = (globalThis as any).inside;
    const said = (host: string) =>
      serve({ op: "join", host, inviteCode: "code" }).then(
        () => "joined",
        (e: Error) => e.message,
      );
    const away = await said("b.example");
    const servers = Object.keys(saved().servers);
    // At home it goes on until that answers.
    void said(saved().home);
    const { conns, invitesOf } = (globalThis as any).inside;
    for (let i = 0; i < 100 && !(saved().servers[saved().home] && conns.get(saved().home)?.session); i++) await new Promise((next) => setTimeout(next, 20));
    // Made by an earlier version: as it founded, and at a hub.
    const links = ["code", "code..3", `code.${"A".repeat(43)}`];
    // Those a community keeps, by their invites' ids.
    const c = conns.get(saved().home);
    c.session.invites = () => JSON.stringify(links.map((_, id) => ({ id: `${id}`, state: "open" })));
    saved().servers[saved().home].links = Object.fromEntries(links.map((code, id) => [id, `https://${saved().home}/invite#${code}`]));
    const kept = invitesOf(c).map((i: { link: string | null }) => i.link !== null);
    return { away, servers, home: !!saved().servers[saved().home], shown: links.map(invitesShown), kept };
  });
  expect(after).toEqual({
    away: "This link is from an old version of Moose, or its end was cut off. Ask for a new one.",
    servers: [],
    home: true,
    shown: [false, false, true],
    kept: [false, false, true],
  });
});

test("a link's relay that answers at once with nothing isn't asked without a pause", async ({ context }) => {
  const app = await tab(context);
  const asked = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    const link = { id: "a", ended: false };
    let asked = 0;
    g.fetch = async () => (asked++, g.sent ? Response.json({ data: "sealed" }) : new Response(null, { status: 204 }));
    const got = g.inside.relayed(link);
    await new Promise((next) => setTimeout(next, 1500));
    const before = asked;
    g.sent = true;
    return { got: await got, before };
  });
  expect(asked).toEqual({ got: "sealed", before: 2 });
});

test("what is on its way to the home a friend left as their new address is learnt goes to the new one too", async ({ context }) => {
  const waits = { id: key(101), address: "ann@ann.example", recipient: key(1), kind: { type: "friendAccept", dmsAtHome: true }, firstAt: Date.now(), nextAt: 0, tries: 1 };
  const app = await amongFriends(context, { friends: [friendOf(1, "Ann")], outbox: [waits] });
  await app.worker.evaluate(async () => {
    const g = globalThis as any;
    const { fetch } = g;
    g.fetch = (url: string, init: RequestInit) => {
      if (String(url).includes("ann.example/v1/inbox/")) for (const item of g.inside.saved().outbox) item.address = "ann@new.example";
      return fetch(url, init);
    };
  });
  await tells(app);
  await expect.poll(async () => (await posted(app)).map(([host]) => host)).toEqual(expect.arrayContaining(["ann.example", "new.example"]));
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).inside.saved().outbox.length)).toBe(0);
});

test("a friend is told the door once, one whose home knows no doors not at all", async ({ context }) => {
  const app = await amongFriends(context, { friends: [friendOf(1, "Ann"), friendOf(2, "Bob")] }, {}, ["bob.example"]);
  await tells(app);
  await tells(app);
  expect(await posted(app)).toEqual([["ann.example", FIRST]]);
});

test("the page learns whom a channel waits for", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const awaits = () => one.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).screen.awaits, ROOM);
  await says(one, HOME, { space: "7", events: [{ type: "awaits", channel: 1, what: "ownDevice" }] });
  expect(await awaits()).toEqual({ 1: "ownDevice" });
  await says(one, HOME, { space: "7", events: [{ type: "awaits", channel: 1, what: "others" }, { type: "awaits", channel: 2, what: "others" }] });
  await says(one, HOME, { space: "7", events: [{ type: "awaits", channel: 1, what: null }] });
  expect(await awaits()).toEqual({ 2: "others" });
  // Members who list this device too say more than whom it waits for.
  const place = (of: object) => ({ space: "7", events: [{ type: "place", channel: 2, ...of }, { type: "awaits", channel: 2, what: null }] });
  await says(one, HOME, place({ place: "contested", by: ["b0b"] }));
  expect(await awaits()).toEqual({ 2: { by: ["b0b"] } });
  await says(one, HOME, place({ place: "in" }));
  expect(await awaits()).toEqual({});
});

test("changes lost with the connection are kept where they were made until they were read", async ({ context }) => {
  await device(context);
  const first = await tab(context);
  const lost = (tab: Tab, place: string) => tab.worker.evaluate((place) => (globalThis as any).inside.sessionOf(place).screen.changesLost, place);
  const both = ["Bea's ban wasn't made.", "The role wasn't made."];
  for (const message of both) await says(first, HOME, { space: "7", events: [{ type: "changeLost", message }] });
  expect(await lost(first, ROOM)).toEqual(both);
  expect(await lost(first, OTHER)).toEqual([]);
  await first.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  const other = await tab(context);
  expect(await lost(other, ROOM)).toEqual(both);
  await first.page.close();

  await ask(other, { op: "changeLostRead", key: ROOM, text: both[1] });
  expect(await lost(other, ROOM)).toEqual(both);
  // On a slow disk it stays on the screen until it is gone from there.
  await other.worker.evaluate(() => {
    const at = (globalThis as any).inside.store();
    const write = at.changeWritten.bind(at);
    at.changeWritten = async (...all: unknown[]) => {
      await new Promise((done) => setTimeout(done, 300));
      await write(...all);
      (globalThis as any).written = true;
    };
  });
  await ask(other, { op: "changeLostRead", key: ROOM, text: both[0] });
  expect(await other.worker.evaluate(() => (globalThis as any).written)).toBe(true);
  expect(await lost(other, ROOM)).toEqual([both[1]]);
  await other.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  const third = await tab(context);
  expect(await lost(third, ROOM)).toEqual([both[1]]);
  // Told of it too, each keeps it once.
  for (const one of [other, third]) {
    await says(one, HOME, { space: "7", events: [{ type: "changeLost", message: both[1] }] });
    await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  }
  const fourth = await tab(context);
  expect(await lost(fourth, ROOM)).toEqual([both[1]]);
  await fourth.page.close();
  // Read in one tab, it is in the others.
  await ask(third, { op: "changeLostRead", key: ROOM, text: both[1] });
  await expect.poll(() => lost(other, ROOM)).toEqual([]);
  await third.page.close();
  await other.page.close();
  const last = await tab(context);
  expect(await lost(last, ROOM)).toEqual([]);

  // Signing out leaves none, and what is on the disk before is sealed.
  await says(last, HOME, { space: "7", events: [{ type: "changeLost", message: both[0] }] });
  await last.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  const drafts = () =>
    last.page.evaluate(async () => {
      const db = await new Promise<IDBDatabase>((done) => (indexedDB.open("moose").onsuccess = (e) => done((e.target as IDBOpenDBRequest).result)));
      const all = db.transaction("kv").objectStore("kv").get("drafts");
      const kept = await new Promise<any>((done) => (all.onsuccess = () => done(all.result)));
      db.close();
      return kept === undefined ? null : kept.data instanceof ArrayBuffer && !new TextDecoder().decode(kept.data).includes("Bea");
    });
  expect(await drafts()).toBe(true);
  await ask(last, { op: "signOutHere", anyway: true });
  expect(await drafts()).toBe(null);
  // Nor does the next account opened in this tab hear of it.
  await device(context);
  await last.worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }));
  expect(await last.worker.evaluate((room) => (globalThis as any).inside.lostIn(room), ROOM)).toEqual([]);
});

test("a change that wasn't made is forgotten with the place it was made in", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  for (const space of ["7", "8"]) await says(app, HOME, { space, events: [{ type: "changeLost", message: "The role wasn't made." }] });
  const lostIn = () => app.worker.evaluate((rooms) => rooms.map((room) => (globalThis as any).inside.lostIn(room).length), [ROOM, OTHER]);
  expect(await lostIn()).toEqual([1, 1]);
  await app.worker.evaluate((room) => (globalThis as any).inside.forgetKept(room), ROOM);
  expect(await lostIn()).toEqual([0, 1]);
});

test("the messages of this device that weren't sent are counted, wherever they were written", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  expect(await ask(app, { op: "unsentCount" })).toBe(0);
  await write(app, "one");
  await write(app, "two", OTHER);
  expect(await ask(app, { op: "unsentCount" })).toBe(2);
});

// Each in a browser of its own: what one was still sending, the next would send.
for (const strict of [[], [{ choice: "vanishing", addedAt: 2, removedAt: 1 }]])
  test(`where every new direct conversation is to start with a timer${strict.length ? "" : ", or none is"}, one a friend started gets it once, and what is written before has it`, async ({ context }) => {
    const app = await amongFriends(context, { friends: [friendOf(1, "Ann")], strict });
    const kept = await app.worker.evaluate(
      ([ann, home]) => {
        const { joinConversation, saved } = (globalThis as any).inside;
        const from = saved().friends.find((f: any) => f.identity === ann);
        for (const [space, kind] of [["20", "direct"], ["21", "group"]]) joinConversation(from, { host: home, space, root: "AA", inviteCode: "AA", kind, name: "" }, 2000);
        return ["20", "21"].map((space) => saved().spaces[`${home}/${space}`].timer);
      },
      [key(1), HOME] as const,
    );
    expect(kept).toEqual([strict.length ? 30 * 86_400 : undefined, undefined]);
    // What else a home says of an account isn't asked here.
    await app.worker.evaluate(() => void ((globalThis as any).fetch = () => Promise.reject(new TypeError("offline"))));
    await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
    const place = `${HOME}/20`;
    await expect.poll(() => app.worker.evaluate((at) => !!(globalThis as any).inside.sessionOf(at), place)).toBe(true);
    await app.worker.evaluate((at) => {
      const g = globalThis as any;
      g.acts = [];
      g.inside.sessionOf(at).session.act = (action: string) => void g.acts.push(JSON.parse(action));
    }, place);
    const acts = () => app.worker.evaluate(() => (globalThis as any).acts);
    const lasts = () => app.worker.evaluate((at) => (globalThis as any).inside.sessionOf(at).session.texts.map((t: any) => t.disappearsAfter), place);
    // Its friend's app hasn't let this account set it yet.
    await says(app, HOME, { space: "20", hubClears: true, community: { mayChangeTimer: false }, events: [{ type: "signedIn", member: true }] });
    await write(app, "early", place);
    expect(await acts()).toEqual([]);
    expect(await lasts()).toEqual([strict.length ? 30 * 86_400 : undefined]);
    await says(app, HOME, { space: "20", community: { mayChangeTimer: true } });
    await says(app, HOME, { space: "20", events: [{ type: "changed" }] });
    const set = { kind: "setMessageTimer", seconds: 30 * 86_400 };
    expect(await acts()).toEqual(strict.length ? [set] : []);
    // Set, and turned off by either of them since: it stays so.
    await says(app, HOME, { space: "20", community: { messageTimer: 30 * 86_400 } });
    await says(app, HOME, { space: "20", community: { messageTimer: 0 } });
    await write(app, "late", place);
    expect(await acts()).toEqual(strict.length ? [set] : []);
    expect((await lasts()).at(-1)).toBe(undefined);
  });

test("another device of the account gives a conversation begun since that was chosen the same timer, and none one whose timer was turned off", async ({ context }) => {
  const app = await amongFriends(context, { friends: [friendOf(1, "Ann")], strict: [{ choice: "vanishing", addedAt: 5 }] });
  const kept = await app.worker.evaluate((home) => {
    const g = globalThis as any;
    const { openListed, saved } = g.inside;
    const listed = (space: string, kind: string, addedAt: number) => ({ conversation: `${home}/${space}`, host: home, space, kind, name: "Ann", addedAt });
    saved().conversations = [listed("30", "direct", 9), listed("31", "direct", 4), listed("32", "group", 9)];
    openListed();
    g.fetch = () => Promise.reject(new TypeError("offline"));
    return ["30", "31", "32"].map((space) => saved().spaces[`${home}/${space}`].timer);
  }, HOME);
  expect(kept).toEqual([30 * 86_400, undefined, undefined]);
  const place = `${HOME}/30`;
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await app.worker.evaluate((at) => {
    const g = globalThis as any;
    const { session } = g.inside.sessionOf(at);
    g.acts = [];
    session.act = (action: string) => void g.acts.push(action);
    session.log = [{ parts: ["turned off disappearing messages"], author: "bea", time: 1 }];
  }, place);
  await says(app, HOME, { space: "30", hubClears: true, community: { mayChangeTimer: true }, events: [{ type: "signedIn", member: true }] });
  await says(app, HOME, { space: "30", events: [{ type: "changed" }] });
  await write(app, "stays", place);
  expect(await app.worker.evaluate((at) => [(globalThis as any).acts, (globalThis as any).inside.sessionOf(at).session.texts.map((t: any) => t.disappearsAfter ?? 0)], place)).toEqual([[], [0]]);
});

/// The app's page side in a tab, and what it is told when it asks to start.
async function opened(context: BrowserContext): Promise<{ page: Page; answer: Promise<unknown> }> {
  const page = await context.newPage();
  await page.goto(origin);
  const answer = page.evaluate(async (client) => {
    const { Client } = await import(client);
    return new Client().request({ op: "init" }).then(
      (r: { account?: boolean }) => ({ account: r.account }),
      (e: Error) => e.message,
    );
  }, "/src/client.ts");
  answer.catch(() => {});
  return { page, answer };
}

test("the app opens though its worker or its engine didn't load at first", async ({ context }) => {
  await device(context);
  for (const parts of [{ script: 2, engine: 0 }, { script: 0, engine: 2 }]) {
    server.moduleGraph.invalidateAll();
    cut = { ...parts };
    const { page, answer } = await opened(context);
    expect(await answer, JSON.stringify(parts)).toEqual({ account: true });
    await page.close();
  }
  cut = { script: 0, engine: 0 };
});

test("a part of the app that never loads is told in plain words, with what to do", async ({ context }) => {
  await device(context);
  for (const parts of [{ script: 99, engine: 0 }, { script: 0, engine: 99 }]) {
    server.moduleGraph.invalidateAll();
    cut = { ...parts };
    const { page, answer } = await opened(context);
    expect(await answer, JSON.stringify(parts)).toBe("Part of the app didn't load. Check your connection, then reload the page.");
    await page.close();
  }
  cut = { script: 0, engine: 0 };
  server.moduleGraph.invalidateAll();
});

test("the app opens by itself once a part of it that didn't load can be had", async ({ context }) => {
  await device(context);
  for (const parts of [{ script: 99, engine: 0 }, { script: 0, engine: 99 }]) {
    server.moduleGraph.invalidateAll();
    cut = { ...parts };
    const page = await context.newPage();
    await page.goto(origin);
    await page.evaluate(async (client) => {
      const { Client } = await import(client);
      const g = globalThis as any;
      g.told = [];
      const made = new Client();
      made.open({ op: "init" }, (e: Error) => g.told.push(e.message)).then((r: { account?: boolean }) => g.told.push(r.account));
    }, "/src/client.ts");
    const told = () => page.evaluate(() => (globalThis as any).told);
    const missing = "Part of the app didn't load. Check your connection, then reload the page.";
    await expect.poll(told, { message: JSON.stringify(parts), timeout: 30_000 }).toEqual([missing]);
    // Still gone at the next try, and then back.
    await expect.poll(told, { timeout: 30_000 }).toEqual([missing, missing]);
    server.moduleGraph.invalidateAll();
    cut = { script: 0, engine: 0 };
    await page.evaluate(() => void dispatchEvent(new Event("online")));
    await expect.poll(told, { timeout: 5_000 }).toEqual([missing, missing, true]);
    await page.close();
  }
});

test("an engine that didn't load is loaded again for the next one who needs it", async ({ context }) => {
  server.moduleGraph.invalidateAll();
  cut = { script: 0, engine: 3 };
  const app = await loaded(context);
  const asks = () =>
    app.worker.evaluate(() =>
      (globalThis as any).inside.serve({ op: "remember", step: "s", place: { home: null } }).then(
        () => "done",
        (e: Error) => e.message,
      ),
    );
  expect(await asks()).toBe("Part of the app didn't load. Check your connection, then reload the page.");
  expect(await asks()).toBe("done");
  cut = { script: 0, engine: 0 };
  server.moduleGraph.invalidateAll();
});

test("one job that fails as the app starts isn't taken for the app not starting", async ({ context }) => {
  await device(context);
  const holder = await context.newPage();
  await holder.goto(origin);
  await holder.evaluate(async () => {
    await new Promise<void>((held) => void navigator.locks.request("moose-keys", () => (held(), new Promise((free) => ((globalThis as any).free = free)))));
  });
  const page = await context.newPage();
  await page.goto(origin);
  const started = page.waitForEvent("worker");
  const answer = page.evaluate(async (client) => {
    const { Client } = await import(client);
    return new Client().request({ op: "init" }).then(() => "opened", (e: Error) => e.message);
  }, "/src/client.ts");
  const worker = await started;
  await expect.poll(() => worker.evaluate(() => "inside" in globalThis)).toBe(true);
  await worker.evaluate(() => new Promise<void>((done) => setTimeout(() => (setTimeout(done, 50), (globalThis as any).nothing.here))));
  await holder.evaluate(() => (globalThis as any).free());
  expect(await answer).toBe("opened");
});

for (const name of ["moose-history", "moose-search"]) {
  test(`the account opens where ${name} doesn't, and nothing kept or received is lost`, async ({ context }) => {
    await device(context);
    const before = await tab(context);
    await says(before, HOME, { space: "7", events: [message(1, "from before")] });
    expect(await keeps(before)).toEqual(["from before"]);
    await before.page.close();

    const app = await loaded(context);
    await app.worker.evaluate((bad) => {
      const real = indexedDB.open.bind(indexedDB);
      indexedDB.open = (name: string, version?: number) => {
        if (name !== bad) return real(name, version);
        const failed: any = { error: new DOMException("Internal error opening backing store for indexedDB.open.", "UnknownError") };
        setTimeout(() => failed.onerror?.());
        return failed;
      };
      // Damaged until it is deleted.
      const drop = indexedDB.deleteDatabase.bind(indexedDB);
      indexedDB.deleteDatabase = (name: string) => {
        if (name === bad) bad = "";
        return drop(name);
      };
    }, name);
    expect(await app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }).then((r: any) => r.account, (e: Error) => e.message))).toBe(true);
    await says(app, HOME, { space: "7", events: [message(2, "meanwhile")] });
    await expect.poll(() => shows(app)).toContain("meanwhile");
    // The search index is made again from the messages, which it held back.
    if (name === "moose-search") {
      expect(await keeps(app)).toEqual(["from before", "meanwhile"]);
      const finds = () => app.worker.evaluate((where) => (globalThis as any).inside.kept().search([{ where, root: "root 7", channels: [1] }], "before", 10, () => true).then((r: any) => r.hits.map((h: any) => h.text)), ROOM);
      await expect.poll(finds).toEqual(["from before"]);
    }
    await save(app);
    await app.page.close();

    const next = await tab(context);
    await expect.poll(() => keeps(next)).toEqual(["from before", "meanwhile"]);
  });
}

/// Has the browser never answer what `does` to the database `name`.
const silent = ({ worker }: Tab, does: "open" | "deleteDatabase", name: string) =>
  worker.evaluate(
    ([does, name]) => {
      const g = globalThis as any;
      const later = g.setTimeout;
      // The waits for a disk pass in a moment.
      g.setTimeout = (run: any, ms: number, ...rest: unknown[]) => later(run, ms === 20_000 || ms === 10_000 ? 100 : ms, ...rest);
      const real = (indexedDB as any)[does].bind(indexedDB);
      (indexedDB as any)[does] = (of: string, ...rest: unknown[]) => (of === name ? {} : real(of, ...rest));
    },
    [does, name] as const,
  );
const starts = ({ worker }: Tab) => worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }).then((r: any) => r.account, (e: Error) => e.message));

test("a start says so where the device's storage never opens, and goes on where only the messages don't", async ({ context }) => {
  test.setTimeout(30_000);
  await device(context);
  const app = await loaded(context);
  await silent(app, "open", "moose");
  expect(await starts(app)).toContain("Nothing stored here was deleted.");
  await app.page.close();
  const next = await loaded(context);
  await silent(next, "open", "moose-history");
  expect(await starts(next)).toBe(true);
});

test("erasing a device ends with a word where another tab holds what is stored", async ({ context }) => {
  test.setTimeout(30_000);
  await device(context);
  const app = await tab(context);
  await silent(app, "deleteDatabase", "moose-history");
  const said = await app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "eraseDevice" }).then(() => "erased", (e: Error) => e.message));
  expect(said).toContain("Close the app everywhere else on this device");
});

test("erasing a device deletes all but what another tab holds, and tells the other tabs", async ({ context }) => {
  test.setTimeout(30_000);
  await device(context);
  const app = await tab(context);
  const other = await context.newPage();
  await other.goto(origin);
  await other.evaluate(async () => {
    const g = globalThis as any;
    // It holds on to the messages, whoever wants them deleted.
    g.held = await new Promise((done) => {
      const opening = indexedDB.open("moose-history");
      opening.onsuccess = () => done(opening.result);
    });
    new BroadcastChannel("moose-lock").onmessage = ({ data }) => (g.heard = data);
  });
  // The way in at a private server stays: signing in again needs it (ways.ts).
  const names = () => other.evaluate(async () => (await indexedDB.databases()).map(({ name }) => name).filter((name) => name?.startsWith("moose") && name !== "moose-door").sort());
  await app.worker.evaluate(
    () =>
      new Promise<void>((done) => {
        const opening = indexedDB.open("moose-push", 1);
        opening.onupgradeneeded = () => opening.result.createObjectStore("names", { keyPath: "id" });
        opening.onsuccess = () => (opening.result.close(), done());
      }),
  );
  expect(await names()).toEqual(expect.arrayContaining(["moose", "moose-history", "moose-push"]));
  const said = await app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "eraseDevice" }).then(() => "erased", (e: Error) => e.message));
  expect(said).toContain("Close the app everywhere else on this device");
  expect(await names()).toEqual(["moose-history"]);
  expect(await other.evaluate(() => (globalThis as any).heard)).toBe("signed out");
  await other.evaluate(() => (globalThis as any).held.close());
  await expect.poll(names).toEqual([]);
});

for (const [what, silentOne] of [["refuses its storage", false], ["never answers for it", true]] as const)
  test(`the app reaches its own server where the browser ${what}`, async ({ context }) => {
    const page = await context.newPage();
    await page.goto(origin);
    const answer = await page.evaluate(
      async ([ways, silentOne]) => {
        const g = globalThis as any;
        const later = g.setTimeout;
        g.setTimeout = (run: any, ms: number, ...rest: unknown[]) => later(run, ms === 5_000 ? 50 : ms, ...rest);
        IDBFactory.prototype.open = () => {
          if (silentOne) return {} as IDBOpenDBRequest;
          throw new DOMException("denied", "SecurityError");
        };
        const { fetch } = await import(ways);
        g.fetch = async () => new Response("ok");
        return Promise.race([
          fetch("/v1/x").then((r: Response) => r.text(), (e: Error) => e.message),
          new Promise((done) => later(done, 2_000, "nothing")),
        ]);
      },
      ["/src/ways.ts", silentOne] as const,
    );
    expect(answer).toBe("ok");
  });

test("a message tried again gives back the room of its files where one of them fails", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await one.worker.evaluate(async (room) => {
    const g = globalThis as any;
    const { inside } = g;
    g.answers = [204, 204, 204, 400];
    g.XMLHttpRequest = class {
      upload = {};
      status = 0;
      responseText = "";
      open() {}
      setRequestHeader() {}
      abort() {}
      send(this: any) {
        this.status = g.answers.shift();
        setTimeout(() => (this.onload(), this.onloadend()));
      }
    };
    const attach = (name: string) => inside.serve({ op: "attach", conversation: room, channel: 1, file: new File(["words"], name, { type: "text/plain" }) });
    const files = [await attach("a.txt"), await attach("b.txt")];
    await new Promise((done) => setTimeout(done, 300));
    await inside.serve({ op: "send", conversation: room, key: "k1", channel: 1, text: "both", files });
    g.givenUp = 0;
  }, ROOM);
  await says(one, HOME, { space: "7", refuse: "both" });
  await expect.poll(() => rows(one)).toEqual([["both", "not sent"]]);
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await ask(one, { op: "sendAgain", key: "k1" });
  expect(await rows(one)).toEqual([["both", "not sent"]]);
  expect(await one.worker.evaluate(() => (globalThis as any).givenUp)).toBe(2);
});

/// Has the messages' database say it is damaged until it is deleted: it
/// doesn't open ("shut"), or the message `torn` can't be read, nor with
/// `keys` any list of keys it is in. `stops`: what a repair does to it never
/// ends, once it was deleted or before.
const damaged = ({ worker }: Tab, torn: number | "shut", stops: "after" | "before" | null = null, keys = false) =>
  worker.evaluate(
    ([torn, stops, keys]) => {
      let bad = true;
      const broken = () => {
        const failed: any = { error: new DOMException("Internal error.", "UnknownError") };
        setTimeout(() => failed.onerror?.());
        return failed;
      };
      const open = indexedDB.open.bind(indexedDB);
      indexedDB.open = (name: string, version?: number) => (bad && torn === "shut" && name === "moose-history" ? broken() : open(name, version));
      const drop = indexedDB.deleteDatabase.bind(indexedDB);
      indexedDB.deleteDatabase = (name: string) => {
        if (name !== "moose-history") return drop(name);
        (globalThis as any).deletes = true;
        if (stops === "before") return {} as IDBOpenDBRequest;
        bad = false;
        const deleting = drop(name);
        return stops ? ({} as IDBOpenDBRequest) : deleting;
      };
      if (torn === "shut") return;
      for (const how of ["get", "getAll", ...(keys ? (["getAllKeys"] as const) : [])] as const) {
        const real = IDBObjectStore.prototype[how] as any;
        (IDBObjectStore.prototype as any)[how] = function (this: IDBObjectStore, of: any, ...more: unknown[]) {
          const covers = (key: unknown[]) => (of instanceof IDBKeyRange ? of.includes(key) : !of || indexedDB.cmp(of, key) === 0);
          const its = bad && this.name === "messages" && covers(["here.example/7", "root 7", 1, torn]);
          return its ? broken() : real.call(this, of, ...more);
        };
      }
    },
    [torn, stops, keys] as const,
  );
const warns = ({ worker }: Tab): Promise<string | null> => worker.evaluate(() => (globalThis as any).inside.accountWarning());
const repairs = ({ worker }: Tab): Promise<number | null | string> =>
  worker.evaluate(() => (globalThis as any).inside.serve({ op: "repairMessages" }).catch((e: Error) => e.message));
/// An account with three messages kept, in a tab whose database is damaged as
/// `damaged` says.
async function withDamage(context: BrowserContext, torn: number | "shut", stops: "after" | "before" | null = null, events = [message(1, "one"), message(2, "two"), message(3, "three")], more: (before: Tab) => Promise<unknown> = async () => {}, keys = false): Promise<Tab> {
  await device(context);
  const before = await tab(context);
  await says(before, HOME, { space: "7", events });
  expect(await keeps(before)).toEqual(events.map((m) => m.text).sort());
  await more(before);
  await save(before);
  await before.page.close();
  const app = await loaded(context);
  await damaged(app, torn, stops, keys);
  expect(await starts(app)).toBe(true);
  await expect.poll(() => warns(app), { timeout: 10_000 }).toContain("are damaged");
  return app;
}

test("damaged messages are left as they are where the device lacks the room to save them", async ({ context }) => {
  const app = await withDamage(context, 2);
  await app.page.evaluate(() => void ((globalThis as any).free = 100_000_000));
  expect(await repairs(app)).toContain("on this device first. Nothing was changed.");
  expect(await app.worker.evaluate(() => (globalThis as any).deletes)).toBeUndefined();
  await app.page.evaluate(() => void ((globalThis as any).free = 1e12));
  expect(await repairs(app)).toBe(2);
});

for (const [torn, saved, left] of [[2, 3, ["later", "meanwhile", "one", "three"]], ["shut", 0, ["later", "meanwhile"]]] as const) {
  test(`damaged messages are made anew as the person asks, with ${saved} of 4 that can still be read`, async ({ context }) => {
    const app = await withDamage(context, torn);
    await says(app, HOME, { space: "7", events: [message(4, "meanwhile")] });
    expect(await app.worker.evaluate(() => (globalThis as any).deletes)).toBeUndefined();
    expect(await repairs(app)).toBe(saved);
    // Until the page starts again it waits beside the account.
    await says(app, HOME, { space: "7", events: [message(5, "later")] });
    await expect.poll(() => shows(app)).toContain("later");
    await save(app);
    await app.page.close();
    const next = await tab(context);
    await expect.poll(() => keeps(next)).toEqual(left);
    // It has no session, and says so.
    expect(await warns(next)).not.toContain("damaged");
    // Found again as well.
    if (saved > 0) {
      const finds = () => next.worker.evaluate((where) => (globalThis as any).inside.kept().search([{ where, root: "root 7", channels: [1] }], "three", 10, () => true).then((r: any) => r.hits.length), ROOM);
      await expect.poll(finds).toBe(1);
    }
    const kept = await next.worker.evaluate(async () => {
      const db: IDBDatabase = await new Promise((done) => (indexedDB.open("moose").onsuccess = (e: any) => done(e.target.result)));
      const asked = db.transaction("kv").objectStore("kv").getAllKeys();
      return new Promise<unknown[]>((done) => (asked.onsuccess = () => (db.close(), done(asked.result))));
    });
    expect(kept.filter((key) => String(key).startsWith("rescue"))).toEqual([]);
  });
}

for (const [stops, left] of [["before", ["one", "three", "two"]], ["after", ["one", "three"]]] as const) {
  test(`a repair of the messages cut short ${stops} the old ones are deleted loses nothing that was saved`, async ({ context }) => {
    test.setTimeout(30_000);
    const app = await withDamage(context, 2, stops);
    await app.worker.evaluate(() => void (globalThis as any).inside.serve({ op: "repairMessages" }).catch(() => {}));
    await expect.poll(() => app.worker.evaluate(() => (globalThis as any).deletes), { timeout: 10_000 }).toBe(true);
    await app.page.waitForTimeout(300);
    await app.page.close();
    // It goes on at the next start, by itself: the person asked for it.
    const next = await tab(context);
    await expect.poll(() => keeps(next)).toEqual(left);
  });
}

test("messages whose keys can't be listed are saved many at a time, and a start that puts them back says how far it is", async ({ context }) => {
  test.setTimeout(30_000);
  const events = Array.from({ length: 30 }, (_, i) => message(i + 1, `m${i + 1}`));
  const app = await withDamage(context, 2, "after", events, undefined, true);
  await app.worker.evaluate(() => {
    const all = globalThis as any;
    all.parts = [];
    const { put } = IDBObjectStore.prototype;
    IDBObjectStore.prototype.put = function (this: IDBObjectStore, value: any, ...key: [IDBValidKey?]) {
      if (value?.rows) all.parts.push(value.rows.length);
      return put.call(this, value, ...key);
    };
    void all.inside.serve({ op: "repairMessages" }).catch(() => {});
  });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).deletes), { timeout: 10_000 }).toBe(true);
  const parts: number[] = await app.worker.evaluate(() => (globalThis as any).parts);
  expect(parts.reduce((sum, n) => sum + n, 0)).toBe(29);
  expect(parts.length).toBeLessThan(5);
  await app.page.waitForTimeout(300);
  await app.page.close();
  const next = await loaded(context);
  await next.worker.evaluate(() => {
    const all = globalThis as any;
    all.told = [];
    const say = all.postMessage.bind(all);
    all.postMessage = (said: any, ...more: any[]) => {
      if (said.type === "puttingBack") all.told.push(said.part);
      return say(said, ...more);
    };
  });
  expect(await starts(next)).toBe(true);
  expect(await next.worker.evaluate(() => (globalThis as any).told[0])).toBe(0);
  await expect.poll(() => keeps(next).then((kept) => kept.length)).toBe(29);
});

test("what a repair cut short brings back was written through, and stays gone where it was deleted meanwhile", async ({ context }) => {
  test.setTimeout(30_000);
  const events = [message(1, "root"), message(2, "torn"), message(3, "reply", { thread: { id: 1, hash: "h1" } }), message(4, "stays")];
  // Of a place the person left on the older version.
  const more = (before: Tab) => kept(before, [message(9, "left")], "left.example/3", "root 3");
  const app = await withDamage(context, 2, "after", events, more);
  await app.worker.evaluate(() => {
    const all = globalThis as any;
    all.parts = [];
    const { put } = IDBObjectStore.prototype;
    IDBObjectStore.prototype.put = function (this: IDBObjectStore, value: any, ...key: [IDBValidKey?]) {
      if (String(key[0]).startsWith("rescue")) all.parts.push(this.transaction.durability);
      return put.call(this, value, ...key);
    };
    void all.inside.serve({ op: "repairMessages" }).catch(() => {});
  });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).deletes), { timeout: 10_000 }).toBe(true);
  const parts: string[] = await app.worker.evaluate(() => (globalThis as any).parts);
  expect(parts.length).toBeGreaterThan(2);
  expect(new Set(parts)).toEqual(new Set(["strict"]));
  await app.page.waitForTimeout(300);
  await app.page.close();
  // The older version heard that the root was deleted, and had nothing of it.
  const next = await loaded(context);
  await next.worker.evaluate(() => ((globalThis as any).deletedByLog = [[1, 1]]));
  expect(await starts(next)).toBe(true);
  await expect.poll(() => shows(next)).toEqual(["stays"]);
  await expect.poll(() => keeps(next)).toEqual(["stays"]);
  const onDisk = () =>
    next.worker.evaluate(async () => {
      const keys = (name: string, store: string) =>
        new Promise<unknown[]>((done) => {
          indexedDB.open(name).onsuccess = (e: any) => {
            const db: IDBDatabase = e.target.result;
            const asked = db.transaction(store).objectStore(store).getAllKeys();
            asked.onsuccess = () => (db.close(), done(asked.result));
          };
        });
      const rescue = (await keys("moose", "kv")).filter((key) => String(key).startsWith("rescue"));
      return [rescue, (await keys("moose-history", "messages")).map((key: any) => key[0])];
    });
  await expect.poll(onDisk).toEqual([[], [ROOM]]);
});

test("what its writer deleted, or this device removed, stays gone after a repair cut short, and the server is asked for older deletions", async ({ context }) => {
  test.setTimeout(30_000);
  const events = [
    message(1, "words gone"),
    message(2, "torn"),
    message(3, "words removed here"),
    message(4, "newer words", { edit: { target: 1 }, targetRef: "r1" }),
    message(5, "words that stay"),
  ];
  // Heard of while the repair's messages lay beside the account.
  const more = (before: Tab) =>
    before.worker.evaluate(() => {
      const saved = (globalThis as any).inside.saved();
      saved.deleted = ["bea:r1"];
      saved.hidden = ["bea:r3"];
    });
  const app = await withDamage(context, 2, "after", events, more);
  await app.worker.evaluate(() => void (globalThis as any).inside.serve({ op: "repairMessages" }).catch(() => {}));
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).deletes), { timeout: 10_000 }).toBe(true);
  await app.page.waitForTimeout(300);
  await app.page.close();
  const next = await tab(context);
  await expect.poll(() => shows(next)).toEqual(["", "", "words that stay"]);
  await expect.poll(() => keeps(next)).toEqual(["", "", "words that stay"]);
  const finds = () => next.worker.evaluate((where) => (globalThis as any).inside.kept().search([{ where, root: "root 7", channels: [1] }], "words", 10, () => true).then((r: any) => r.hits.map((h: any) => h.id)), ROOM);
  await expect.poll(finds).toEqual([5]);
  expect(await next.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.heardAgain, ROOM)).toEqual([[1, 1]]);
});

test("what was kept of a community left goes at the next start where the app closed before it did", async ({ context }) => {
  await device(context);
  const before = await tab(context);
  await kept(before, [message(1, "left")], "left.example", "root 3");
  await kept(before, [message(1, "left")], "unknown.example", "root 4");
  await before.worker.evaluate(() => void (globalThis as any).inside.saved().list.push({ server: "left.example", addedAt: 1, removedAt: 2 }));
  await save(before);
  await before.page.close();
  const next = await tab(context);
  await expect.poll(() => next.worker.evaluate(() => (globalThis as any).inside.kept().places())).toEqual(["unknown.example"]);
});

test("damaged messages aren't touched while the app is open elsewhere, nor said to be damaged where the disk is only full", async ({ context }) => {
  const app = await withDamage(context, 2);
  const other = await context.newPage();
  await other.goto(origin);
  await other.evaluate(() => void navigator.locks.request("moose-tab-another", () => new Promise(() => {})));
  expect(await repairs(app)).toContain("open elsewhere");
  expect(await app.worker.evaluate(() => (globalThis as any).deletes)).toBeUndefined();
  await other.close();
  await app.page.close();

  const full = await loaded(context);
  await damaged(full, "shut");
  await fills(full, true, "bytes");
  expect(await starts(full)).toBe(true);
  await full.page.waitForTimeout(2_000);
  expect(await warns(full)).toContain("can't be stored on this device right now");
  expect(await repairs(full)).toContain("nothing to repair");
});

test("what a server has due in more than 24 days isn't looked at all the time until then", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const ticks = await app.worker.evaluate(async (room) => {
    const { session } = (globalThis as any).inside.sessionOf(room);
    let ticks = 0;
    const { tick } = session;
    session.tick = (now: number) => ((ticks += 1), tick?.call(session, now));
    session.next_wakeup = () => Date.now() + 40 * 86_400_000;
    // Has it ask when to be woken.
    await (globalThis as any).inside.serve({ op: "send", conversation: room, key: "k", channel: 1, text: "hello" });
    await new Promise((done) => setTimeout(done, 300));
    return ticks;
  }, ROOM);
  expect(ticks).toBe(0);
});

test("what a person confirms is what they were shown, or nothing is done", async ({ context }) => {
  const key = (n: number) => Buffer.alloc(32, n).toString("base64url");
  const hex = (n: number) => Buffer.alloc(32, n).toString("hex");
  const doubt = { address: "bea@there.example", name: "Bea", held: { key: key(1), recovery: "" }, seen: { key: key(2), recovery: "" }, from: { kind: "home" }, at: 1, shown: true };
  await device(context, false, { recovery: "K1", recoveryMadeAt: Date.now(), keyDoubts: [doubt] });
  const app = await tab(context);
  const look = <T>(of: string): Promise<T> => app.worker.evaluate((of) => (0, eval)(`(${of})`)((globalThis as any).inside), of);

  // Two keys, of which another has come meanwhile.
  await expect(ask(app, { op: "keyDoubtDone", address: doubt.address, held: hex(1), seen: hex(3) })).rejects.toThrow("has just changed");
  expect(await look("(i) => !!i.saved().keyDoubts[0].done")).toBe(false);
  await ask(app, { op: "keyDoubtDone", address: doubt.address, held: hex(1), seen: hex(2) });
  expect(await look("(i) => !!i.saved().keyDoubts[0].done")).toBe(true);

  // A friend request whose place another took.
  await look(`(i) => void i.waits([{ id: 5, identity: "${key(4)}", hex: "${hex(4)}", address: "eve@there.example", name: "Eve", sentAt: 1 }])`);
  await expect(ask(app, { op: "answerRequest", id: 5, identity: hex(1), accept: true })).rejects.toThrow("another request by now");
  expect(await look("(i) => i.requests().length")).toBe(1);

  // An account that another link sent.
  await look(`(i) => void i.sent({ token: "t", name: "mallory", vaultKey: "v" })`);
  await expect(ask(app, { op: "linkUse", address: "ada@here.example" })).rejects.toThrow("Start linking again.");

  // The recovery key, changed since it was shown.
  await app.worker.evaluate(() => void ((globalThis as any).documents = { "": { recovery: "public of K2" }, moved: { version: 2, address: "ada@new.example", devices: [{ device: "device" }] } }));
  await expect(ask(app, { op: "recoverySaved", key: "K1" })).rejects.toThrow("isn't your recovery key any more");
  expect(await look("(i) => i.saved().recovery")).toBe("K1");

  // A move to another place than the one asked about.
  await look(`(i) => { i.saved().heardMove = "moved"; i.moveAsked(); }`);
  await expect(ask(app, { op: "followMove", heard: true, address: "ada@old.example", removed: false })).rejects.toThrow("has just changed");
  await expect(ask(app, { op: "followMove", heard: true, address: "ada@new.example", removed: true })).rejects.toThrow("has just changed");
  expect(await look("(i) => [i.saved().heardMove, i.saved().moveMine ?? false]")).toEqual(["moved", false]);
});

test("what a person confirms as they were shown it is done", async ({ context }) => {
  const key = (n: number) => Buffer.alloc(32, n).toString("base64url");
  const hex = (n: number) => Buffer.alloc(32, n).toString("hex");
  await device(context, false, {
    ...{ identity: JSON.stringify({ document: "", identitySeed: "seed" }), recovery: "K1", recoveryMadeAt: Date.now() },
    // A friend before, whose conversation goes on.
    friends: [{ identity: key(4), address: "eve@here.example", name: "Eve", dm: ROOM, addedAt: 1, removedAt: 2 }],
  });
  const app = await tab(context);
  const look = <T>(of: string): Promise<T> => app.worker.evaluate((of) => (0, eval)(`(${of})`)((globalThis as any).inside), of);
  await app.worker.evaluate(
    ([key, hex]) => {
      const g = globalThis as any;
      const own = { recovery: "public of K1", devices: [{ device: "device", label: "", issuedAt: 1 }] };
      // By a name of its own: what "" says is read already.
      g.documents = { own, moved: { ...own, version: 2, address: "ada@new.example" } };
      g.people = { eve: { identity: key, hex, name: "Eve", address: "eve@here.example", version: 1, held: { key, recovery: "" } } };
      g.marks = true;
      g.asked = [];
      g.fetch = async (path: string, how: RequestInit = {}) => {
        const asked = `${how.method ?? "GET"} ${path}`;
        g.asked.push(asked);
        if (asked === "GET /.well-known/moose/id/eve") return new Response("eve");
        if (asked === "GET /v1/account/vault") return Response.json({ items: g.items });
        if (asked === `PUT /v1/inbox/contacts/${key}` || /^DELETE \/v1\/inbox\/\d+$/.test(asked) || asked === "PUT /v1/account/session") return new Response(null, { status: 204 });
        throw new TypeError("offline");
      };
      g.inside.saved().token = "a session";
      g.inside.saved().identity = JSON.stringify({ document: "own", identitySeed: "seed" });
    },
    [key(4), hex(4)] as const,
  );
  const asked = () => app.worker.evaluate(() => (globalThis as any).asked as string[]);

  // Two friend requests: one refused, one taken.
  const eve = `identity: "${key(4)}", hex: "${hex(4)}", address: "eve@here.example", name: "Eve", sentAt: 1`;
  await look(`(i) => void i.waits([{ id: 5, identity: "${key(3)}", hex: "${hex(3)}", address: "dan@here.example", name: "Dan", sentAt: 1 }, { id: 6, ${eve} }])`);
  await ask(app, { op: "answerRequest", id: 5, identity: hex(3), accept: false });
  expect(await look("(i) => i.requests().map((r) => r.id)")).toEqual([6]);
  await ask(app, { op: "answerRequest", id: 6, identity: hex(4), accept: true });
  expect(await look("(i) => i.requests().length")).toBe(0);
  expect(await look("(i) => i.saved().friends.map((f) => [f.identity, f.removedAt ?? null])")).toEqual([[key(4), null]]);
  expect(await asked()).toEqual(expect.arrayContaining(["DELETE /v1/inbox/5", `PUT /v1/inbox/contacts/${key(4)}`, "DELETE /v1/inbox/6"]));

  // The recovery key as it is, with the space a paste leaves around it.
  await ask(app, { op: "recoverySaved", key: " K1 " });
  expect(await look("(i) => i.saved().recovery")).toBe(null);

  // The account a link sent, to a device that is signed out of it.
  await look(`(i) => {
    globalThis.items = i.sealedLists("v", { identitySeed: "seed", document: "", list: [], friends: [], conversations: [] }, "a seed");
    i.sent({ token: "another session", name: "ada", vaultKey: "v" });
  }`);
  await ask(app, { op: "linkUse", address: await look<string>("() => `ada@${location.host}`") });
  expect(await look("(i) => [i.saved().token, i.saved().vaultKey]")).toEqual(["another session", "v"]);

  // The move they were asked about; then the same, asked of what this device
  // already followed and nobody vouched for.
  await look(`(i) => { i.saved().heardMove = "moved"; i.moveAsked(); }`);
  await ask(app, { op: "followMove", heard: true, address: "ada@new.example", removed: false });
  const moved = "(i) => [i.saved().heardMove ?? null, i.saved().moveMine ?? false, JSON.parse(i.saved().identity).document]";
  expect(await look(moved)).toEqual([null, true, "moved"]);
  await look("(i) => void delete i.saved().moveMine");
  await ask(app, { op: "followMove", heard: false, address: "ada@new.example", removed: false });
  expect(await look(moved)).toEqual([null, true, "moved"]);
});

test("a new device signs in to the account a link sent it, as shown", async ({ context }) => {
  const app = await loaded(context);
  const used = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    await g.inside.serve({ op: "init" });
    const own = { address: `ada@${location.hostname}`, devices: [{ device: "device", label: "", issuedAt: 1 }] };
    g.documents = { "": own, AQID: own };
    const items = g.inside.sealedLists("a vault key", { identitySeed: "seed", document: "", list: [], friends: [], conversations: [] }, "a seed").map((i: object) => ({ version: 1, ...i }));
    g.fetch = async (path: string) => {
      if (path === "/v1/account/vault") return Response.json({ items });
      if (path === "/.well-known/moose/id/ada") return new Response(Uint8Array.of(1, 2, 3));
      throw new TypeError("offline");
    };
    const linked = { token: "t", name: "ada", vaultKey: "a vault key" };
    await g.inside.store().saveSigningIn({ deviceSeed: "s", deviceKey: "device", certificate: "c", certified: "ada", linked });
    const shown = `ada@${location.host}`;
    const other = await g.inside.serve({ op: "linkUse", address: "mallory@here.example" }).then(() => "used", (e: Error) => e.message);
    const before = !!g.inside.saved();
    await g.inside.serve({ op: "linkUse", address: shown });
    return { other, before, token: g.inside.saved().token, waits: await g.inside.store().loadSigningIn() };
  });
  expect(used).toEqual({ other: "Start linking again.", before: false, token: "t", waits: null });
});
