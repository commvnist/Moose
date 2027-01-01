// What the app's worker does between its engines and its disk: the worker
// itself in a real browser, with the real disk, on a stand-in engine
// (tests/fake/engine.ts), with no server. Each page is a tab of its own.

import { test, expect, type Browser, type BrowserContext, type Page, type Worker } from "@playwright/test";
import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import type { ChatMessage } from "../src/shared/protocol";
import { fold } from "../src/shared/rich";
import { pinned, repliesOf } from "../src/shared/threads";
import { snapshotOf, type Part } from "./fake/engine";
import { chance } from "./nasty";
import { watchConsole } from "./console";
import { FIREFOX, lasting, lastingContext, SAFARI, saidIn, WEBKIT } from "./engine";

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
/// Put after it: what a test asks of it and looks at. `stores` is here as an
/// import() from a test's own code in a worker crashes the page in Firefox.
const INSIDE = `
import * as stores from "./shared/store";
import { placeConversation } from "./worker/placing";
import { readProfile } from "./worker/profiles";
globalThis.inside = { stores, fetchFile: (where, channel, message, index) => fileSvc.fetchFile(where, channel, message, index), goneThread, homeScreen, afterKept, startDms, saved: () => saved, serve, sessionOf, conns, spaceConn, saver, communityCards, finishAccount, readyForAccount, takeNewKeys, sweepDue, keptEdits, keepEdit, editKey, fileSecrets: { get: (...args) => fileSvc.getSecret(...args), set: (...args) => fileSvc.setSecret(...args), delete: (where, channel, message) => fileSvc.moveSecrets(where, channel, { id: message, attachments: [{}] }, null) }, signInWith, placeConversation, sealedLists, wipeTraces: () => fileSvc.wipeTraces(), spans: (room) => sessionOf(room).screen.spans, accountWarning, keepOpen, ended, owed, TAB, profiles: profilesRead, push, readProfile, storeProfile, kept: () => history, store: () => store, offer, tellFriends, enqueue, flushOutbox, doorFrom, doorsOfFriends, setFriend, enter, joinConversation, askHostState, askHost, forgetKept, lostIn, uploadsFor: (where) => fileSvc.uploadsFor(where), openListed, startConversation, joinAt, networkOf, learnProfileKey, syncInbox, lockToRecovery, profileKeys: () => saved.profileKeys ?? {} };
/// Requests that wait, that the home was asked of a move, and an account a
/// link sent.
Object.assign(inside, { rejoin, fail, waits: (r) => setRequests(r), requests: () => requests, moveAsked: () => (moveAsked = true), sent: (a) => (sentAgain = a) });
/// Whether a founding invite of this secret is shown, and what a link's relay
/// gives; and signing in with a recovery key.
Object.assign(inside, { invitesOf, saidForMove: () => saidForMove, signInRecovery, sureOfAccount, invitesShown: (secret) => namesRoot("https://own.example/invite#" + secret), relayed: (link) => relayGet((linking = link), 1) });
Object.assign(inside, { badges, readNotices, joiningOf, lookForKeyChange, uploads: { values: () => fileSvc.allUploads().values(), get: (id) => fileSvc.get(id) }, unsentOf: (key) => unsent.get(key) });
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
  const asked = readdirSync(path("../src"), { recursive: true })
    .map((f) => String(f).replaceAll("\\", "/"))
    .filter((f) => f.endsWith(".ts") && !f.startsWith("wasm/"))
    .flatMap((f) => [...readFileSync(path(`../src/${f}`), "utf8").matchAll(/\{([^}]*)\} from "(?:\.\.?\/)+wasm\/moose_wasm\.js"/g)]);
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
          if (id.endsWith("/moose_wasm.js")) return path("./fake/engine.ts");
          if (id.includes("moose_wasm_bg.wasm")) return "\0no-wasm";
        },
        load: (id) => (id === "\0no-wasm" ? "export default ''" : undefined),
        transform(code, id) {
          if (id.endsWith("/fake/engine.ts"))
            return code + missing.map((n) => `\nexport const ${n} = () => { throw new Error("${n}: not in the stand-in"); };`).join("");
          // One file that takes for ever.
          if (id.includes("/src/hidden.worker.ts")) return `addEventListener("message", ({ data }) => { while (data.file.name === "endless.jpg"); });${code}`;
          // As in an installed app, for a worker named so.
          if (id.includes("/src/shared/disk.ts")) return code.replace(/import\.meta\.env\?\.VITE_MOOSE_PACKAGED === "1"/, 'location.search.includes("packaged")');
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
      // As the worker does as it starts: until told, the store waits 3 s.
      const disk = "/src/shared/disk.ts";
      const { setApp } = await import(disk);
      setApp(() => Promise.resolve(undefined), () => Promise.resolve("done"));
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
    [HOME, [ROOM, OTHER], followed ? HUB : "", "/src/shared/store.ts", "/tests/fake/engine.ts", more] as const,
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
    const cleaning = "/src/shared/cleaning.ts";
    const { cleaners } = await import(cleaning);
    const leaving = "/src/shared/leaving.ts";
    const { leavingHere } = await import(leaving);
    const worker = new Worker(url, { type: "module" });
    const said = [] as string[];
    Object.assign(globalThis, { worker, said });
    worker.addEventListener("message", ({ data }) => (said.push(data.type), data.type === "drafts" && Object.assign(globalThis, { drafts: data.drafts })));
    const clean = cleaners((id: string, answer: unknown) => worker.postMessage({ id: -1, request: { op: "cleanAnswer", id, answer } }), "not loaded");
    const answers = (id: string, answer: object | false | undefined) => worker.postMessage({ id: -1, request: { op: "systemAnswer", id, answer: answer || { error: "none" } } });
    // As the page of a browser, which can't say how much of the disk is free, nor mend its files; `free` and `files` are what an app's page says, or `app`.
    worker.addEventListener("message", async ({ data }) => {
      if (data.type === "system" && data.call.startsWith("leaving")) answers(data.id, leavingHere?.(data.call));
      if (data.type === "system" && /^(freeSpace|mend)/.test(data.call)) {
        const { free, files, ways, app } = globalThis as { free?: number; files?: object; ways?: Record<string, object>; app?: (call: string) => Promise<object> };
        const answer = data.call === "freeSpace" ? free !== undefined && { bytes: free } : app ? await app(data.call) : (ways?.[data.call] ?? ways?.[data.call.split(" ")[0]] ?? files);
        if (data.call !== "freeSpace") ((globalThis as { told?: string[] }).told ??= []).push(data.call);
        answers(data.id, answer);
      }
      if (data.type === "clean") clean(data);
    });
  }, script);
  const worker = await started;
  await expect.poll(() => worker.evaluate(() => "inside" in globalThis), { timeout: 30_000 }).toBe(true);
  await worker.evaluate(() => {
    const g = globalThis as any;
    /// Waits until `is` says so, for ten seconds at most: what is expected after says what is missing.
    g.until = async (is: () => unknown) => {
      for (const from = Date.now(); !is() && Date.now() - from < 10_000; ) await new Promise((next) => setTimeout(next, 20));
    };
    /// Waits until each file chosen in `room` can go, or can't be cleaned.
    g.uploaded = (room: string) => g.until(() => g.inside.uploadsFor(room).every((u: any) => u.ready || u.hidden === "stuck"));
  });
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
/// The age of a message that is to go in some minutes: a busy machine takes
/// more than seconds from making it to looking at it.
const NEARLY_A_DAY = 86_000;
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
      day(1, "over", NEARLY_A_DAY),
      day(2, "answered", NEARLY_A_DAY),
      day(3, "over, edited", 80_000, { edit: { target: 1 }, targetRef: "r1" }),
      day(4, "an answer", 80_000, { replyTo: 2, targetRef: "r2" }),
    ],
  });
  expect(await shows(one)).toEqual(["over", "answered", "over, edited", "an answer"]);
  await later(one, 500);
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
  const events = [...many(1, 3, (id) => message(id, `stays ${id}`)), ...many(4, 63, (id) => day(id, "goes", NEARLY_A_DAY))];
  await kept(one, events);
  await one.page.close();
  // The newest are read, and what stays isn't among them.
  const two = await tab(context);
  await says(two, HOME, { space: "7", clock: { serverAhead: 0 } });
  await expect.poll(() => shows(two)).toHaveLength(50);
  expect(await shows(two)).not.toContain("stays 3");
  await later(two, 500);
  await expect.poll(() => shows(two)).toEqual(["stays 1", "stays 2", "stays 3"]);
  await two.page.close();
  const three = await tab(context);
  // More of them that draw nothing, as reactions.
  await kept(three, [...events, ...many(64, 123, (id) => day(id, "", NEARLY_A_DAY, { reaction: { target: 3, emoji: "x", remove: false }, targetRef: "r3" }))]);
  await three.page.close();
  // With no word from the server, they aren't deleted, and not in the way.
  const four = await tab(context);
  await expect.poll(() => shows(four)).toContain("goes");
  await four.worker.evaluate(() => (globalThis as any).inside.sweepDue());
  await later(four, 500);
  await expect.poll(() => shows(four)).toEqual(["stays 1", "stays 2", "stays 3"]);
  expect(await keeps(four)).toContain("goes");
  // Over already at the start.
  await kept(four, many(4, 123, (id) => day(id, "goes", 90_000)));
  await four.page.close();
  const five = await tab(context);
  await expect.poll(() => shows(five)).toEqual(["stays 1", "stays 2", "stays 3"]);
});

test("a place that a reply needs shows once it is known, without a server too", async ({ context }) => {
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
    const { History } = g.inside.stores;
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
    await (globalThis as any).uploaded(room);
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
      await g.uploaded(room);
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
    const unticked = chips();
    await inside.serve({ op: "send", conversation: room, key: "k2", channel: 1, text: "", files: [bad, good] });
    const early = { chips: chips(), waits: screen.pending.at(-1).waits };
    await new Promise((done) => setTimeout(done, 300));
    return { asked: session.roomAsked, bodies, sent, ticked, early, unticked, after: files().at(-1), notice: screen.notice };
  }, ROOM);
  expect(went.asked).toEqual(went.bodies);
  // The bad one only once as it is.
  expect(went.bodies.length).toBe(4);
  // Two bytes for its start, and the picture; and no name of its own.
  expect(went.sent).toEqual([[["photo.jpg", 12]]]);
  expect(went.ticked).toEqual([["bad.jpg", "stuck", true, false], ["photo.jpg", "goes", true, true]]);
  expect(went.unticked).toEqual([["bad.jpg", "goes", false, false], ["p.jpg", "goes", false, false]]);
  // Sent before they were uploaded, it waited for them, out of the composer.
  expect(went.early).toEqual({ chips: [], waits: { files: { sent: 0, total: expect.any(Number) } } });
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
    g.inside.push();
    await g.until(() => seen.includes("shown"));
    const orders: Record<string, string[]> = {};
    for (const request of [
      { op: "keyChangeSeen", identity: "00".repeat(32) },
      { op: "block", identity: "ab".repeat(32), name: "Mal" },
      { op: "unblock", identity: "ab".repeat(32) },
    ]) {
      seen = [];
      await g.onmessage({ data: { id: 9_999, request } });
      orders[request.op] = seen;
      await g.until(() => ["shown", "answered"].every((each) => seen.includes(each)));
    }
    return orders;
  });
  for (const [op, order] of Object.entries(orders)) {
    expect(order[0], op).toBe("kept");
    expect(order, op).toContain("shown");
    expect(order, op).toContain("answered");
  }
});

test("that a message wasn't sent shows only once its words are kept", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await ask(app, { op: "send", key: "once", channel: 1, text: "once", conversation: undefined });
  await app.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.marks = true;
    g.order = [];
    const row = () => g.inside.sessionOf("here.example").screen.pending[0];
    // Whichever write takes it.
    const at = g.inside.store();
    for (const name of ["changeWritten", "saveQueued", "save"]) {
      const write = at[name].bind(at);
      at[name] = async (...all: unknown[]) => {
        const failed = row()?.failed;
        await new Promise((done) => setTimeout(done, 300));
        const wrote = await write(...all);
        if (failed) g.order.push("kept");
        return wrote;
      };
    }
    const tell = g.postMessage.bind(g);
    g.postMessage = (said: any) => {
      if ((said.type === "screen" || said.type === "changes") && row()?.failed) g.order.push("shown");
      tell(said);
    };
  });
  await says(app, HUB, { space: "9", refuse: "once" });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).order.includes("shown"))).toBe(true);
  expect(await app.worker.evaluate(() => (globalThis as any).order[0])).toBe("kept");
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
      await g.uploaded(room);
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
    await g.uploaded(room);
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
  await expect.poll(() => one.worker.evaluate(() => (globalThis as any).carried)).toEqual([[["video.avi", 3]], [["video.avi", 3]]]);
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
    await g.until(() => sessionOf(room).screen.notice?.startsWith("f.jpg and") && g.chips().length === 1);
    await g.uploaded(room);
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
  await kept(one, [day(1, "not on screen", NEARLY_A_DAY, { sender: "me" }), ...many(2, 60, (id) => message(id, `stays ${id}`))]);
  await one.page.close();
  const two = await tab(context);
  await says(two, HOME, { space: "7", clock: { serverAhead: 0 }, events: [day(61, "with a file", NEARLY_A_DAY, { attachments: [file], sender: "me" }), day(62, "taken back", NEARLY_A_DAY)] });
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
  await later(two, 500);
  expect(await waits()).toEqual([false, false, false]);
  expect(await told(two)).toEqual([1, 61, 62]);
  expect(await shows(two)).not.toContain("");
  const left = await two.worker.evaluate((where) => (globalThis as any).inside.kept().count({ where, root: "root 7" }, 1, Infinity), ROOM);
  expect(left).toBe(59);
});

test("what lies before the messages shown is counted anew once some of it went", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await kept(one, [...many(1, 20, (id) => message(id, `stays ${id}`)), ...many(21, 30, (id) => day(id, "goes", NEARLY_A_DAY)), ...many(31, 90, (id) => message(id, `stays ${id}`))]);
  await one.page.close();
  const two = await tab(context);
  await says(two, HOME, { space: "7", clock: { serverAhead: 0 } });
  await expect.poll(() => shows(two)).toHaveLength(50);
  await ask(two, { op: "viewing", place: ROOM, channel: 1, visible: true });
  const before = () => two.worker.evaluate((room) => (globalThis as any).inside.spans(room)[1]?.before, ROOM);
  await expect.poll(before).toBe(40);
  await later(two, 500);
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

/// Has files take as long to upload as the test wants: `done` ends those begun,
/// and none waits after it.
const holdsUploads = ({ worker }: Tab) =>
  worker.evaluate(() => {
    const g = globalThis as any;
    const held: (() => void)[] = [];
    let through = false;
    g.givenUp = 0;
    g.done = () => ((through = true), held.splice(0).forEach((go) => go()));
    g.XMLHttpRequest = class {
      upload = {};
      status = 204;
      responseText = "";
      open() {}
      setRequestHeader() {}
      abort() {}
      send(this: any) {
        const go = () => (this.onload(), this.onloadend?.());
        if (through) setTimeout(go);
        else held.push(go);
      }
    };
  });
const attachTo = ({ worker }: Tab, name: string) =>
  worker.evaluate(([room, name]) => (globalThis as any).inside.serve({ op: "attach", conversation: room, channel: 1, file: new File(["words"], name, { type: "text/plain" }) }), [ROOM, name] as const);
const waitsFor = ({ worker }: Tab, key: string, place = ROOM) =>
  worker.evaluate(([room, key]) => (globalThis as any).inside.sessionOf(room).screen.pending.find((p: any) => p.key === key)?.waits ?? null, [place, key] as const);

test("a message waits for its files among the messages, lets others ahead, and goes by itself", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await holdsUploads(one);
  const file = await attachTo(one, "a.txt");
  await ask(one, { op: "send", key: "with it", channel: 1, text: "with it", files: [file] });
  expect(await waitsFor(one, "with it")).toEqual({ files: { sent: 0, total: expect.any(Number) } });
  expect(await one.worker.evaluate((room) => (globalThis as any).inside.uploadsFor(room), ROOM)).toEqual([]);
  await write(one, "after");
  expect(await sends(one)).toEqual(["after"]);
  await one.worker.evaluate(() => (globalThis as any).done());
  await expect.poll(() => sends(one)).toEqual(["after", "with it"]);
  expect(await waitsFor(one, "with it")).toBe(null);
});

test("a message that waits can be taken back with its files, which the server keeps, and is gone where it was kept", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await holdsUploads(one);
  const file = await attachTo(one, "a.txt");
  await write(one, "text alone");
  await ask(one, { op: "send", key: "with it", channel: 1, text: "with it", files: [file] });
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  expect(await ask(one, { op: "takeBack", key: "with it", clean: true })).toEqual({ files: [file] });
  expect(await one.worker.evaluate((room) => (globalThis as any).inside.uploadsFor(room).map((u: any) => u.name), ROOM)).toEqual(["a.txt"]);
  await one.worker.evaluate(() => (globalThis as any).done());
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  expect(await rows(one)).toEqual([["text alone", "on its way"]]);
  await one.page.close();
  await expect.poll(() => sends(two), { timeout: 20_000 }).toEqual(["text alone"]);
  expect(await rows(two)).toEqual([["text alone", "on its way"]]);
});

test("a message whose file can't be uploaded, or whose tab closed before that, isn't sent without it", async ({ context }) => {
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await holdsUploads(one);
  const file = await attachTo(one, "a.txt");
  await ask(one, { op: "send", key: "with it", channel: 1, text: "with it", files: [file] });
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await one.page.close();
  await expect.poll(() => rows(two), { timeout: 20_000 }).toEqual([["with it", "not sent"]]);
  const row = await two.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).screen.pending[0], ROOM);
  expect(row).toMatchObject({ filesGone: true, files: [{ name: "a.txt" }] });
  expect(row.waits).toBeUndefined();
  expect(await sends(two)).toEqual([]);
});

test("a message written during slow mode goes once that lets it, one at a time, also after its tab closed, and isn't lost where nobody may write any more", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  const slow = (app: Tab, seconds: number) => app.worker.evaluate((seconds) => void ((globalThis as any).slowFor = { 1: seconds }), seconds);
  const channel = { id: 1, slowmode: 5, canSend: true, canAttach: true, slowmodeExempt: false };
  for (const app of [one, two]) {
    await slow(app, 60);
    await app.worker.evaluate(
      ([room, channel]) => {
        const { screen } = (globalThis as any).inside.sessionOf(room);
        const view = screen.view;
        Object.defineProperty(screen, "view", { configurable: true, get: () => ({ ...view, community: { ...view?.community, channels: [(globalThis as any).channel ?? channel] } }), set: () => {} });
      },
      [ROOM, channel] as const,
    );
  }
  for (const text of ["first", "second"]) await write(one, text);
  expect((await waitsFor(one, "first")).until - Date.now()).toBeGreaterThan(50_000);
  expect(await waitsFor(one, "second")).toEqual({});
  // Written as the wait is over and before anything was looked at since.
  await slow(one, 0);
  await write(one, "third");
  expect(await sends(one)).toEqual(["first"]);
  expect(await waitsFor(one, "second")).toEqual({});
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await one.page.close();
  // The next tab goes on with all three.
  await expect.poll(() => rows(two), { timeout: 20_000 }).toEqual([["first", "on its way"], ["second", "on its way"], ["third", "on its way"]]);
  await slow(two, 0);
  await two.worker.evaluate((channel) => {
    (globalThis as any).channel = { ...channel, canSend: false };
    (globalThis as any).inside.push();
  }, channel);
  await expect.poll(() => rows(two)).toEqual([["first", "on its way"], ["second", "not sent"], ["third", "not sent"]]);
  expect(await two.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).screen.notice, ROOM)).toBe("A message wasn't sent: you can't write there any more.");
});

test("a message its server refuses for slow mode waits again, with its files, in a tab that knows of no wait too", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context);
  const [one, two] = [await tab(context), await tab(context)];
  for (const app of [one, two]) await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await slowChannels(one, { 1: 60 });
  await slowChannels(two, {});
  await write(one, "words");
  await write(one, "then");
  expect(await sends(one)).toEqual([]);
  await one.page.close();
  // Nothing it knows holds it back.
  await expect.poll(() => sends(two), { timeout: 20_000 }).toEqual(["words"]);
  const sentAs = () => two.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.map((t: any) => t.sendId), ROOM);
  const [first] = await sentAs();
  await two.worker.evaluate(() => void ((globalThis as any).slowFor = { 1: { last: Math.floor(Date.now() / 1000), seconds: 6 } }));
  await says(two, HOME, { space: "7", refuse: "words", wait: 6 });
  await expect.poll(() => rows(two)).toEqual([["words", "on its way"], ["then", "on its way"]]);
  const { until } = await waitsFor(two, "words");
  expect(until - Date.now()).toBeGreaterThan(2_000);
  expect(until - Date.now()).toBeLessThan(6_500);
  expect(await waitsFor(two, "then")).toEqual({});
  expect(await said(two)).toBe(null);
  await expect.poll(() => sends(two), { timeout: 15_000 }).toEqual(["words"]);
  expect(await sentAs()).toEqual([first]);
  await two.worker.evaluate(() => (globalThis as any).inside.saver.settled());

  // One of an earlier run, whose files only the server has.
  const file = { blob: "Ymxvag", readSecret: "c2VjcmV0", key: "a2V5", name: "a.jpg", type: "image/jpeg", size: 5, room: 5, width: 2, height: 3 };
  await two.worker.evaluate(
    ([room, file]) => {
      Object.assign(globalThis, { slowFor: { 2: 3 }, queuedAt: Math.floor(Date.now() / 1000) });
      const { session } = (globalThis as any).inside.sessionOf(room);
      session.send_content(2, JSON.stringify({ kind: "text", text: "picture", attachments: [file] }));
    },
    [ROOM, file] as const,
  );
  await says(two, HOME, { space: "7", refuse: "picture", wait: 3 });
  await expect.poll(() => rows(two)).toContainEqual(["picture", "on its way"]);
  expect((await sends(two)).includes("picture")).toBe(false);
  await two.worker.evaluate(() => {
    (globalThis as any).slowFor = {};
    (globalThis as any).inside.push();
  });
  await expect.poll(() => sends(two)).toContain("picture");
  const [went] = await two.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.filter((t: any) => t.text === "picture").map((t: any) => t.attachments), ROOM);
  const whole = [{ blob: file.blob, readSecret: file.readSecret, key: file.key, name: "a.jpg", size: 5, width: 2, height: 3 }];
  expect(went).toMatchObject(whole);

  // Refused for something else by then, it is tried again as it was: the same
  // file, though nothing of it is here.
  await says(two, HOME, { space: "7", refuse: "picture" });
  await expect.poll(() => rows(two)).toContainEqual(["picture", "not sent"]);
  const row = () => two.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).screen.pending.find((p: any) => p.text === "picture"), ROOM);
  expect((await row()).filesGone).toBeUndefined();
  await ask(two, { op: "sendAgain", key: (await row()).key });
  await expect.poll(() => sends(two)).toContain("picture");
  const [again] = await two.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.filter((t: any) => t.text === "picture").map((t: any) => t.attachments), ROOM);
  expect(again).toMatchObject(whole);

  // Its server hasn't got it any more: it is never sent without.
  await says(two, HOME, { space: "7", refuse: "picture", missing: true });
  await expect.poll(async () => (await row())?.filesGone).toBe(true);
  expect(await two.worker.evaluate(([room, key]) => (globalThis as any).inside.serve({ op: "sendAgain", key, conversation: room }).catch((e: Error) => e.message), [ROOM, (await row()).key] as const)).toBe("Its files are no longer here. Write it again, with them.");
  expect(await sends(two)).not.toContain("picture");
});

test("what is taken back never has a file keep its hidden data, whatever it was to do", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await holdsUploads(one);
  await one.worker.evaluate(() => (globalThis as any).done());
  await slowChannels(one, { 1: 60 });
  const chips = () => one.worker.evaluate((room) => (globalThis as any).inside.uploadsFor(room).map((u: any) => [u.name, u.clean]), ROOM);
  // The box is unticked for another file by then: that doesn't put it back.
  const cleaned = await attachTo(one, "b.txt");
  await ask(one, { op: "send", key: "b", channel: 1, text: "clean", files: [cleaned] });
  expect(await ask(one, { op: "takeBack", key: "b", clean: false })).toEqual({ files: [cleaned] });
  expect(await chips()).toEqual([["b.txt", true]]);
  await ask(one, { op: "unattach", id: cleaned });
  const attached = (clean: boolean) =>
    one.worker.evaluate(([room, clean]) => (globalThis as any).inside.serve({ op: "attach", conversation: room, channel: 1, clean, file: new File(["words"], "a.txt", { type: "text/plain" }) }), [ROOM, clean] as const);
  const file = await attached(false);
  await ask(one, { op: "send", key: "k", channel: 1, text: "with it", files: [file] });
  expect(await ask(one, { op: "takeBack", key: "k", clean: true })).toEqual({ files: [file] });
  expect(await chips()).toEqual([["a.txt", true]]);
  await ask(one, { op: "unattach", id: file });

  // Its hidden data was left in, and only its server has it: it can't be taken
  // out any more, so it isn't handed back.
  const picture = { blob: "Ymxvag", readSecret: "c2VjcmV0", key: "a2V5", name: "a.jpg", type: "image/jpeg", size: 5 };
  await one.worker.evaluate(() => ((globalThis as any).queuedAt = Math.floor(Date.now() / 1000)));
  await one.worker.evaluate(
    ([room, picture]) => (globalThis as any).inside.sessionOf(room).session.send_content(1, JSON.stringify({ kind: "text", text: "picture", attachments: [picture] })),
    [ROOM, picture] as const,
  );
  await says(one, HOME, { space: "7", refuse: "picture", wait: 60 });
  await expect.poll(() => rows(one)).toEqual([["picture", "on its way"]]);
  const key = await one.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).screen.pending[0].key, ROOM);
  expect(await ask(one, { op: "takeBack", key, clean: true })).toEqual({ files: [] });
  expect(await chips()).toEqual([]);
  expect(await rows(one)).toEqual([]);
});

/// What each tab's server has of the files given to it, by blob: their bytes,
/// and when they came. All tabs of a test have the same.
type Files = [blob: string, bytes: string, at: number][];
/// The app in a tab whose server keeps files, `ahead` ms from now, and holds
/// channel 1 back for `slow` seconds.
async function tabWithFiles(context: BrowserContext, files: Files, ahead: number, slow: number): Promise<Tab> {
  const app = await loaded(context);
  await app.worker.evaluate(
    async ([files, ahead, slow]) => {
      const g = globalThis as any;
      const real = Date.now.bind(Date);
      Object.assign(g, { ahead, slowFor: slow ? { 1: slow } : {}, through: true, held: [] });
      Date.now = () => real() + g.ahead;
      const hex = (b64: string) => [...atob(b64.replaceAll("-", "+").replaceAll("_", "/"))].map((c) => c.charCodeAt(0).toString(16).padStart(2, "0")).join("");
      const kept = new Map<string, [string, number]>(files.map(([blob, bytes, at]) => [blob, [bytes, at]]));
      const others = new BroadcastChannel("the server of this test");
      others.onmessage = ({ data: [blob, its] }) => (its ? kept.set(blob, its) : kept.delete(blob));
      const set = (blob: string, its: [string, number] | null) => (others.postMessage([blob, its]), its ? kept.set(blob, its) : kept.delete(blob));
      g.files = { all: () => [...kept].map(([blob, its]) => [blob, ...its]), remove: (blob: string) => set(hex(blob), null) };
      g.release = () => ((g.through = true), g.held.splice(0).forEach((go: () => void) => go()));
      g.XMLHttpRequest = class {
        upload = {};
        status = 204;
        responseText = "";
        url = "";
        gone = false;
        open(_: string, url: string) {
          this.url = url;
        }
        setRequestHeader() {}
        abort(this: any) {
          if (this.gone) return;
          this.gone = true;
          this.onabort?.();
          this.onloadend?.();
        }
        send(this: any, body: Blob) {
          const go = async () => {
            const sealed = new Uint8Array(await body.arrayBuffer());
            if (this.gone) return;
            this.gone = true;
            // As browsers do: all of it was sent before there is an answer.
            this.upload.onprogress?.({ loaded: body.size });
            this.status = g.refuses?.shift() ?? 204;
            if (this.status !== 204) return this.onload(), this.onloadend?.();
            set(this.url.split("/").at(-1)!, [String.fromCharCode(...sealed.slice(0, -16)), Date.now()]);
            this.onload();
            this.onloadend?.();
          };
          if (g.through) setTimeout(go);
          else g.held.push(go);
        }
      };
      await g.inside.serve({ op: "init" });
      await new Promise<void>((done) => g.inside.afterKept(done));
    },
    [files, ahead, slow] as const,
  );
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  return app;
}

test("a photo taken back that only its server has is said to be without its hidden data for good", async ({ context }) => {
  await device(context);
  const one = await tabWithFiles(context, [], 0, 3_600);
  const file = await one.worker.evaluate((room) => {
    const photo = new Uint8Array([0xff, 0xd8, 0xff, 0xfe, 0, 4, 71, 80, 0xff, 0xda, 0, 3, 1, 9, 9, 9, 0xff, 0xd9]);
    return (globalThis as any).inside.serve({ op: "attach", conversation: room, channel: 1, clean: true, file: new File([photo], "p.jpg", { type: "image/jpeg" }) });
  }, ROOM);
  const chips = ({ worker }: Tab) => worker.evaluate((room) => (globalThis as any).inside.uploadsFor(room).map((u: any) => [u.clean, !!u.cleaned]), ROOM);
  // While this device has what was chosen, it can still be put back.
  await expect.poll(() => chips(one)).toEqual([[true, false]]);
  await ask(one, { op: "send", key: "k", channel: 1, text: "with it", files: [file] });
  await expect.poll(async () => (await waitsFor(one, "k"))?.until).toBeTruthy();
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  const files = await one.worker.evaluate(() => (globalThis as any).files.all());
  await one.page.close();
  const two = await tabWithFiles(context, files, 0, 3_600);
  await expect.poll(async () => (await waitsFor(two, "k"))?.until).toBeTruthy();
  const { files: back } = await ask(two, { op: "takeBack", key: "k", clean: true });
  expect(back).toHaveLength(1);
  await ask(two, { op: "cleanUploads", ids: back, clean: false });
  expect(await chips(two)).toEqual([[true, true]]);
});

test("a file whose bytes all went but which its server refused isn't taken for one that is there", async ({ context }) => {
  await device(context);
  const one = await tabWithFiles(context, [], 0, 0);
  await one.worker.evaluate(() => Object.assign(globalThis, { through: false, refuses: [507] }));
  const file = await attachTo(one, "a.txt");
  await ask(one, { op: "send", key: "k", channel: 1, text: "with it", files: [file] });
  await one.worker.evaluate(() => (globalThis as any).until(() => (globalThis as any).held.length > 0));
  await one.worker.evaluate(() => (globalThis as any).release());
  await expect.poll(() => rows(one)).toEqual([["with it", "not sent"]]);
  expect(await one.worker.evaluate(() => (globalThis as any).files.all())).toEqual([]);
  await ask(one, { op: "sendAgain", key: "k" });
  await expect.poll(() => sends(one)).toEqual(["with it"]);
  expect(await one.worker.evaluate(() => (globalThis as any).files.all().map(([, bytes]: [string, string]) => bytes))).toEqual(["words"]);
});

test("the files of a message taken back in one tab aren't given up by another that showed it", async ({ context }) => {
  await device(context);
  const one = await tabWithFiles(context, [], 0, 3_600);
  const file = await attachTo(one, "a.txt");
  await ask(one, { op: "send", key: "k", channel: 1, text: "with it", files: [file] });
  await expect.poll(async () => (await waitsFor(one, "k"))?.until).toBeTruthy();
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  const all = ({ worker }: Tab) => worker.evaluate(() => (globalThis as any).files.all());
  const files = await all(one);
  expect(files).toHaveLength(1);
  const two = await tabWithFiles(context, files, 0, 3_600);
  await expect.poll(() => rows(two)).toEqual([["with it", "on its way"]]);
  expect(await ask(one, { op: "takeBack", key: "k", clean: true })).toEqual({ files: [file] });
  await expect.poll(() => rows(two)).toEqual([]);
  await two.worker.evaluate(() => new Promise((done) => setTimeout(done, 300)));
  expect(await all(one)).toEqual(files);
  expect(await all(two)).toEqual(files);
});

test("a message with files that waits for slow mode goes on waiting after the app was closed, and goes with them", async ({ context }) => {
  await device(context);
  const one = await tabWithFiles(context, [], 0, 3_600);
  const file = await attachTo(one, "a.txt");
  await ask(one, { op: "send", key: "k", channel: 1, text: "with it", files: [file] });
  await expect.poll(async () => (await waitsFor(one, "k"))?.until).toBeTruthy();
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  const files = await one.worker.evaluate(() => (globalThis as any).files.all());
  expect(files.map(([, bytes]: [string, string]) => bytes)).toEqual(["words"]);
  await one.page.close();
  const two = await tabWithFiles(context, files, 0, 3_600);
  await expect.poll(async () => (await waitsFor(two, "k"))?.until).toBeTruthy();
  expect(await rows(two)).toEqual([["with it", "on its way"]]);
  await two.worker.evaluate(() => {
    (globalThis as any).slowFor = {};
    (globalThis as any).inside.push();
  });
  await expect.poll(() => sends(two)).toEqual(["with it"]);
  const [went] = await two.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.map((t: any) => t.attachments), ROOM);
  expect(went).toEqual([expect.objectContaining({ name: "a.txt", size: 5, key: "its key", readSecret: "s", attachSecret: "YQ" })]);
  expect(Buffer.from(went[0].blob, "base64url").toString("hex")).toBe(files[0][0]);
});

test("whatever becomes of a message with files that waits, its reader gets what was chosen, or its writer is told", async ({ context }) => {
  test.setTimeout(240_000);
  await device(context);
  const roll = chance(Number(process.env.WALK_SEED ?? 28));
  const one = <T>(of: T[]) => of[Math.floor(roll() * of.length)];
  const HOURS = 3600_000;
  let [files, ahead, slow]: [Files, number, number] = [[], 0, 3_600];
  let app = await tabWithFiles(context, files, ahead, slow);
  const ends = { arrived: 0, told: 0 };
  const did = new Set<string>();
  for (let walk = 0; walk < Number(process.env.WALKS ?? 20); walk++) {
    const text = `walk ${walk}`;
    const chosen: Record<string, string> = Object.fromEntries(["a.txt", "b.txt"].map((name) => [name, `${name} of ${text}, ${Math.floor(roll() * 1e9)}`]));
    const path: string[] = [];
    const set = (what: Record<string, unknown>) => app.worker.evaluate((what) => (Object.assign(globalThis, what), (globalThis as any).inside.push()), what);
    const row = () => app.worker.evaluate(([room, text]) => (globalThis as any).inside.sessionOf(room).screen.pending.find((p: any) => p.text === text) ?? null, [ROOM, text] as const);
    const queued = () => app.worker.evaluate(([room, text]) => (globalThis as any).inside.sessionOf(room).session.texts.filter((t: any) => t.text === text), [ROOM, text] as const);
    const settle = () => app.worker.evaluate(() => (globalThis as any).inside.saver.settled());
    const attach = (clean: boolean) =>
      app.worker.evaluate(
        ([room, chosen, clean]) => Promise.all(Object.entries(chosen).map(([name, words]) => (globalThis as any).inside.serve({ op: "attach", conversation: room, channel: 1, clean, file: new File([words], name, { type: "text/plain" }) }))),
        [ROOM, chosen, clean] as const,
      );
    let key = text;
    const send = (ids: unknown[]) => ask(app, { op: "send", key, channel: 1, text, files: ids });
    let end: keyof typeof ends | null = null;
    /// What the server says of it, as a real one would.
    const judged = async () => {
      const [its, twice] = await queued();
      if (!its) return;
      expect(twice, path.join(", ")).toBeUndefined();
      const now = await app.worker.evaluate(() => [(globalThis as any).files.all(), Date.now()] as [Files, number]);
      const has = new Map(now[0].map(([blob, bytes, at]) => [blob, now[1] - at < 23 * HOURS ? bytes : undefined]));
      const got = its.attachments?.map((a: any) => [a.name, has.get(Buffer.from(a.blob, "base64url").toString("hex")), a.size]) ?? [];
      if (got.length > 0 && got.some(([, bytes]: [string, string?]) => bytes === undefined)) return says(app, HOME, { space: "7", refuse: text, missing: true });
      expect(got, `${path.join(", ")} (walk ${walk})`).toEqual(Object.entries(chosen).map(([name, bytes]) => [name, bytes, bytes.length]));
      await says(app, HOME, { space: "7", takes: text, events: [message(100 + walk, text, { sender: "me", ref: its.ref })] });
      end = "arrived";
    };
    const again = async () => {
      const at = await row();
      if (at?.failed && !at.filesGone) await ask(app, { op: "sendAgain", key: at.key });
    };
    /// The app is opened anew, before the tab it was in closes or after.
    const moved = async (first: boolean) => {
      await settle();
      files = await app.worker.evaluate(() => (globalThis as any).files.all());
      const was = app;
      if (!first) await was.page.close();
      app = await tabWithFiles(context, files, ahead, slow);
      if (first) await was.page.close();
      await expect.poll(async () => !!(await row()) && !(await app.worker.evaluate((key) => { const t = (globalThis as any).inside; return t.sessionOf && t.unsentOf(key)?.tab !== undefined && t.unsentOf(key).tab !== t.TAB; }, (await row())!.key)), { timeout: 20_000 }).toBe(true);
    };
    const steps: Record<string, () => Promise<unknown>> = {
      "closed and opened": () => moved(false),
      "went on in another tab": () => moved(true),
      "slow mode ends": () => set({ slowFor: ((slow = 0), {}) }),
      "slow mode begins": () => set({ slowFor: { 1: (slow = 3_600) } }),
      "a rule refuses it": () => says(app, HOME, { space: "7", refuse: text }),
      "slow mode refuses it": async () => {
        if ((await queued()).length === 0) return;
        await set({ slowFor: { 1: (slow = 3_600) } });
        await says(app, HOME, { space: "7", refuse: text, wait: 3_600 });
      },
      "the server lost its files": () =>
        app.worker.evaluate(() => {
          const { files } = globalThis as any;
          for (const [blob] of files.all()) files.remove(btoa(String.fromCharCode(...blob.match(/../g).map((b: string) => parseInt(b, 16)))));
        }),
      "half a day goes by": async () => {
        await set({ ahead: (ahead += 12 * HOURS) });
        await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
        await app.worker.evaluate(() => (globalThis as any).inside.push());
      },
      "nobody may write there": async () => {
        await app.worker.evaluate((room) => {
          const { inside } = globalThis as any;
          const { screen } = inside.sessionOf(room);
          const { view } = screen;
          const channels = [{ id: 1, slowmode: 5, canSend: false, canAttach: true, slowmodeExempt: false }];
          Object.defineProperty(screen, "view", { configurable: true, get: () => ({ ...view, community: { ...view?.community, channels } }), set: () => {} });
          inside.push();
          Object.defineProperty(screen, "view", { configurable: true, writable: true, value: view });
        }, ROOM);
      },
      "files upload": () => app.worker.evaluate(() => (globalThis as any).release()),
      "tried again": again,
      "taken back": async () => {
        const at = await row();
        if (!at || at.failed || (await queued()).length > 0) return;
        const back = await ask(app, { op: "takeBack", key: at.key, clean: true });
        if (back.files.length === 0) return void (end = "told");
        expect(back.files, path.join(", ")).toHaveLength(2);
        key = `${key} again`;
        await send(back.files);
      },
    };
    if (roll() < 0.4) await app.worker.evaluate(() => void ((globalThis as any).through = false));
    await send(await attach(roll() < 0.5));
    if (roll() < 0.7) await app.worker.evaluate(() => (globalThis as any).release());
    for (let i = 0; i < 10 && !end; i++) {
      const step = one(Object.keys(steps));
      path.push(step);
      did.add(step);
      await steps[step]();
      const at = await row();
      if (!end && !at && (await queued()).length === 0) throw new Error(`it is gone: ${path.join(", ")} (walk ${walk})`);
      if (at?.failed && at.filesGone) end = "told";
    }
    // In the end everything lets it through.
    if (!end) await steps["slow mode ends"]();
    if (!end) await steps["files upload"]();
    await expect
      .poll(
        async () => {
          if (end) return true;
          await judged();
          const at = await row();
          if (at?.failed && at.filesGone) end = "told";
          if (!end) await again();
          return !!end;
        },
        { timeout: 20_000, message: `${path.join(", ")} (walk ${walk})` },
      )
      .toBe(true);
    ends[end!]++;
    if (end === "told") {
      const at = await row();
      if (at) await ask(app, { op: "discard", key: at.key });
    }
    await app.worker.evaluate(() => (globalThis as any).release());
    await expect.poll(() => rows(app), { message: path.join(", ") }).toEqual([]);
    if (slow === 0) await steps["slow mode begins"]();
  }
  expect(did.size).toBeGreaterThan(9);
  expect(ends.arrived).toBeGreaterThan(4);
  expect(ends.told).toBeGreaterThan(2);
});

test("a wait of many days, as a wrong clock gives, has the app look again now and then, not without a pause", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const month = 30 * 86_400;
  await slowChannels(one, { 1: month });
  await ask(one, { op: "send", key: "k", channel: 1, text: "words" });
  const timers = () =>
    one.worker.evaluate(async () => {
      const g = globalThis as any;
      const [set, longest] = [g.setTimeout, 2 ** 31 - 1];
      const seen = { all: 0, over: 0 };
      g.setTimeout = (go: () => void, ms: number, ...more: unknown[]) => {
        seen.all++;
        if (ms > longest) seen.over++;
        return set(go, ms, ...more);
      };
      g.inside.push();
      await g.inside.flushOutbox();
      await new Promise((done) => set(done, 1_500));
      g.setTimeout = set;
      return seen;
    });
  // Something to deliver that a clock gone wrong put off as long.
  await one.worker.evaluate((month) => {
    const saved = (globalThis as any).inside.saved();
    saved.outbox = [{ id: "i", address: "a@b.example", recipient: "r", kind: {}, firstAt: Date.now(), nextAt: Date.now() + 1000 * month, tries: 1 }];
  }, month);
  const seen = await timers();
  expect(seen.over).toBe(0);
  expect(seen.all).toBeLessThan(30);
});

test("whom slow mode never holds back sends one after the other, though they delete no one's messages", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await slowChannels(one, {}, ROOM, true);
  await write(one, "first");
  await write(one, "second");
  expect(await sends(one)).toEqual(["first", "second"]);
});

test("only the files a person was told of go as they are, and all that can't be cleaned are named", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await holdsUploads(one);
  await one.worker.evaluate(() => (globalThis as any).done());
  const [a, b, c] = [await attachTo(one, "a.jpg"), await attachTo(one, "b.jpg"), await attachTo(one, "c.jpg")];
  const done = () => one.worker.evaluate(() => [...(globalThis as any).inside.uploads.values()].every((u: any) => u.blob && u.sent === u.total && !u.put));
  await expect.poll(done).toBe(true);
  const stuck = (...ids: string[]) =>
    one.worker.evaluate((ids) => {
      const { uploads, push } = (globalThis as any).inside;
      for (const id of ids) Object.assign(uploads.get(id), { hidden: "stuck", clean: true, known: true });
      push();
    }, ids);
  await stuck(a, b);
  await ask(one, { op: "send", key: "k", channel: 1, text: "pictures", files: [a, b, c] });
  expect(await waitsFor(one, "k")).toEqual({ stuck: [{ id: a, name: "a.jpg" }, { id: b, name: "b.jpg" }] });
  // Known only after the button was drawn.
  await stuck(c);
  await ask(one, { op: "sendAsIs", key: "k", files: [a, b] });
  await expect.poll(() => waitsFor(one, "k")).toEqual({ stuck: [{ id: c, name: "c.jpg" }] });
  expect(await sends(one)).toEqual([]);
  await ask(one, { op: "sendAsIs", key: "k", files: [c] });
  await expect.poll(() => sends(one)).toEqual(["pictures"]);
});

/// Has channels 1 and 2 of `place` be slow, for a member whom that holds back.
const slowChannels = ({ worker }: Tab, slowFor: object, place = ROOM, slowmodeExempt = false) =>
  worker.evaluate(
    ([place, slowFor, slowmodeExempt]) => {
      const g = globalThis as any;
      g.slowFor = slowFor;
      const { screen } = g.inside.sessionOf(place);
      const channels = [1, 2].map((id) => ({ id, slowmode: 5, canSend: true, canAttach: true, canManageMessages: false, slowmodeExempt }));
      screen.view = { ...screen.view, community: { ...screen.view?.community, channels } };
      const { view } = screen;
      Object.defineProperty(screen, "view", { configurable: true, get: () => view, set: () => {} });
    },
    [place, slowFor, slowmodeExempt] as const,
  );

test("of messages in two slow channels each goes as its own wait ends, though nothing else happens", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  const now = Math.floor(Date.now() / 1000);
  await slowChannels(one, { 1: { last: now, seconds: 14 }, 2: { last: now, seconds: 5 } });
  await ask(one, { op: "send", key: "sooner", channel: 2, text: "sooner" });
  await ask(one, { op: "send", key: "later", channel: 1, text: "later" });
  expect(await sends(one)).toEqual([]);
  await expect.poll(() => sends(one), { timeout: 9_000 }).toEqual(["sooner"]);
  await expect.poll(() => sends(one), { timeout: 15_000 }).toEqual(["sooner", "later"]);
});

test("a message that waits is said not to be sent where the disk is full", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await slowChannels(one, { 1: 60 });
  await fills(one, true);
  await ask(one, { op: "send", key: "k", channel: 1, text: "words" });
  await expect.poll(() => rows(one), { timeout: 20_000 }).toEqual([["words", "not sent"]]);
  expect(await said(one)).toMatch(/^Your message wasn't sent, because this device can't store it\./);
});

test("what waits where the person was removed, or that is gone from this device, is handed to the page to show", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    const tell = g.postMessage.bind(g);
    g.left = [];
    g.postMessage = (said: any) => {
      if (said.type === "drafts") g.left.push(...Object.values(said.drafts).map((d: any) => d.text));
      tell(said);
    };
  });
  const left = () => app.worker.evaluate(() => (globalThis as any).left);
  await slowChannels(app, { 1: 60 }, HOME);
  await ask(app, { op: "send", conversation: undefined, community: HOME, key: "a", channel: 1, text: "in the community" });
  await slowChannels(app, { 1: 60 });
  await ask(app, { op: "send", key: "b", channel: 1, text: "in the room" });
  // Of one of files alone, their names are all that is left to say.
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await holdsUploads(app);
  const files = [await attachTo(app, "a.pdf"), await attachTo(app, "b.pdf")];
  await ask(app, { op: "send", key: "c", channel: 1, text: "", files });
  expect(await left()).toEqual([]);
  await app.worker.evaluate((home) => {
    const { conns, sessionOf, push } = (globalThis as any).inside;
    const c = conns.get(home);
    const view = { ...c.screen.view, me: "me", member: false, removed: true };
    Object.defineProperty(c.screen, "view", { configurable: true, get: () => view, set: () => {} });
    sessionOf(home).session.audit = () => JSON.stringify([{ kind: "kicked", target: "me", author: "x" }]);
    push();
  }, HOME);
  await expect.poll(left).toEqual(["in the community"]);
  await app.worker.evaluate((room) => (globalThis as any).inside.forgetKept(room), ROOM);
  expect(await left()).toEqual(["in the community", "in the room", "(Not sent with the files a.pdf, b.pdf)"]);
});

test("a file uploaded so long ago that the server takes it for no message any more is uploaded again", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await holdsUploads(one);
  await one.worker.evaluate(() => (globalThis as any).done());
  const file = await attachTo(one, "a.txt");
  const upload = () => one.worker.evaluate((id) => ((u: any) => u && { done: !!u.blob && u.sent === u.total && !u.put, at: u.uploadedAt })((globalThis as any).inside.uploads.get(id)), file);
  await expect.poll(async () => (await upload())?.done).toBe(true);
  await slowChannels(one, { 1: 60 });
  await ask(one, { op: "send", key: "k", channel: 1, text: "with it", files: [file] });
  await one.worker.evaluate((id) => {
    const { uploads, push } = (globalThis as any).inside;
    uploads.get(id).uploadedAt = Date.now() - 23 * 3600_000;
    push();
  }, file);
  await expect.poll(async () => Date.now() - ((await upload())?.at ?? 0)).toBeLessThan(60_000);
  expect(await one.worker.evaluate(() => (globalThis as any).givenUp)).toBe(1);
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
  // That it arrived is stored a moment after it shows. An app that ends before
  // sends it once more under the same id, which the server knows.
  const left = () => one.worker.evaluate(async () => {
    let left: string[] = [];
    await (globalThis as any).inside.store().changeUnsent("me", (unsent: object) => void (left = Object.keys(unsent)));
    return left;
  });
  await expect.poll(left).toEqual([]);
  await Promise.all([one, two].map(({ worker }) => worker.evaluate(() => (globalThis as any).inside.saver.settled())));
  await Promise.all([one, two].map(({ page }) => page.close()));
  const next = await tab(context);
  await next.page.waitForTimeout(500);
  expect([await sends(next), await rows(next)]).toEqual([[], []]);
});

test("an app that ended after its text arrived and before that was stored sends it once more under the same id, and shows it once", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await write(one, "note");
  const its = (tab: Tab) => tab.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.map((t: any) => [t.sendId, t.ref]), ROOM);
  const [[id, ref]] = await its(one);
  await expect.poll(() => one.worker.evaluate(async () => Object.keys((await (globalThis as any).inside.store().written("me")).waits))).toEqual([id]);
  // From here on nothing more is stored.
  await one.worker.evaluate(() => {
    const store = (globalThis as any).inside.store();
    for (const name of ["changeUnsent", "changeWritten", "save", "saveQueued"]) store[name] = () => new Promise(() => {});
    // Nor in the kept messages, where the next start would find it.
    (globalThis as any).inside.kept().keep = () => {};
  });
  const arrives = { space: "7", takes: "note", events: [message(1, "note", { sender: "me", ref })] };
  await says(one, HOME, arrives);
  await expect.poll(() => rows(one)).toEqual([]);
  expect(await shows(one)).toEqual(["note"]);
  await one.page.close();
  const next = await tab(context);
  await expect.poll(() => its(next)).toEqual([[id, ref]]);
  // The server has it, and answers with the message it stored.
  await says(next, HOME, arrives);
  await expect.poll(() => rows(next)).toEqual([]);
  await expect.poll(() => shows(next)).toEqual(["note"]);
  await expect.poll(() => next.worker.evaluate(async () => {
    let left: string[] = [];
    await (globalThis as any).inside.store().changeUnsent("me", (unsent: object) => void (left = Object.keys(unsent)));
    return left;
  })).toEqual([]);
});

test("only a proven change of keys has this device delete what it keeps, not a server that fails, is away or knows nothing of it", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "7", events: [message(1, "kept")] });
  await expect.poll(() => keeps(app)).toEqual(["kept"]);
  await save(app);
  const look = (answer: number | number[] | null) =>
    app.worker.evaluate(async (answer) => {
      const g = globalThis as any;
      g.proven = ["Bw"];
      g.fetch = (url: unknown) => {
        if (answer === null) return Promise.reject(new TypeError("offline"));
        if (!String(url).includes("/.well-known/moose/rotation/")) return Promise.resolve(new Response(null, { status: 404 }));
        return Promise.resolve(typeof answer === "number" ? new Response(null, { status: answer }) : new Response(Uint8Array.from(answer)));
      };
      return [await g.inside.lookForKeyChange(), g.inside.saved() !== null];
    }, answer);
  // Away, broken, put back to before it, and one that says what nobody signed.
  for (const answer of [null, 500, 404, [9]]) expect(await look(answer), String(answer)).toEqual([false, true]);
  const told = () => app.page.evaluate(() => (globalThis as any).told ?? []);
  expect(await told()).not.toContainEqual(expect.stringMatching(/^mendGone/));
  expect(await keeps(app)).toEqual(["kept"]);
  expect(await look([7])).toEqual([true, false]);
  expect(await told()).toContainEqual(expect.stringMatching(/^mendGone /));
  await app.page.close();
  const next = await tab(context);
  expect(await next.worker.evaluate(() => (globalThis as any).inside.saved())).toBeNull();
});

test("an account that can't be read for a moment opens, and one that can't be read at all stays until the person has it deleted", async ({ context }) => {
  await device(context);
  /// Has reading the account fail `times` times, as Chromium says it.
  const start = async (times: number, says: string) => {
    const app = await loaded(context);
    const [answer, reads] = await app.worker.evaluate(
      async ([times, says]) => {
        const { Store } = (globalThis as any).inside.stores;
        const { load } = Store.prototype;
        let reads = 0;
        Store.prototype.load = function () {
          return ++reads > times ? load.call(this) : Promise.reject(new DOMException(says, "NotReadableError"));
        };
        const { inside } = globalThis as any;
        const answer = await inside.serve({ op: "init" }).then((r: any) => r.account, (e: any) => [e.code, e.message]);
        return [answer, reads];
      },
      [times, says] as const,
    );
    return { app, answer, reads };
  };
  const GONE = "Data lost due to missing file. Affected record should be considered irrecoverable";
  const erase = (app: Tab) => app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "eraseDamaged" }).then((r: unknown) => r, (e: Error) => e.message));
  const moment = await start(2, "The requested file could not be read.");
  expect([moment.answer, moment.reads]).toEqual([true, 3]);
  expect(await erase(moment.app)).toMatch(/^Nothing was deleted/);
  await moment.app.page.close();
  for (const [says, told] of [
    ["The requested file could not be read.", /can't be read right now.*Nothing was deleted\.$/],
    [GONE, /^The file that holds your account is missing/],
  ] as const) {
    const { app, answer } = await start(Infinity, says);
    expect(answer).toEqual(["UNREAD", expect.stringMatching(told)]);
    await app.page.close();
  }
  // All of it is still there.
  const well = await start(0, "");
  expect(well.answer).toBe(true);
  await well.app.page.close();
  // Its file overwritten: Chromium reads such a record as nothing.
  const put = (page: Page, value: unknown) =>
    page.evaluate(
      (value) =>
        new Promise<unknown>((done) => {
          indexedDB.open("moose").onsuccess = (e) => {
            const db = (e.target as IDBOpenDBRequest).result;
            const kv = db.transaction("kv", "readwrite").objectStore("kv");
            const was = kv.get("account");
            was.onsuccess = () => {
              const g = globalThis as { was?: unknown };
              g.was ??= was.result;
              kv.put(value === "back" ? g.was : value === "null" ? null : undefined, "account").onsuccess = () => (db.close(), done(null));
            };
          };
        }),
      value,
    );
  const beside = await context.newPage();
  await beside.goto(origin);
  for (const nothing of ["undefined", "null"]) {
    await put(beside, nothing);
    const empty = await start(0, "");
    expect(empty.answer).toEqual(["UNREAD", expect.stringMatching(/^The file that holds your account is missing or damaged/)]);
    await empty.app.page.close();
  }
  await put(beside, "back");
  await beside.close();
  const gone = await start(5, GONE);
  expect(gone.answer).toEqual(["UNREAD", expect.any(String)]);
  expect(await erase(gone.app)).toMatchObject({ account: false, fresh: true });
  await gone.app.page.close();
  expect((await start(0, "")).answer).toBe(false);
});

test("an account that is gone, or that can't be read at first, is asked of nobody else and never replaced", async ({ context }) => {
  await device(context);
  await context.addInitScript(() => Object.assign(globalThis, { ways: { mendStart: { mended: 1, whole: true, back: 7 } } }));
  const start = async (how: { fails?: string; times?: number; none?: boolean; had?: boolean }) => {
    const app = await loaded(context);
    const answer = await app.worker.evaluate(async ({ fails, times = 0, none, had }) => {
      const { Store } = (globalThis as any).inside.stores;
      if (fails) {
        const its = Store.prototype[fails];
        let asked = 0;
        Store.prototype[fails] = function () {
          return ++asked > times ? its.call(this) : Promise.reject(new DOMException("The requested file could not be read.", "NotReadableError"));
        };
      }
      if (none) Store.prototype.load = () => Promise.resolve(null);
      return (globalThis as any).inside.serve({ op: "init", had }).then((r: any) => r.account, (e: any) => [e.code, e.message]);
    }, how);
    const told = await app.page.evaluate(() => ((globalThis as any).told as string[]).filter((call) => call !== "mendStart" && call.startsWith("mend")));
    await app.page.close();
    return [answer, told];
  };
  // A scanner that has the file open for some seconds.
  expect(await start({ fails: "load", times: 4, had: true })).toEqual([true, ["mendOver"]]);
  // What is to be sent lies beside it, and counts as well.
  expect(await start({ fails: "loadQueued", times: 4, had: true })).toEqual([true, ["mendOver"]]);
  expect(await start({ fails: "load", times: 9, had: true })).toEqual([["UNREAD", expect.stringMatching(/can't be read right now.*then try again\. Nothing was deleted\.$/)], []]);
  expect(await start({ none: true, had: true })).toEqual([false, ["mendLost"]]);
  expect(await start({ had: true })).toEqual([true, ["mendOver"]]);
});

test("the app keeps its copy where the kept messages don't open, though the account does", async ({ context }) => {
  await device(context);
  await context.addInitScript(() => Object.assign(globalThis, { ways: { mendStart: { mended: 1, whole: true }, mendOver: { mended: 0 } } }));
  for (const opens of [false, true]) {
    const app = await loaded(context);
    const account = await app.worker.evaluate(async (opens) => {
      const { Store } = (globalThis as any).inside.stores;
      if (!opens) Store.prototype.openHistory = () => Promise.reject(new DOMException("Data lost due to missing file.", "NotReadableError"));
      const { account } = await (globalThis as any).inside.serve({ op: "init" });
      // Whatever else is stored then says nothing of them.
      await (globalThis as any).inside.serve({ op: "keepEmoji", used: [] });
      return account;
    }, opens);
    const told = await app.page.evaluate(() => (globalThis as any).told as string[]);
    await app.page.close();
    expect([account, told.includes("mendOver")]).toEqual([true, opens]);
  }
});

test("the device that changes the account's keys has the app delete its copy of what was damaged once the new ones are stored, and says nothing of a sign-out", async ({ context }) => {
  await device(context);
  await context.addInitScript(() => Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true }, mendDrop: { error: "later" } } }));
  const app = await tab(context);
  const told = ({ page }: Tab) => page.evaluate(() => ((globalThis as any).told as string[]).filter((call) => /^mend(Drop|Gone)$/.test(call)));
  const marked = ({ worker }: Tab) => worker.evaluate(() => (globalThis as any).inside.saved().copyGoes ?? false);
  expect(await told(app)).toEqual([]);
  // Not while they can't be stored.
  await fills(app, true);
  await app.worker.evaluate(() => (globalThis as any).inside.takeNewKeys({ identity: JSON.stringify({ document: btoa("new keys") }), vaultKey: null }));
  expect(await told(app)).toEqual([]);
  expect(await marked(app)).toBe(true);
  await fills(app, false);
  await expect.poll(() => told(app), { timeout: 60_000 }).not.toEqual([]);
  expect(new Set(await told(app))).toEqual(new Set(["mendDrop"]));
  // It couldn't be deleted then: the next start has it done, and the one after asks no more.
  expect(await marked(app)).toBe(true);
  await app.page.close();
  await context.addInitScript(() => Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true }, mendDrop: { mended: 0 } } }));
  const next = await tab(context);
  await expect.poll(() => told(next)).toEqual(["mendDrop"]);
  await expect.poll(() => marked(next)).toBe(false);
  await next.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await next.page.close();
  const last = await tab(context);
  await save(last);
  expect(await told(last)).toEqual([]);
});

test("whoever was shut out is told where the app's copy of what was damaged may still be there", async ({ context }) => {
  for (const [answer, copy] of [
    [{ mended: 0 }, false],
    [{ mended: 0, kept: "/home/ada/Mended" }, true],
    [{ error: "later" }, true],
    [{ error: "unread" }, true],
    [{ error: "none" }, false],
  ] as const) {
    await device(context);
    await context.addInitScript((mendGone) => Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true }, mendGone } }), answer);
    const app = await tab(context);
    await app.page.evaluate(() => {
      const g = globalThis as any;
      g.worker.addEventListener("message", ({ data }: MessageEvent) => data.type === "removed" && (g.removed = data));
    });
    expect(
      await app.worker.evaluate(() => {
        const g = globalThis as any;
        g.proven = ["Bw"];
        g.fetch = (url: unknown) => Promise.resolve(String(url).includes("/.well-known/moose/rotation/") ? new Response(Uint8Array.from([7])) : new Response(null, { status: 404 }));
        return g.inside.lookForKeyChange();
      }),
    ).toBe(true);
    await expect.poll(() => app.page.evaluate(() => (globalThis as any).removed)).toEqual({ type: "removed", keysChanged: true, copy });
    await app.page.close();
  }
});

test("the app hears the time of the account's server, not another's, and not over and over", async ({ context }) => {
  await device(context, true);
  await context.addInitScript(() => Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true } } }));
  const app = await tab(context);
  const told = () => app.page.evaluate(() => ((globalThis as any).told as string[]).filter((call) => call.startsWith("mendTime")));
  await says(app, HUB, { space: "9", clock: { serverAhead: 40 * 86_400 } });
  await app.page.waitForTimeout(500);
  expect(await told()).toEqual([]);
  await says(app, HOME, { space: "7", clock: { serverAhead: -86_400 } });
  await expect.poll(async () => (await told()).length).toBe(1);
  const at = Number((await told())[0].split(" ")[1]);
  expect(Math.abs(at - (Date.now() - 86_400_000))).toBeLessThan(60_000);
  await says(app, HOME, { space: "7", clock: { serverAhead: 86_400 } });
  await app.page.waitForTimeout(500);
  expect((await told()).length).toBe(1);
});

test("a write that was only broken off says that the device is full just while one before it found it so and nothing shows that there is room again", async ({ context }) => {
  await device(context);
  const start = async (free?: number) => {
    await context.addInitScript((free) => Object.assign(globalThis, { free }), free);
    return tab(context);
  };
  /** Has the next saves fail like that, and says what the person reads then. */
  const fail = async (app: Tab, ...kinds: string[]) => {
    await app.worker.evaluate(async (kinds) => {
      const g = globalThis as any;
      const { encrypt } = SubtleCrypto.prototype;
      g.logged = [];
      const { error } = console;
      console.error = (...said: unknown[]) => void g.logged.push(...said.filter((each) => each instanceof Error || each instanceof DOMException).map((each) => (each as Error).name));
      for (const kind of kinds) {
        SubtleCrypto.prototype.encrypt = () => Promise.reject(kind === "disk full" ? new DOMException("Encountered full disk while writing.", "UnknownError") : new DOMException("Not this time.", kind));
        await g.inside.saver.save().catch(() => undefined);
      }
      SubtleCrypto.prototype.encrypt = encrypt;
      console.error = error;
      // What is free is asked for after each.
      await new Promise((done) => setTimeout(done, 300));
      g.warned = g.inside.accountWarning();
    }, kinds);
    return app.worker.evaluate(() => [/This device is full/.test((globalThis as any).warned ?? ""), (globalThis as any).logged]);
  };
  const works = (app: Tab) => expect.poll(() => app.worker.evaluate(() => /nothing is sent or received/.test((globalThis as any).inside.accountWarning() ?? "")), { timeout: 60_000 }).toBe(false);
  const unknown = await start();
  expect((await fail(unknown, "QuotaExceededError", "AbortError"))[0]).toBe(true);
  // Storing worked since: the next that is broken off has a cause of its own.
  await works(unknown);
  expect(await fail(unknown, "AbortError")).toEqual([false, ["AbortError"]]);
  await unknown.page.close();
  const roomy = await start(3e9);
  expect((await fail(roomy, "disk full", "AbortError"))[0]).toBe(false);
  await works(roomy);
  // Of what the browser allows itself that says nothing.
  expect((await fail(roomy, "QuotaExceededError", "AbortError"))[0]).toBe(true);
  await roomy.page.close();
  const short = await start(2e7);
  expect((await fail(short, "disk full", "AbortError"))[0]).toBe(true);
});

test("before anything of a new account is stored, or what is damaged deleted, the app ends what it began with what was there", async ({ context }) => {
  await device(context);
  const start = async (ways: object, op: "erase" | "sign in") => {
    await context.addInitScript((ways) => Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true }, ...ways } }), ways);
    const app = await loaded(context);
    const answer = await app.worker.evaluate(async ([op, snapshot]) => {
      const { inside } = globalThis as any;
      const { Store } = inside.stores;
      const { load } = Store.prototype;
      if (op === "erase") Store.prototype.load = () => Promise.reject(new DOMException("Data lost due to missing file.", "NotReadableError"));
      const kept = await inside.serve({ op: "init" }).then(() => inside.saved(), () => null);
      Store.prototype.load = load;
      if (op === "erase") return inside.serve({ op: "eraseDamaged" }).then(() => "deleted", (e: Error) => e.message);
      if (kept) return "somebody is signed in";
      const account = { home: "here.example", identity: JSON.stringify({ document: "" }), servers: { "here.example": { snapshot, intent: null, inviteLink: null } }, list: [], vaultKey: null, recovery: null, recoveryMadeAt: 0, friends: [], verified: [], keyNotices: [], conversations: [], asked: {}, outbox: [], dmsToStart: [], dmsAtHome: true, profileKey: "AA", spaces: {} };
      return inside.readyForAccount().then(() => inside.finishAccount(account, { token: "t" })).then(() => "signed in", (e: Error) => e.message);
    }, [op, snapshotOf("9")] as const);
    const told = await app.page.evaluate(() => ((globalThis as any).told as string[]).filter((call) => call === "mendNew").length);
    const there = await app.worker.evaluate(() => (globalThis as any).inside.store().hasAccount());
    await app.page.close();
    return [answer, told, there];
  };
  const LATER = expect.stringMatching(/^Moose couldn't put away what was stored here before.*Close the app everywhere/);
  // What can't be ended yet leaves all as it is.
  expect(await start({ mendNew: { error: "later" } }, "erase")).toEqual([LATER, 3, true]);
  expect(await start({ mendNew: { mended: 0 } }, "erase")).toEqual(["deleted", 1, false]);
  expect(await start({ mendNew: { error: "later" } }, "sign in")).toEqual([LATER, 3, false]);
  expect(await start({ mendNew: { error: "unread" } }, "sign in")).toEqual([expect.stringMatching(/couldn't be read or written\. Restart this device, then try again\.$/), 3, false]);
  expect(await start({ mendNew: { error: "full" } }, "sign in")).toEqual([expect.stringMatching(/as this device is full\. Free up some space, then try again\.$/), 3, false]);
  // Once it could; and an app that knows nothing of it is in nobody's way.
  expect(await start({ mendNew: { error: "none" } }, "sign in")).toEqual(["signed in", 1, true]);
});

/// Which account the store here has, by its marks.
const marksOf = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<{ signIn?: string; epoch?: string }>((done) => {
        indexedDB.open("moose").onsuccess = (e) => {
          const db = (e.target as IDBOpenDBRequest).result;
          const kv = db.transaction("kv").objectStore("kv");
          const [signIn, epoch] = [kv.get("signIn"), kv.get("epoch")];
          epoch.onsuccess = () => (db.close(), done({ signIn: signIn.result, epoch: epoch.result }));
        };
      }),
  );

test("each note that an account left has just that one deleted at the next start, and nothing else decides whether one opens", async ({ context }) => {
  test.setTimeout(240_000);
  await context.addInitScript(() => void (location.protocol.startsWith("http") && localStorage.setItem("moose.hadAccount", "1")));
  // By the browser's note and the app's: which of them names the account here.
  for (const [noted, place] of [["none", "caches"], ["this", "caches"], ["this", "page"], ["another", "caches"], ["another", "page"], ["this before its keys were changed", "caches"]] as const)
    for (const out of ["none", "any", "this", "another"] as const) {
      await device(context);
      const app = await loaded(context);
      const { signIn, epoch } = await marksOf(app.page);
      await app.page.evaluate(
        async ([noted, place, out, signIn, epoch]) => {
          const told = { none: {}, any: { out: true }, this: { out: signIn }, another: { out: "another" } }[out];
          Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true, ...told }, mendGone: { mended: 0 } } });
          const of = noted === "this" ? { signIn, epoch } : noted === "another" ? { signIn: "another", epoch } : { signIn, epoch: "before" };
          const says = JSON.stringify({ ...of, step: "left", at: 5 });
          if (noted !== "none") place === "page" ? localStorage.setItem("moose.leaving", says) : await (await caches.open("leaving")).put("/what", new Response(says));
        },
        [noted, place, out, signIn, epoch] as const,
      );
      const goes = noted === "this" || out === "this";
      const asks = !goes && out === "any";
      expect(await opensWith(app), `${noted}, ${out}`).toEqual(asks ? expect.stringContaining("can't tell right now") : [!goes, goes]);
      expect(await holdsAccount(app.page), `${noted}, ${out}`).toBe(!goes);
      // One that is over isn't asked again; the app's stays until an account comes.
      expect(await app.page.evaluate(() => caches.has("leaving"))).toBe(false);
      expect(await app.page.evaluate(() => localStorage.getItem("moose.leaving"))).toBe(null);
      expect(await app.page.evaluate(() => ((globalThis as any).told as string[]).filter((call) => /^mend(New|Stays)/.test(call)))).toEqual([]);
      await app.page.close();
    }
});

test("an account that is signed out doesn't open again whenever the app ends, though its last write never does and whether or not the home answers", async ({ browser }) => {
  test.setTimeout(240_000);
  for (const home of ["is away", "says nothing"] as const)
    // Two at a time: more keep each other waiting on few processors.
    for (const together of [[0, 14], [1, 9], [5]])
      await Promise.all(together.map(async (after) => {
        const context = await lastingContext(browser);
        await device(context, false, { token: "a token" });
        const app = await tab(context);
        const holder = await context.newPage();
        await holder.goto(origin);
        await holder.evaluate(
          () =>
            new Promise<void>((done) => {
              indexedDB.open("moose").onsuccess = (e) => {
                const db = (e.target as IDBOpenDBRequest).result;
                const kv = db.transaction("kv", "readwrite").objectStore("kv");
                const again = () => {
                  kv.count().onsuccess = again;
                  done();
                };
                again();
              };
            }),
        );
        await app.worker.evaluate((home) => {
          const g = globalThis as any;
          g.fetch = () => (home === "is away" ? Promise.reject(new TypeError("offline")) : new Promise(() => {}));
          void g.inside.serve({ op: "keepEmoji", used: ["y1"] });
          void g.inside.serve({ op: "signOutHere", anyway: true }).catch(() => null);
        }, home);
        // The soonest an end can find it noted: the cache is there before what is in it.
        if (after === 0) await expect.poll(() => holder.evaluate(async () => (await caches.has("leaving")) && !!(await caches.match("/what", { cacheName: "leaving" }))), { intervals: [5], timeout: 1_000 }).toBe(true);
        else await holder.waitForTimeout(after * 1_000);
        await app.page.close();
        await holder.close();
        const next = await loaded(context);
        expect(await opensWith(next), `after ${after} s, the home ${home}`).toEqual([false, true]);
        expect(await holdsAccount(next.page)).toBe(false);
        await context.close();
      }));
});

test("a sign-out that the home doesn't take isn't taken for one later, also where its note takes long to be written", async ({ context }) => {
  test.setTimeout(90_000);
  await context.addInitScript(() => Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true }, mendStays: { mended: 0 } } }));
  // Its sign-in has lapsed.
  await device(context);
  const app = await tab(context);
  const refused = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    g.fetch = () => Promise.reject(new TypeError("offline"));
    const { open } = CacheStorage.prototype;
    CacheStorage.prototype.open = async function (name) {
      if (name === "leaving") await new Promise((done) => setTimeout(done, 5_000));
      return open.call(this, name);
    };
    return g.inside.serve({ op: "signOutHere", anyway: false }).catch((e: any) => e.code);
  });
  expect(refused).toBe("STILL_LISTED");
  const told = () => app.page.evaluate(() => ((globalThis as any).told as string[]).filter((call) => /^mend(Leaves|Stays|Gone)/.test(call)));
  // The app's file has only what is decided.
  expect(await told()).toEqual([]);
  await app.page.waitForTimeout(6_000);
  await app.page.close();
  for (const _ of [1, 2]) {
    const next = await loaded(context);
    expect(await opensWith(next)).toEqual([true, false]);
    await next.page.close();
  }
});

test("a sign-out that the home refuses on a full disk isn't taken for one later", async ({ context }) => {
  // Its sign-in has lapsed.
  await device(context);
  const app = await tab(context);
  // Nor can a note be deleted then.
  await app.page.evaluate(() => {
    Storage.prototype.removeItem = () => {
      throw new DOMException("Quota exceeded.", "QuotaExceededError");
    };
  });
  const refused = await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.fetch = () => Promise.reject(new TypeError("offline"));
    CacheStorage.prototype.delete = () => Promise.reject(new DOMException("Quota exceeded.", "QuotaExceededError"));
    IDBObjectStore.prototype.put = () => {
      throw new DOMException("Encountered full disk while writing.", "UnknownError");
    };
    return g.inside.serve({ op: "signOutHere", anyway: false }).catch((e: any) => e.code);
  });
  expect(refused).toBe("STILL_LISTED");
  await app.page.close();
  const next = await loaded(context);
  expect(await opensWith(next)).toEqual([true, false]);
  expect(await holdsAccount(next.page)).toBe(true);
});

test("an account whose keys another tab is changing stays where this one signs out by what it read before", async ({ context }) => {
  await device(context, false, { token: "a token" });
  const [app, other] = [await tab(context), await tab(context)];
  const before = await marksOf(app.page);
  // As a change of keys is stored, before its end is known.
  await other.worker.evaluate(async () => {
    const { Store } = (globalThis as any).inside.stores;
    const { save } = Store.prototype;
    Store.prototype.save = function (saved: unknown, texts: unknown, by: unknown) {
      return save.call(this, saved, texts, by, true);
    };
    await (globalThis as any).inside.serve({ op: "keepEmoji", used: ["y1"] });
    await (globalThis as any).inside.saver.save();
  });
  const now = await marksOf(app.page);
  expect(now.signIn).toBe(before.signIn);
  expect(now.epoch).not.toBe(before.epoch);
  await leaves(app, "signed out").catch(() => null);
  expect(await holdsAccount(other.page)).toBe(true);
  // Nor by a note that the app left as it ended.
  await other.page.evaluate(async (of) => void (await (await caches.open("leaving")).put("/what", new Response(JSON.stringify(of)))), before);
  await Promise.all([app.page.close(), other.page.close()]);
  const next = await loaded(context);
  expect(await opensWith(next)).toEqual([true, false]);
});

test("where somebody signed out here, a copy the app made since goes too, at each start and though nothing of the account is found", async ({ context }) => {
  await device(context);
  const looks = await loaded(context);
  const { signIn } = await marksOf(looks.page);
  await looks.page.close();
  await context.addInitScript((out) => Object.assign(globalThis, { ways: { mendStart: { mended: 1, whole: true, out }, mendNew: { mended: 0 }, mendGone: { mended: 0 } } }), signIn);
  // The page's own note of it may have outlived it: it takes that for no loss.
  for (let n = 0; n < 2; n++) {
    const app = await loaded(context);
    expect(await opensWith(app)).toEqual([false, true]);
    expect(await app.page.evaluate(() => ((globalThis as any).told as string[]).filter((call) => /^mend(New|Gone)/.test(call)))).toEqual([`mendGone ${signIn}`]);
    await app.page.close();
  }
});

test("a tab that opens while another asks the home for its sign-out waits for what it says", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context, false, { token: "a token", identity: JSON.stringify({ document: "AQ" }) });
  const app = await loaded(context);
  await app.worker.evaluate(async () => {
    const g = globalThis as any;
    g.documents = { AQ: { devices: [{ device: "device" }] } };
    await g.inside.serve({ op: "init" });
    g.fetch = (_: unknown, how: RequestInit) => (how.method === "PUT" ? new Promise((says) => (g.says = says)) : Promise.reject(new TypeError("offline")));
    void g.inside.serve({ op: "signOutHere", anyway: false }).catch((e: any) => (g.said = e.code));
  });
  await expect.poll(() => app.worker.evaluate(() => "says" in globalThis)).toBe(true);
  const other = await loaded(context);
  expect(await opensWith(other)).toContain("is being signed out in another tab or window.");
  expect(await holdsAccount(other.page)).toBe(true);
  const third = await loaded(context);
  const opens = opensWith(third);
  await third.page.waitForTimeout(1_000);
  await app.worker.evaluate(async () => {
    const g = globalThis as any;
    while (!g.said) (g.says(Response.json({ message: "No." }, { status: 403 })), await new Promise((next) => setTimeout(next, 50)));
  });
  expect(await opens).toEqual([true, false]);
  expect(await app.worker.evaluate(() => (globalThis as any).said)).toBe("STILL_LISTED");
  for (const { page } of [app, other, third]) await page.close();
  expect(await opensWith(await loaded(context))).toEqual([true, false]);
});

test("the person's word that they didn't sign out holds from then on, on a locked device", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context, false, { token: "a token", identity: JSON.stringify({ document: "AQ" }) });
  const app = await tab(context);
  const { signIn, epoch } = await marksOf(app.page);
  await app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "lockSet", current: null, pin: { pin: "482913" }, passkey: null }));
  // Left by a sign-out that the end of the app cut short.
  const at = await app.page.evaluate(
    async ([signIn, epoch]) => {
      const at = Date.now() + 3_600_000;
      await (await caches.open("leaving")).put("/what", new Response(JSON.stringify({ signIn, epoch, step: "leaving", at })));
      return at;
    },
    [signIn, epoch] as const,
  );
  await app.page.close();
  const start = async (hangs: boolean, stays: boolean) => {
    const next = await loaded(context);
    if (hangs) await next.worker.evaluate(() => {
      for (const word of ["open", "has", "delete"]) (CacheStorage.prototype as any)[word] = () => new Promise(() => {});
    });
    if (hangs) await next.worker.evaluate((ahead) => void (Date.now = () => ahead), at + 1);
    const said = await next.worker.evaluate((stays) => (globalThis as any).inside.serve({ op: "init", stays }).then((r: any) => (r.locked ? "locked" : r), (e: any) => e.code), stays);
    return { next, said };
  };
  const first = await start(true, false);
  expect(first.said).toBe("UNSURE");
  await first.next.page.close();
  const word = await start(true, true);
  expect(word.said).toBe("locked");
  await word.next.page.close();
  // The caches answer again, and still have it.
  const { next, said } = await start(false, false);
  expect(said).toBe("locked");
  expect(await next.worker.evaluate(() => (globalThis as any).inside.serve({ op: "unlock", pin: "482913" }))).toMatchObject({ account: true });
});

/// Has nothing of the account here be deleted in `app`, by Chromium's words for a full disk.
const keepsAll = async (app: Pick<Tab, "page" | "worker">) => {
  await keepsDatabase(app as Tab, Infinity);
  await app.worker.evaluate(() => {
    IDBObjectStore.prototype.put = () => {
      throw new DOMException("Quota exceeded.", "QuotaExceededError");
    };
  });
};
/// What the page does once its account is signed out (`leave` in SignIn.tsx).
const clearsBrowser = (page: Page) =>
  page.evaluate(async () => {
    const notify = "/src/notify.tsx";
    await (await import(notify)).clearBrowser();
  });

test("the page that clears what it keeps leaves the note of an account that isn't deleted yet", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await keepsAll(app);
  await app.worker.evaluate(() => void (Cache.prototype.put = () => Promise.reject(new DOMException("Quota exceeded.", "QuotaExceededError"))));
  await app.page.evaluate(() => localStorage.setItem("moose.sounds", "{}"));
  await app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "signOutHere", anyway: true }));
  await clearsBrowser(app.page);
  expect(await app.page.evaluate(() => Object.keys(localStorage))).toEqual(["moose.leaving"]);
  expect(await holdsAccount(app.page)).toBe(true);
  await app.page.close();
  const next = await loaded(context);
  expect(await opensWith(next)).toEqual([false, true]);
  expect(await holdsAccount(next.page)).toBe(false);
  expect(await next.page.evaluate(() => Object.keys(localStorage))).toEqual([]);
});

test("a sign-out counts though another tab's was refused since this one opened, and the clock went back", async ({ context }) => {
  await device(context);
  const [refused, app] = [await tab(context), await tab(context)];
  expect(await refused.worker.evaluate(() => (globalThis as any).inside.serve({ op: "signOutHere", anyway: false }).catch((e: any) => e.code))).toBe("STILL_LISTED");
  await keepsAll(app);
  await app.worker.evaluate(() => {
    const { now } = Date;
    Date.now = () => now() - 3_600_000;
  });
  await app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "signOutHere", anyway: true }));
  expect(await holdsAccount(app.page)).toBe(true);
  for (const { page } of [refused, app]) await page.close();
  const next = await loaded(context);
  expect(await opensWith(next)).toEqual([false, true]);
  expect(await holdsAccount(next.page)).toBe(false);
});

test("an account that somebody signs in with stays, though what an earlier one left can't be deleted yet and nobody knows whose it was", async ({ context }) => {
  // Its file beside the databases says that one left, and not which.
  await context.addInitScript(() => Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true, out: true }, mendNew: { mended: 0 }, mendStays: { mended: 0 } } }));
  const app = await loaded(context);
  await app.worker.evaluate(() => {
    const { deleteDatabase } = IDBFactory.prototype;
    (globalThis as any).works = () => void (IDBFactory.prototype.deleteDatabase = deleteDatabase);
    IDBFactory.prototype.deleteDatabase = () => {
      const asked = { error: new DOMException("Internal error.", "UnknownError") } as any;
      setTimeout(() => asked.onerror?.({ target: asked }), 5);
      return asked;
    };
  });
  expect((await opensWith(app))[0]).toBe(false);
  const said = await app.worker.evaluate(async (snapshot) => {
    const g = globalThis as any;
    const account = { home: "here.example", identity: JSON.stringify({ document: "" }), servers: { "here.example": { snapshot, intent: null, inviteLink: null } }, list: [], vaultKey: null, recovery: null, recoveryMadeAt: 0, friends: [], verified: [], keyNotices: [], conversations: [], asked: {}, outbox: [], dmsToStart: [], dmsAtHome: true, profileKey: "AA", spaces: {} };
    return g.inside.readyForAccount().then(() => g.inside.finishAccount(account, { token: "t" })).then(() => (g.works(), "signed in"), (e: Error) => e.message);
  }, snapshotOf("9"));
  expect(said).toBe("signed in");
  await app.page.waitForTimeout(5_000);
  expect(await holdsAccount(app.page)).toBe(true);
});

test("a sign-out is noted at once though the caches hang and the home says nothing", async ({ context }) => {
  await device(context, false, { token: "a token" });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    for (const word of ["open", "has", "delete"]) (CacheStorage.prototype as any)[word] = () => new Promise(() => {});
    g.fetch = () => new Promise(() => {});
    void g.inside.serve({ op: "signOutHere", anyway: false }).catch(() => null);
  });
  await app.page.waitForTimeout(1_000);
  await app.page.close();
  const next = await loaded(context);
  expect(await opensWith(next)).toEqual([false, true]);
  expect(await holdsAccount(next.page)).toBe(false);
});

test("where it can't be read whether another account is here, none is taken for gone", async ({ context }) => {
  await context.addInitScript(() => Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true }, mendGone: { mended: 0 } } }));
  await device(context);
  const app = await loaded(context);
  await app.page.evaluate(async () => void (await (await caches.open("leaving")).put("/what", new Response(JSON.stringify({ signIn: "another", step: "left", at: 5 })))));
  await app.worker.evaluate(() => {
    const { Store } = (globalThis as any).inside.stores;
    const { marks } = Store;
    let asked = 0;
    Store.marks = () => (++asked === 2 ? Promise.reject(new DOMException("Internal error.", "UnknownError")) : marks.call(Store));
  });
  expect(await opensWith(app)).toEqual([true, false]);
  expect(await app.page.evaluate(() => (globalThis as any).told)).not.toContainEqual(expect.stringMatching(/^mend(Gone|Leaves|Drop)/));
});

test("where the account itself went with a damage and only its sign-in is left, the first page is told of the loss", async ({ context }) => {
  await device(context);
  for (const [more, fresh] of [[{}, false], [{ back: Date.now() - 86_400_000 }, true]] as const) {
    await context.addInitScript((more) => Object.assign(globalThis, { ways: { mendStart: { mended: 1, whole: true, ...more } } }), more);
    const app = await loaded(context);
    const answer = await app.worker.evaluate(async () => {
      const { Store } = (globalThis as any).inside.stores;
      Store.prototype.load = () => Promise.resolve(null);
      return (globalThis as any).inside.serve({ op: "init" });
    });
    await app.page.close();
    expect(answer).toMatchObject({ account: false, fresh });
  }
});

test("a device that went back to before a damage says so while it is locked", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await ask(app, { op: "lockSet", pin: null, passkey: { credentialId: "AQID", salt: Buffer.alloc(32, 1).toString("base64url"), prf: Buffer.alloc(32, 2).toString("base64url") } });
  await app.page.close();
  for (const [more, back] of [[{}, undefined], [{ back: Date.now() - 86_400_000, kept: "/home/ada/Mended", made: Date.now() - 86_400_000 }, true]] as const) {
    await context.addInitScript((more) => Object.assign(globalThis, { ways: { mendStart: { mended: 1, whole: true, ...more } } }), more);
    const next = await loaded(context);
    const { locked } = await next.worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }));
    await next.page.close();
    expect(locked.back).toBe(back);
  }
});

test("an installed app opens nothing before it has looked at what is stored, however long that takes, and says so", async ({ context }) => {
  await device(context);
  for (const [script, waits] of [["/src/worker.ts", false], ["/src/worker.ts?packaged", true]] as const) {
    const app = await loaded(context, script);
    const opens = await app.worker.evaluate(async () => {
      const { Store } = (globalThis as any).inside.stores;
      const opened = Store.open().then((store: any) => (store.close(), true));
      (globalThis as any).opened = opened;
      return Promise.race([opened, new Promise((done) => setTimeout(done, 5_000, false))]);
    });
    expect(opens, script).toBe(!waits);
    const said = () => app.page.evaluate(() => ((globalThis as any).said as string[]).filter((type) => type === "checking").length);
    expect(await said()).toBe(waits ? 1 : 0);
    await app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }));
    expect(await app.worker.evaluate(() => (globalThis as any).opened)).toBe(true);
    expect(await said()).toBe(waits ? 2 : 0);
    await app.page.close();
  }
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

test("an app started with next to no room shows what it keeps, says so, and goes on once there is some", async ({ context }) => {
  await device(context);
  const before = await tab(context);
  await says(before, HOME, { space: "7", events: [message(1, "kept before")] });
  expect(await keeps(before)).toEqual(["kept before"]);
  await save(before);
  await before.page.close();
  await context.addInitScript(() => ((globalThis as any).free = 20e6));
  // A second tab beside it too.
  const both = [await tab(context), await tab(context)];
  const warning = ({ worker }: Tab) => worker.evaluate(() => (globalThis as any).inside.accountWarning());
  for (const each of both) {
    await expect.poll(() => shows(each)).toEqual(["kept before"]);
    await expect.poll(() => warning(each)).toMatch(/^This device is full\. Free up /);
  }
  for (const { page } of both) await page.evaluate(() => ((globalThis as any).free = 3e9));
  for (const each of both) await expect.poll(() => warning(each), { timeout: 15_000 }).not.toMatch(/full/);
});

test("after a full disk the app opens with next to no room where its files were seen to be whole, and else waits for some", async ({ context }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium deletes what a full disk cut off");
  await device(context);
  const before = await tab(context);
  await says(before, HOME, { space: "7", events: [message(1, "kept before")] });
  expect(await keeps(before)).toEqual(["kept before"]);
  await save(before);
  const well = ({ page }: Tab) => page.evaluate(async () => !!(await (await caches.open("disk")).match("/well")));
  await expect.poll(() => well(before)).toBe(true);
  await before.page.evaluate(async () => void (await (await caches.open("disk")).delete("/well")));
  await before.page.close();
  await context.addInitScript(() => Object.assign(globalThis, { free: 20e6, files: { mended: 0, whole: false } }));
  await expect(tab(context)).rejects.toThrow("This device is full, so the app can't open. Free up about 0.1 GB, then open the app again.");
  for (const page of context.pages()) await page.close();
  // The app first keeps what is damaged a second time, for which there may be too little room though the disk isn't full.
  await context.addInitScript(() => Object.assign(globalThis, { free: 1e9, files: { error: "full", takes: 3e9 } }));
  await expect(tab(context)).rejects.toThrow("This device is full, so the app can't open. Free up about 2.1 GB, then open the app again.");
  for (const page of context.pages()) await page.close();
  await context.addInitScript(() => Object.assign(globalThis, { files: { mended: 0, whole: true } }));
  const opens = await tab(context);
  await expect.poll(() => shows(opens)).toEqual(["kept before"]);
  expect(await well(opens)).toBe(true);
  // The run before met a full disk: the app keeps a copy before anything opens.
  // The next one didn't.
  const first = ({ page }: Tab) => page.evaluate(() => (globalThis as any).told[0]);
  expect(await first(opens)).toBe("mendKeep");
  await opens.page.close();
  expect(await first(await tab(context))).toBe("mendStart");
});

test("nothing is opened while the app can't mend what a full disk broke, and it is asked again", async ({ context }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium deletes what a full disk cut off");
  await device(context);
  const before = await tab(context);
  await says(before, HOME, { space: "7", events: [message(1, "kept before")] });
  expect(await keeps(before)).toEqual(["kept before"]);
  await save(before);
  await before.page.close();
  await context.addInitScript(() => Object.assign(globalThis, { free: 3e9, files: { error: "later" } }));
  const waits = tab(context);
  await expect(waits).rejects.toThrow("it can't be mended while something still uses it");
  const [page] = context.pages();
  expect(await page.evaluate(() => (globalThis as any).told)).toEqual(["mendStart", "mendAgain", "mendAgain", "mendAgain"]);
  // Once it could, all is there.
  await page.close();
  await context.addInitScript(() => {
    Object.assign(globalThis, { files: { error: "later" } });
    setTimeout(() => Object.assign(globalThis, { files: { mended: 1, whole: true } }), 2_000);
  });
  const opens = await tab(context);
  await expect.poll(() => shows(opens)).toEqual(["kept before"]);
});

test("what the app had to leave out as it mended a full disk's damage is said once, and what became of the account is told to it", async ({ context }) => {
  await device(context);
  await context.addInitScript(() => Object.assign(globalThis, { files: { mended: 1, whole: true, back: 7 } }));
  const app = await tab(context);
  const warning = () => app.worker.evaluate(() => (globalThis as any).inside.accountWarning());
  const told = ({ page }: Tab) => page.evaluate(() => (globalThis as any).told);
  await expect.poll(warning).toMatch(/^What Moose stored on this device was damaged, so it went back(?!.*A copy of)/);
  await expect.poll(() => told(app)).toEqual(["mendStart", "mendOver"]);
  // Until the person has read it the app says so at each start.
  await ask(app, { op: "warningDone" });
  expect(await warning()).not.toMatch(/it went back/);
  await expect.poll(() => told(app)).toEqual(["mendStart", "mendOver", "mendTold 7"]);
  // The person signs out: what the app keeps of it goes too.
  await ask(app, { op: "eraseDevice" });
  expect((await told(app)).at(-1)).toMatch(/^mendGone /);
  await app.page.close();
  // With nobody here it isn't said, and the app is to keep what it has.
  const next = await tab(context);
  await expect.poll(() => told(next)).toEqual(["mendStart", "mendLost"]);
  expect(String(await next.worker.evaluate(() => (globalThis as any).inside.accountWarning()))).not.toMatch(/it went back/);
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
  }, "/src/shared/store.ts");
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
  await says(app, HOME, { space: "7", clock: { serverAhead: 0 }, events: [day(1, "over", NEARLY_A_DAY), day(2, "not yet", 80_000)] });
  await later(app, 500);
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

test("a message a full disk kept back stays the person's, and the warning goes in seconds once there is room", async ({ context }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium closes its databases on a full disk");
  test.setTimeout(60_000);
  await device(context);
  const app = await tab(context);
  await write(app, "before");
  await app.worker.evaluate(async () => {
    const g = globalThis as any;
    g.cachePut = Cache.prototype.put;
    Cache.prototype.put = () => Promise.reject(new DOMException("Unexpected internal error.", "UnknownError"));
    const { transaction } = IDBDatabase.prototype;
    // Each database that is used is closed, as the browser does where a
    // write finds no room.
    const closed = new Set<IDBDatabase>();
    IDBDatabase.prototype.transaction = function (...asked: Parameters<typeof transaction>) {
      if (!g.roomAgain && !closed.has(this)) {
        closed.add(this);
        this.close();
        setTimeout(() => this.dispatchEvent(new Event("close")));
      }
      return transaction.apply(this, asked);
    };
  });
  await write(app, "kept back").catch(() => undefined);
  const warns = () => app.worker.evaluate(() => (globalThis as any).inside.accountWarning());
  await expect.poll(warns).toMatch(/^This device is full\./);
  await expect.poll(() => rows(app)).toEqual([["before", "on its way"], ["kept back", "not sent"]]);
  // Longer than it waits between two tries at first.
  await app.page.waitForTimeout(9_000);
  expect(await warns()).toMatch(/^This device is full\./);
  // Hours later it still looks, only less often.
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    const { now } = Date;
    Date.now = () => now() + 5 * 3_600_000;
    const later = g.setTimeout;
    g.looked = 0;
    g.setTimeout = (job: () => void, ms: number, ...more: unknown[]) => later(job, ms === 30_000 ? (g.looked++, 300) : ms, ...more);
  });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).looked), { timeout: 15_000 }).toBeGreaterThan(3);
  expect(await warns()).toMatch(/^This device is full\./);
  expect(await rows(app)).toEqual([["before", "on its way"], ["kept back", "not sent"]]);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.roomAgain = true;
    Cache.prototype.put = g.cachePut;
  });
  // It writes 40 MB to learn that there is room, then mends and stores.
  await expect.poll(warns, { timeout: 20_000 }).not.toMatch(/nothing is sent or received/);
  await app.page.close();
  const next = await tab(context);
  await expect.poll(() => rows(next)).toEqual([["before", "on its way"], ["kept back", "not sent"]]);
  await ask(next, { op: "sendAgain", key: "kept back" });
  await next.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  expect((await sends(next)).sort()).toEqual(["before", "kept back"]);
  await next.page.close();
  await expect.poll(async () => (await rows(await tab(context))).map(([, how]) => how)).toEqual(["on its way", "on its way"]);
});

test("where no database opens in the worker any more though there is room, another stores all it holds for it, and else it says so", async ({ context }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium leaves a worker so after a full disk");
  test.setTimeout(90_000);
  await device(context);
  const breaks = async (app: Tab) => {
    await app.worker.evaluate(async () => {
      const { transaction } = IDBDatabase.prototype;
      const closed = new Set<IDBDatabase>();
      IDBDatabase.prototype.transaction = function (...asked: Parameters<typeof transaction>) {
        if (!closed.has(this)) {
          closed.add(this);
          this.close();
          setTimeout(() => this.dispatchEvent(new Event("close")));
        }
        return transaction.apply(this, asked);
      };
      IDBFactory.prototype.open = () => ({}) as IDBOpenDBRequest;
    });
    await write(app, "kept back").catch(() => undefined);
    await ask(app, { op: "keepDrafts", drafts: { [`${ROOM}#1`]: { text: "half a sente" } } });
  };
  const warns = (app: Tab) => app.worker.evaluate(() => (globalThis as any).inside.accountWarning());
  const asks = (app: Tab) => app.page.evaluate(() => (globalThis as any).said.includes("anew"));
  // In a browser a start may cost what is stored: only the person begins one.
  const browser = await tab(context);
  await breaks(browser);
  await expect.poll(() => warns(browser), { timeout: 40_000 }).toMatch(/^The app can't store anything until it is opened anew, .* Then open it again\.$/);
  expect(await asks(browser)).toBe(false);
  await browser.page.close();

  await context.addInitScript(() => Object.assign(globalThis, { free: 3e9, files: { mended: 0, whole: true } }));
  const app = await tab(context);
  await write(app, "before");
  await breaks(app);
  await expect.poll(() => asks(app), { timeout: 40_000 }).toBe(true);
  expect(await warns(app)).toMatch(/^There is room on this device again, but the app can store something only once it starts anew\./);
  expect(await rows(app)).toEqual([["before", "on its way"], ["kept back", "not sent"]]);
  const stored = await app.page.evaluate(async () => {
    const { worker } = globalThis as any;
    const { port1, port2 } = new MessageChannel();
    const other = new Worker("/src/worker.ts", { type: "module" });
    const answer = (from: any, id: number) => new Promise((done) => from.addEventListener("message", ({ data }: MessageEvent) => data.id === id && done(data.reply)));
    const [gave, saved] = [answer(worker, 901), answer(other, 902)];
    other.postMessage({ id: 902, request: { op: "saveFor", from: port2 } }, [port2]);
    worker.postMessage({ id: 901, request: { op: "handOver", to: port1 } }, [port1]);
    return [await gave, await saved];
  });
  // By the marks it answers, this one would know what it stored.
  expect(stored).toEqual([{ ok: true, value: true }, { ok: true, value: { signIn: expect.any(String) } }]);
  await app.page.close();
  const next = await tab(context);
  await expect.poll(() => rows(next)).toEqual([["before", "on its way"], ["kept back", "not sent"]]);
  await expect.poll(() => next.page.evaluate(() => JSON.stringify((globalThis as any).drafts))).toContain("half a sente");
});

test("a write that doesn't end is told of and waited for, and nothing is lost once it does", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context);
  const app = await tab(context);
  await write(app, "before");
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    const encrypt = SubtleCrypto.prototype.encrypt;
    const until = new Promise<void>((done) => (g.goesOn = done));
    SubtleCrypto.prototype.encrypt = async function (...asked: Parameters<typeof encrypt>) {
      await until;
      return encrypt.apply(this, asked);
    };
  });
  await ask(app, { op: "send", key: "slow", channel: 1, text: "slow" });
  const warns = () => app.worker.evaluate(() => /^This device takes very long to store anything\./.test((globalThis as any).inside.accountWarning()));
  await app.page.waitForTimeout(20_000);
  expect(await warns(), "a slow disk isn't a broken one").toBe(false);
  await expect.poll(warns, { timeout: 15_000 }).toBe(true);
  // Not given back: it may be written yet.
  expect(await rows(app)).toEqual([["before", "on its way"], ["slow", "on its way"]]);
  await app.worker.evaluate(() => (globalThis as any).goesOn());
  await expect.poll(warns).toBe(false);
  await app.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await app.page.close();
  await expect.poll(async () => await rows(await tab(context))).toEqual([["before", "on its way"], ["slow", "on its way"]]);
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
  await context.addInitScript(() => ((globalThis as any).free = 3e9));
  const app = await tab(context);
  const keeps = async () => {
    const g = globalThis as any;
    const posted: any[] = [];
    const post = g.postMessage;
    // The page is still asked how much is free.
    g.postMessage = (m: any) => (posted.push(m), post(m));
    try {
      await g.onmessage({ data: { id: 2, request: { op: "keepEmoji", used: [`y${Date.now()}`] } } });
    } finally {
      g.postMessage = post;
    }
    return posted.find((m) => m.id === 2 && m.reply)?.reply;
  };
  // Too little room is what a person can do something about.
  await app.page.evaluate(() => ((globalThis as any).free = 10e6));
  await expect.poll(() => app.worker.evaluate(keeps), { timeout: 15_000 }).toEqual({ ok: false, message: "This device is full. Free up about 0.1 GB, then try again." });
  await app.page.evaluate(() => ((globalThis as any).free = 3e9));
  await expect.poll(() => app.worker.evaluate(keeps), { timeout: 15_000 }).toMatchObject({ ok: true });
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
    return posted.find((m) => m.id === 1 && m.reply)?.reply;
  });
  expect(reply).toEqual({ ok: false, message: "This browser couldn't do that just now. Try again, and reload the app if it goes on." });
});

test("a start on a full disk names the disk, though a browser says neither that nor how much is free", async ({ context }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium says so little");
  await device(context);
  const app = await loaded(context);
  const start = (room: boolean) =>
    app.worker.evaluate(async (room) => {
      const g = globalThis as any;
      const { open } = IDBFactory.prototype;
      const { put } = Cache.prototype;
      IDBFactory.prototype.open = () => {
        throw new DOMException("Internal error opening backing store for indexedDB.open.", "UnknownError");
      };
      if (!room) Cache.prototype.put = () => Promise.reject(new DOMException("Unexpected internal error.", "UnknownError"));
      try {
        return await g.inside.serve({ op: "init" }).then(
          () => "opened",
          (error: Error & { code?: string }) => [error.name === "UnknownError" ? "as the browser says" : error.message, error.code],
        );
      } finally {
        IDBFactory.prototype.open = open;
        Cache.prototype.put = put;
      }
    }, room);
  // With room it is something else.
  expect((await start(true))[0]).toBe("as the browser says");
  const [said, code] = await start(false);
  expect(said).toContain("This device is full, so the app can't open.");
  expect(code).toBe("FULL");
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
    ["DataError", false],
    ["DataError blobs", true],
  ] as const) {
    const app = await tab(context);
    const warns = () => app.worker.evaluate(() => /nothing is sent or received/.test((globalThis as any).inside.accountWarning()));
    const [said, warned, dials] = await app.worker.evaluate(async (name) => {
      const g = globalThis as any;
      const encrypt = SubtleCrypto.prototype.encrypt;
      const [kind, once] = name.split(" ");
      SubtleCrypto.prototype.encrypt = () => {
        if (once === "once") SubtleCrypto.prototype.encrypt = encrypt;
        return Promise.reject(new DOMException(once === "blobs" ? "Failed to write blobs (IOError)" : "Not this time.", kind));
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
    expect(said).toBe(name.endsWith("once") ? null : name.split(" ")[0]);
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
    screen.view = { ...screen.view, community: { ...screen.view.community, channels: [{ id: 1, kind: "text", name: "", topic: "", canView: true }] } };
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
      screen.view = { ...screen.view, community: { ...screen.view.community, channels: [{ id: 1, kind: "text", name: "", topic: "", canView: true }] } };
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
  const tries = (...calls: { who: string[]; began: number }[]) =>
    app.worker.evaluate(
      async ([home, room, [call]]) => {
        const { inside } = globalThis as any;
        const c = inside.conns.get(home);
        const s = c.spaces.get(room);
        const person = { id: "ana", name: "Ana", nickname: "", address: "ana@there.example" };
        const channel = { id: 1, kind: "text", canView: true, voice: (call?.who ?? []).map((identity) => ({ identity, device: identity })), callStarted: call ? Date.now() - call.began : null };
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
  const moves = { asked: 1, refused: "A conversation moves only to the home of one of its members." };
  const waits = { asked: 0, refused: "There's a call here now. Move the conversation once the call is over." };
  expect(await tries()).toEqual(moves);
  expect(await tries({ who: ["ana", "bea"], began: 3_600_000 })).toEqual(waits);
  expect(await tries({ who: ["ana", "me"], began: 3_600_000 })).toEqual(waits);
  expect(await tries({ who: ["ana"], began: 10_000 }), "it rings").toEqual(waits);
  expect(await tries({ who: ["ana"], began: 61_000 }), "one alone holds up nothing").toEqual(moves);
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
  const state = { now: 9, written: 8, backup: 7, stale: false, backupFailed: { at: 6, reason: "disk-full" }, copyFailed: null, runs: "0.11.0", newer: "", updatesAtNight: true, updateFailed: null, updateStuck: 0, undone: 0, goesOnAt: [], gap: null, diskUsed: 40, libraryUsed: 0, libraryMost: 0,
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

/// Leaves only `ids` on the screen; the rest is on the disk.
const shownOnly = ({ worker }: Tab, ...ids: number[]) =>
  worker.evaluate(
    ([room, ids]) => {
      const { messages } = (globalThis as any).inside.sessionOf(room).screen;
      messages[1] = messages[1].filter((m: any) => ids.includes(m.id));
    },
    [ROOM, ids] as const,
  );

test("a moderator's deletion takes a thread's replies with it, also those that are only on this device's disk", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const within = (id: number, text: string, more = {}) => message(id, text, { thread: { id: 1, hash: "h1" }, ...more });
  await says(app, HOME, {
    space: "7",
    events: [
      message(1, "root"),
      within(2, "reply far back"),
      message(3, "another"),
      within(4, "reply put right", { edit: { target: 2 }, targetRef: "r2" }),
      message(5, "in another thread", { thread: { id: 3, hash: "h3" } }),
      within(6, "reply"),
      message(7, "the last"),
    ],
  });
  await expect.poll(async () => (await keeps(app)).length).toBe(7);
  await shownOnly(app, 7);
  await says(app, HOME, { space: "7", events: [{ type: "deleted", channel: 1, id: 1 }] });
  await expect.poll(() => keeps(app)).toEqual(["another", "in another thread", "the last"]);
  await expect.poll(() => told(app)).toEqual(expect.arrayContaining([1, 2, 6]));
  expect(await told(app)).not.toContain(5);
});

test("what is over or was deleted since doesn't show again where the app went back to before a damage, and that is said until it is read", async ({ context }) => {
  await device(context);
  const before = await tab(context);
  const serverTime = ago(3_000);
  const events = [message(1, "deleted since"), message(2, "stays"), message(3, "over since", { serverTime, disappearsAfter: 3_002 }), message(4, "its writer deleted it")];
  await says(before, HOME, { space: "7", events });
  await expect.poll(async () => (await keeps(before)).length).toBe(4);
  await before.worker.evaluate(() => void ((globalThis as any).inside.saved().deleted = ["bea:r4"]));
  await save(before);
  await before.page.close();
  await new Promise((over) => setTimeout(over, 2_500));
  // In another year, whenever this runs, so that it is said with its year.
  const year = new Date().getFullYear() + 1;
  const until = Date.UTC(year, 0, 26, 12);
  await context.addInitScript((until) => Object.assign(globalThis, { files: { mended: 1, whole: true, back: until - 30 * 86_400_000, kept: "/home/ada/Mended", made: until - 30 * 86_400_000, until } }), until);
  const warning = ({ worker }: Tab) => worker.evaluate(() => (globalThis as any).inside.accountWarning());
  const seen = new Set<string>();
  /// Starts anew, noting all that shows meanwhile.
  const start = async () => {
    const next = await loaded(context);
    await next.worker.evaluate(() => ((globalThis as any).deletedByLog = [[1, 1]]));
    expect(await starts(next)).toBe(true);
    for (let i = 0; i < 20; i++) for (const text of await shows(next)) seen.add(text);
    await expect.poll(() => shows(next)).toContain("stays");
    return next;
  };
  const next = await start();
  expect(await next.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.heardAgain, ROOM)).toEqual([[1, expect.any(Number)]]);
  await expect.poll(() => warning(next)).toMatch(new RegExp(`^What Moose stored on this device was damaged, so it went back.*/home/ada/Mended\\. It is deleted after Jan 26, ${year}, and sooner if you sign out`));
  // Not read yet, it is said at the next start too; read, never again.
  await next.page.close();
  // The copy that had it is gone meanwhile: one made later isn't said to have it.
  await context.addInitScript(() => Object.assign((globalThis as any).files, { healthy: true }));
  const again = await start();
  await expect.poll(() => warning(again)).toMatch(/went back/);
  expect(await warning(again)).not.toMatch(/A copy of what was damaged/);
  await ask(again, { op: "warningDone" });
  expect(await warning(again)).not.toMatch(/went back|may be gone/);
  await again.page.close();
  const last = await start();
  expect(await warning(last) ?? "").not.toMatch(/went back/);
  for (const text of ["deleted since", "over since", "its writer deleted it"]) expect([...seen]).not.toContain(text);
});

test("what waited, what was typed and the messages of before a damage beside a newer account show nothing twice, and deletions are heard again", async ({ context }) => {
  await device(context);
  const before = await tab(context);
  const now = Date.now();
  await says(before, HOME, { space: "7", events: [message(3, "deleted since", { serverTime: now }), message(4, "stays", { serverTime: now })] });
  await expect.poll(async () => (await keeps(before)).length).toBe(2);
  await write(before, "sent since");
  await ask(before, { op: "keepDrafts", drafts: { [`${ROOM}#1`]: { text: "typed before" } } });
  await save(before);
  await write(before, "beside it");
  /// All that is stored, or puts back what of `all` is named.
  const stored = (page: Page, all: object | null) =>
    page.evaluate(async (old) => {
      const done = <T,>(asked: IDBRequest<T>) => new Promise<T>((is, no) => ((asked.onsuccess = () => is(asked.result)), (asked.onerror = () => no(asked.error))));
      const g = globalThis as any;
      if (!old) g.old = {};
      for (const name of ["moose", "moose-history"]) {
        const db = await done(indexedDB.open(name));
        for (const store of [...db.objectStoreNames]) {
          const its = db.transaction(store, "readwrite").objectStore(store);
          if (!old) {
            g.old[`${name}/${store}`] = [await done(its.getAllKeys()), await done(its.getAll()), its.keyPath];
            continue;
          }
          const [keys, values, path] = g.old[`${name}/${store}`];
          // The account itself, its lock and its marks stay the newer ones.
          const is = (key: unknown) => name !== "moose" || /^(account-queued|drafts|unkept)/.test(String(key));
          for (const key of await done(its.getAllKeys())) if (is(key)) await done(its.delete(key));
          for (let i = 0; i < keys.length; i++) if (is(keys[i])) await done(path === null ? its.put(values[i], keys[i]) : its.put(values[i]));
        }
        db.close();
      }
    }, all);
  const other = await context.newPage();
  await other.goto(origin);
  await stored(other, null);
  // The newer account: what waited arrived, and the message was deleted.
  const its = (tab: Tab) => tab.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.map((t: any) => [t.text, t.sendId, t.ref]) as [string, string, string][], ROOM);
  const sent = await its(before);
  expect(sent.map(([text]) => text)).toEqual(["sent since", "beside it"]);
  const arrive = async (tab: Tab) => {
    for (const [n, [text, , ref]] of sent.entries()) await says(tab, HOME, { space: "7", takes: text, events: [message(5 + n, text, { sender: "me", serverTime: now, ref })] });
  };
  await arrive(before);
  await expect.poll(() => its(before)).toEqual([]);
  await save(before);
  await save(before);
  await before.page.close();
  await stored(other, {});
  await other.close();
  await context.addInitScript((until) => Object.assign(globalThis, { files: { mended: 1, whole: true, back: until - 30 * 86_400_000, kept: "/home/ada/Mended", made: until - 30 * 86_400_000, until } }), Date.UTC(2027, 0, 26, 12));
  const next = await loaded(context);
  expect(await starts(next)).toBe(true);
  await expect.poll(() => shows(next)).toContain("stays");
  // As far as this device knows they never arrived. They go once more, each
  // once and under the id it had, by which the server knows them.
  await expect.poll(() => its(next)).toEqual(sent);
  await next.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  expect(await its(next)).toEqual(sent);
  await arrive(next);
  await expect.poll(() => its(next)).toEqual([]);
  await expect.poll(() => rows(next)).toEqual([]);
  await expect.poll(async () => (await shows(next)).filter((text) => !["stays", "deleted since"].includes(text))).toEqual(["sent since", "beside it"]);
  await expect.poll(() => next.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.heardAgain, ROOM)).toEqual([[1, 2]]);
  expect(await next.worker.evaluate(() => (globalThis as any).inside.accountWarning())).toMatch(/Look whether the last messages you wrote are there/);
  // What was typed is only shown.
  await expect.poll(() => next.page.evaluate(() => JSON.stringify((globalThis as any).drafts))).toContain("typed before");
});

test("replies an older version left of a deleted thread go at the first start, which shows the rest before", async ({ context }) => {
  await device(context);
  const before = await tab(context);
  const events = [message(1, "stays"), message(3, "reply left", { thread: { id: 2, hash: "h2" } }), message(4, "the last")];
  await says(before, HOME, { space: "7", events });
  await expect.poll(async () => (await keeps(before)).length).toBe(3);
  await save(before);
  const looked = (value?: boolean) =>
    before.page.context().pages().at(-1)!.evaluate(
      (value) =>
        new Promise((done) => {
          indexedDB.open("moose").onsuccess = (e: any) => {
            const db: IDBDatabase = e.target.result;
            const kv = db.transaction("kv", "readwrite").objectStore("kv");
            const asked: IDBRequest = value === undefined ? kv.get("threadsLooked") : kv.delete("threadsLooked");
            asked.onsuccess = () => (db.close(), done(asked.result ?? null));
          };
        }),
      value,
    );
  // Nothing was there to be looked through as this device was new.
  await expect.poll(() => looked()).toBe(true);
  await looked(false);
  await before.page.close();
  const next = await loaded(context);
  await next.worker.evaluate(() => ((globalThis as any).deletedByLog = [[1, 2]]));
  expect(await starts(next)).toBe(true);
  await expect.poll(() => shows(next)).toEqual(["stays", "the last"]);
  await expect.poll(() => keeps(next)).toEqual(["stays", "the last"]);
  await expect.poll(() => looked()).toBe(true);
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
        void g.inside.serve({ op: "callRoom", where: home, channel: 1, devices: [], back });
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

test("a call that is back hurries only its own connection, longer only where much is on its way", async ({ context }) => {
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
    // Not the 45 s a connection made anew has to sign in. That one is to be
    // begun by nothing here: it would take the place of the one looked at.
    g.setTimeout = (act: () => void, ms: number) => (ms >= 4_000 && ms !== 45_000 ? waits.push([ms, act]) : ms < 500 ? wait(act, ms) : 0);
    own.session.call_room = () => {};
    let much = false;
    own.session.awaits_much = () => much;
    own.session.receive = () => {};
    let isDone = () => false;
    // It is closed again and again, and stands for the one made since.
    const { socket } = own;
    const stands = () => Object.assign(own, { socket, signedIn: true });
    /// Something comes over the connection made since; whether that is what
    /// the call waited for.
    const says = async () => {
      const before = isDone();
      stands();
      socket.onmessage({ data: new ArrayBuffer(0) });
      await new Promise((done) => wait(done, 50));
      return [before, isDone()];
    };
    /// How long each is given; `dies`: the call's own says nothing.
    const back = async (dies: boolean) => {
      waits = [];
      stands();
      socket.readyState = 1;
      let done = false;
      void g.inside.serve({ op: "callRoom", where: home, channel: 1, devices: [], back: true }).then(() => (done = true));
      await new Promise((done) => wait(done, 50));
      isDone = () => done;
      const given = waits.map(([ms]) => ms);
      if (!dies) own.heard += 1;
      for (const [, act] of waits) act();
      await new Promise((done) => wait(done, 50));
      return given;
    };
    const seen: Record<string, unknown> = {};
    g.inside.conns.set("other.example", other);
    seen.both = await back(false);
    g.inside.conns.delete("other.example");
    seen.dead = await back(true);
    seen.again = await back(true);
    seen.thrice = await back(true);
    // Signed in again, and answered.
    seen.done = await says();
    seen.sound = await back(true);
    seen.after = await back(false);
    seen.answered = await back(false);
    much = true;
    seen.much = await back(true);
    seen.muchAgain = await back(true);
    // What is due hasn't come by that.
    seen.muchDone = await says();
    seen.muchStill = await back(true);
    seen.muchLast = await back(false);
    g.setTimeout = wait;
    return seen;
  }, HOME);
  expect(seen).toEqual({
    both: [4_000, 10_000],
    dead: [4_000],
    again: [10_000],
    thrice: [10_000],
    done: [false, true],
    sound: [4_000],
    after: [10_000],
    answered: [4_000],
    much: [10_000],
    muchAgain: [30_000],
    muchDone: [false, true],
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
        void g.inside.serve({ op: "callRoom", where: home, channel: 1, devices: [], back: true });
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
  await says(app, HUB, { space: "9", clock: { serverAhead: 0 }, events: [day(1, "over soon", NEARLY_A_DAY), message(2, "stays")] });
  expect(await seen(app)).toEqual(["over soon", "stays"]);
  expect(await onDisk(app)).toEqual(["over soon", "stays"]);
  await save(app);
  await app.page.close();
  const next = await tab(context);
  await expect.poll(() => connections(next, HUB)).toBe(1);
  await says(next, HUB, { space: "9", clock: { serverAhead: 0 }, events: [{ type: "changed" }] });
  await expect.poll(() => seen(next)).toEqual(["over soon", "stays"]);
  await later(next, 500);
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
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(app, HUB, { space: "9", events: [message(1, "first"), message(2, "second"), { type: "ready", channel: 1 }] });
  await ask(app, { op: "switch", host: HOME });
  const asked = await app.worker.evaluate(async (home) => {
    const { conns, serve } = (globalThis as any).inside;
    const asked: string[] = [];
    const session = conns.get(home).community.session;
    for (const call of ["load_thread", "set_pins", "send_command", "report", "fetch_reports", "close_report"]) session[call] = () => void asked.push(call);
    await serve({ op: "openThread", channel: 1, root: 1 });
    for (let i = 0; i < 200 && asked.length === 0; i++) await new Promise((done) => setTimeout(done, 10));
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
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(app, HUB, { space: "9", events: [...many, { type: "ready", channel: 1 }] });
  await ask(app, { op: "switch", host: HOME });
  await expect
    .poll(() => app.worker.evaluate(async (where) => (await (globalThis as any).inside.kept().newest({ where, root: "root 9" }, 100)).messages.length, HOME))
    .toBe(60);
  await ask(app, { op: "openThread", channel: 1, root: 1 });
  await expect.poll(() => openThread(app, 1)).toMatchObject({ text: "message 1", gone: null, threads: [1] });
  const before = await connections(app, HUB);
  await says(app, HUB, { space: "9", breaks: "taking" });
  await expect.poll(() => connections(app, HUB)).toBe(before + 1);
  // What this device kept of it shows before the server answers.
  await expect.poll(() => openThread(app, 1)).toMatchObject({ text: "message 1", gone: null });
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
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

const inThread = (id: number, root = 5) => message(id, `reply ${id}`, { thread: { id: root, hash: `h${root}`, time: root } });
/// What the page is told of the open thread.
const threadSpan = ({ worker }: Tab) => worker.evaluate((home) => (globalThis as any).inside.conns.get(home).screen.threadSpan ?? null, HOME);

test("a thread whose connection is cut and back at once is asked for again, and says so meanwhile", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(app, HUB, { space: "9", events: [message(5, "first"), inThread(6), inThread(7), { type: "ready", channel: 1 }] });
  await ask(app, { op: "switch", host: HOME });
  await ask(app, { op: "openThread", channel: 1, root: 5 });
  await expect.poll(() => openThread(app, 5)).toMatchObject({ threads: [5] });
  await expect.poll(() => threadSpan(app)).toMatchObject({ asking: "asking", given: [] });
  // Between two looks at whether the connection is there still.
  await app.worker.evaluate((hub) => {
    (globalThis as any).sockets.findLast((s: any) => s.host === hub).onclose({ code: 1006, reason: "" });
    dispatchEvent(new Event("online"));
  }, HUB);
  await expect.poll(() => connections(app, HUB), { intervals: [20] }).toBe(2);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(app, HUB, { space: "9", events: [{ type: "ready", channel: 1 }] });
  await expect.poll(() => openThread(app, 5)).toMatchObject({ threads: [5, 5] });
  await says(app, HUB, { space: "9", events: [inThread(9), { type: "threadRead", channel: 1, root: 5, before: 0, next: 0, ids: [6, 7, 9], had: [6, 7] }] });
  await expect.poll(() => threadSpan(app)).toMatchObject({ from: 6, before: 0, asking: null, given: [{ from: 0 }] });
});

test("a long channel's old thread shows what its server gives at once, and goes to its oldest reply", async ({ context }) => {
  test.setTimeout(120_000);
  await device(context, true);
  const app = await tab(context);
  const last = 9000;
  await kept(app, Array.from({ length: last }, (_, i) => (i === 5 || i === last - 2 ? inThread(i + 1) : message(i + 1, `message ${i + 1}`))), HOME, "root 9");
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(app, HUB, { space: "9", events: [{ type: "ready", channel: 1 }] });
  await ask(app, { op: "switch", host: HOME });
  const seen = await app.worker.evaluate(
    async ([home, hub, last]) => {
      const g = globalThis as any;
      const c = g.inside.conns.get(home);
      const wait = () => new Promise((done) => setTimeout(done, 1));
      const { threads } = c.community.session;
      await g.inside.serve({ op: "openThread", channel: 1, root: 5 });
      while (threads.length === 0) await wait();
      const to = await g.inside.serve({ op: "showFrom", channel: 1, thread: 5, id: 6 });
      const events = [{ type: "threadRead", channel: 1, root: 5, before: 0, next: 0, ids: [6, last - 1], had: [6, last - 1] }];
      g.sockets.findLast((s: any) => s.host === hub).onmessage({ data: new TextEncoder().encode(JSON.stringify([{ space: "9", events }])).buffer });
      while (c.screen.threadSpan.asking !== null || c.screen.threadSpan.given[0]?.from !== 0) await wait();
      return { to, from: c.screen.threadSpan.from, there: c.screen.messages[1].filter((m: any) => m.thread).map((m: any) => m.id) };
    },
    [HOME, HUB, last] as const,
  );
  expect(seen).toEqual({ to: true, from: 6, there: [6, last - 1] });

  // Again from the beginning, its server answering before the channel is looked through.
  const at = await app.worker.evaluate(
    async ([home, hub, last]) => {
      const g = globalThis as any;
      const c = g.inside.conns.get(home);
      const wait = () => new Promise((done) => setTimeout(done, 1));
      await g.inside.serve({ op: "closeThread", community: home, channel: 1, root: 5 });
      await new Promise<void>((done) => {
        const asked = indexedDB.open("moose-history");
        asked.onsuccess = () => {
          const tx = asked.result.transaction("meta", "readwrite");
          const meta = tx.objectStore("meta");
          for (const kind of ["forum", "of", "on", "active"]) meta.delete(IDBKeyRange.bound([kind], [kind, []]));
          tx.oncomplete = () => (asked.result.close(), done());
        };
      });
      const { threads } = c.community.session;
      const had = threads.length;
      await g.inside.serve({ op: "openThread", channel: 1, root: 5 });
      while (threads.length === had) await wait();
      const events = [{ type: "threadRead", channel: 1, root: 5, before: 0, next: 0, ids: [6, last - 1], had: [6, last - 1] }];
      g.sockets.findLast((s: any) => s.host === hub).onmessage({ data: new TextEncoder().encode(JSON.stringify([{ space: "9", events }])).buffer });
      while (!(c.screen.threadSpan?.from <= 6)) await wait();
      // The rest of the channel is still to be looked through.
      return c.screen.threadSpan.before;
    },
    [HOME, HUB, last] as const,
  );
  expect(at).toBe(1);
});

test("a thread whose first message isn't here is asked for, and is gone only once the server twice has none", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  await says(app, HUB, { space: "", events: [{ type: "signedIn", member: true }] });
  await says(app, HUB, { space: "9", events: [message(9, "newest"), { type: "ready", channel: 1 }] });
  await ask(app, { op: "switch", host: HOME });
  const answer = (newest: number | null, ...more: unknown[]) => says(app, HUB, { space: "9", events: [...more, { type: "historyRead", channel: 1, newest }] });
  await ask(app, { op: "openThread", channel: 1, root: 3 });
  await expect.poll(() => openThread(app, 3)).toEqual({ text: null, gone: null, threads: [], asked: [[3]] });
  // There, though this device can't open it.
  await answer(3);
  await ask(app, { op: "openThread", channel: 1, root: 4 });
  await expect.poll(() => openThread(app, 4)).toEqual({ text: null, gone: null, threads: [], asked: [[3], [4]] });
  await answer(4, message(4, "from long ago"));
  await expect.poll(() => openThread(app, 4)).toMatchObject({ text: "from long ago", gone: null, threads: [4] });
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

test("at each start the home is told which device its sign-in is, as one that signed in by a link while off the account couldn't say, and shown its key", async ({ context }) => {
  await device(context, false, { token: "a session" });
  const app = await loaded(context);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.proves = true;
    g.named = [];
    g.fetch = async (path: string, options?: RequestInit) => {
      if (path === "/v1/account/session") {
        g.named.push(JSON.parse(String(options!.body)));
        return new Response(null, { status: 400 });
      }
      // The one shown before it was named doesn't count.
      if (path === "/v1/account/session/proof" && g.named.length > 0) {
        g.named.push(JSON.parse(String(options!.body)));
        return new Response(null, { status: 204 });
      }
      throw new TypeError("offline");
    };
    return (globalThis as any).inside.serve({ op: "init" });
  });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).named)).toEqual([{ device_key: "device" }, { signature: "proof" }]);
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
    await g.until(() => g.unposted > 0);
    return [!!limit, g.unposted ?? 0];
  }, HOME);
  expect(limited).toEqual([true, 1]);
});

test("a community followed at another server posts without a session there, and takes the answer", async ({ context }) => {
  await device(context, true);
  const app = await tab(context);
  await expect.poll(() => connections(app, HUB)).toBe(1);
  const found = await app.worker.evaluate(
    async ([home, hub, m]) => {
      const g = globalThis as any;
      const posted: string[] = [];
      let answers = false;
      const answer = new TextEncoder().encode(JSON.stringify([{ space: "9", events: [m] }]));
      g.fetch = async (url: string) => {
        if (!String(url).endsWith("/v1/sealed")) throw new TypeError("offline");
        posted.push(new URL(url).hostname);
        if (!answers) throw new TypeError("no answer");
        return new Response(answer);
      };
      const socket = g.sockets.findLast((s: any) => s.host === hub);
      socket.readyState = 1;
      const say = (part: unknown) => socket.onmessage({ data: new TextEncoder().encode(JSON.stringify([part])).buffer });
      const until = async (is: () => unknown) => {
        for (let i = 0; i < 200 && !is(); i++) await new Promise((r) => setTimeout(r, 20));
      };
      say({ space: "9", posts: 1 });
      await until(() => g.unposted);
      const unposted = g.unposted ?? 0;
      answers = true;
      say({ space: "9", posts: 2 });
      const shown = () => (g.inside.conns.get(home).screen.messages[1] ?? []).concat(g.inside.sessionOf(home).screen.messages?.[1] ?? []).map((x: any) => x.text);
      await until(() => shown().length);
      return { posted, unposted, shown: [...new Set(shown())] };
    },
    [HOME, HUB, message(1, "taken")] as const,
  );
  expect(found).toEqual({ posted: [HUB, HUB], unposted: 1, shown: ["taken"] });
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
      // What mends a full disk's traces works: there is room.
      if (!this.name.endsWith("moose-rinse")) this.close();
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

test("signing out deletes the account also where its records can't be deleted one by one", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await one.worker.evaluate(() => {
    // All of them: which comes first isn't the same in every browser.
    IDBObjectStore.prototype.delete = function () {
      throw new DOMException("The disk is busy.", "UnknownError");
    };
  });
  await ask(one, { op: "signOutHere", anyway: true });
  await one.page.close();
  const next = await loaded(context);
  expect(await next.worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }))).toMatchObject({ account: false });
});

/// Whether an account is stored in this browser.
const holdsAccount = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<boolean>((done) => {
        const asked = indexedDB.open("moose");
        asked.onupgradeneeded = () => asked.transaction!.abort();
        asked.onerror = () => done(false);
        asked.onsuccess = () => {
          const count = asked.result.transaction("kv").objectStore("kv").count("account");
          count.onsuccess = () => (asked.result.close(), done(count.result > 0));
        };
      }),
  );
/// Has the account leave this device in one of the ways it can.
const leaves = ({ worker }: Tab, how: "removed" | "signed out" | "deleted" | "erased" | "damaged") =>
  worker.evaluate(async (how) => {
    const g = globalThis as any;
    if (how === "erased") return g.inside.serve({ op: "eraseDevice" });
    if (how === "damaged") return g.inside.serve({ op: "eraseDamaged" });
    if (how === "signed out") return g.inside.serve({ op: "signOutHere", anyway: true });
    if (how === "deleted") {
      g.documents = { AQ: { recovery: "public of my key" } };
      g.inside.saved().identity = JSON.stringify({ document: "AQ" });
      g.fetch = async () => Response.json({});
      return g.inside.serve({ op: "deleteAccount", recovery: "my key", confirmed: [] });
    }
    g.proven = ["Bw"];
    g.fetch = (url: unknown) => Promise.resolve(String(url).includes("/.well-known/moose/rotation/") ? new Response(Uint8Array.from([7])) : new Response(null, { status: 404 }));
    return g.inside.lookForKeyChange();
  }, how);
/// What the page was told of a removal, and of what isn't deleted yet.
const hearsLeaving = ({ page }: Pick<Tab, "page">) =>
  page.evaluate(() => {
    const g = globalThis as any;
    g.heard = [];
    g.worker.addEventListener("message", ({ data }: MessageEvent) => {
      if (data.type === "removed") g.heard.push("removed");
      if (data.type === "leaving") g.heard.push(data.says);
    });
  });
const heard = ({ page }: Pick<Tab, "page">): Promise<(string | null)[]> => page.evaluate(() => (globalThis as any).heard);
/// Keeps the kept messages open as a tab does that sleeps: it hears nothing.
const holdsMessages = async (context: BrowserContext) => {
  const page = await context.newPage();
  await page.goto(origin);
  await page.evaluate(
    () =>
      new Promise<void>((done) => {
        const asked = indexedDB.open("moose-history");
        asked.onsuccess = () => (((globalThis as any).held = asked.result), done());
      }),
  );
  return page;
};
const databases = (page: Page) => page.evaluate(async () => (await indexedDB.databases()).map(({ name }) => name));
const opensWith = async ({ page, worker }: Pick<Tab, "page" | "worker">, stays = false) => {
  const said = () => page.evaluate(() => (globalThis as any).said.filter((type: string) => type === "left").length);
  const before = await said();
  const is = await worker.evaluate((stays) => (globalThis as any).inside.serve({ op: "init", stays }).then((r: any) => [r.account], (e: any) => e.message), stays);
  // Whether the page heard that one had left.
  return typeof is === "string" ? is : [...is, (await said()) > before];
};
/// Has the next `times` deletions of the account's database fail.
const keepsDatabase = ({ worker }: Tab, times: number) =>
  worker.evaluate((times) => {
    const g = globalThis as any;
    const { deleteDatabase } = IDBFactory.prototype;
    g.failures = times;
    IDBFactory.prototype.deleteDatabase = function (name) {
      if (name !== "moose" || g.failures-- <= 0) return deleteDatabase.call(this, name);
      const asked = { error: new DOMException("Quota exceeded.", "QuotaExceededError") } as any;
      setTimeout(() => asked.onerror?.());
      return asked;
    };
  }, times);

for (const how of ["removed", "signed out", "deleted"] as const)
  test(`with next to no room an account that is ${how} goes from the device, also where deleting it fails at first`, async ({ context }) => {
    test.setTimeout(60_000);
    await context.addInitScript(() => ((globalThis as any).free = 60e6));
    for (const failures of [0, 1]) {
      await device(context, false, { token: "a token" });
      const app = await tab(context);
      await hearsLeaving(app);
      await keepsDatabase(app, failures);
      await app.page.evaluate(() => ((globalThis as any).free = 30e6));
      const answer = await leaves(app, how);
      if (how === "deleted") expect(answer).toEqual({ deleted: true, listing: [] });
      await expect.poll(() => heard(app)).toEqual(how === "removed" ? ["removed"] : []);
      expect(await app.worker.evaluate(() => (globalThis as any).failures)).toBe(-1);
      expect(await holdsAccount(app.page)).toBe(false);
      // Nothing is left to be deleted at a later start.
      expect(await app.page.evaluate(() => caches.has("leaving"))).toBe(false);
      await app.page.close();
    }
  });

const LEFT_FULL = "What Moose stored on this device couldn't be deleted yet. Free up about 0.1 GB on this device. Moose tries again by itself, also when it is opened next.";
const LEFT_OPEN = "What Moose stored on this device couldn't be deleted yet. Close Moose everywhere else on this device" + (WEBKIT ? ", or quit the browser" : "") + ". Moose tries again by itself, also when it is opened next.";

lasting("what couldn't be deleted of an account that left is said, tried again, and deleted at the next start before anything opens", async ({ context }) => {
  test.setTimeout(60_000);
  await context.addInitScript(() => ((globalThis as any).free = 60e6));
  const start = async () => {
    await device(context, false, { token: "a token" });
    const app = await tab(context);
    await hearsLeaving(app);
    await keepsDatabase(app, Infinity);
    await app.page.evaluate(() => ((globalThis as any).free = 30e6));
    return app;
  };
  const app = await start();
  await leaves(app, "removed");
  await expect.poll(() => heard(app)).toEqual([LEFT_FULL, "removed"]);
  await app.worker.evaluate(() => void ((globalThis as any).failures = 0));
  await expect.poll(() => heard(app), { timeout: 20_000 }).toEqual([LEFT_FULL, "removed", null]);
  expect(await holdsAccount(app.page)).toBe(false);
  await app.page.close();

  const cut = await start();
  expect(await leaves(cut, "deleted")).toEqual({ deleted: true, listing: [] });
  expect(await heard(cut)).toEqual([LEFT_FULL]);
  await cut.page.close();
  // It still fails: the account doesn't open.
  const still = await loaded(context);
  await keepsDatabase(still, Infinity);
  await still.page.evaluate(() => ((globalThis as any).free = 30e6));
  expect(await opensWith(still)).toBe("The account that was on this device was signed out or removed, but what is stored of it couldn't be deleted yet. Free up about 0.1 GB on this device, then open the app again.");
  expect(await holdsAccount(still.page)).toBe(true);
  await still.page.close();
  // Nor does it while the page waits, which hears once it is gone.
  const waits = await loaded(context);
  await hearsLeaving(waits);
  await keepsDatabase(waits, 2);
  await opensWith(waits);
  await expect.poll(() => heard(waits), { timeout: 20_000 }).toEqual([expect.stringContaining("tries again by itself"), null]);
  expect(await holdsAccount(waits.page)).toBe(false);
  await waits.page.close();
  const kept = await start();
  await leaves(kept, "deleted");
  await kept.page.close();
  // The page learns that one had left, whatever it noted itself.
  const next = await loaded(context);
  expect(await opensWith(next)).toEqual([false, true]);
  expect(await holdsAccount(next.page)).toBe(false);
  await next.page.close();

  // An account that came since stays, whatever the note says.
  await device(context);
  const beside = await loaded(context);
  await beside.page.evaluate(async () => void (await (await caches.open("leaving")).put("/what", new Response(JSON.stringify({ signIn: "another" })))));
  expect(await opensWith(beside)).toEqual([true, false]);
  expect(await beside.page.evaluate(() => caches.has("leaving"))).toBe(false);
});

for (const how of ["removed", "signed out", "erased"] as const)
  lasting(`messages that a sleeping tab holds open as an account is ${how} are said to be left, and go once it lets go, also at a later start`, async ({ context }) => {
    test.setTimeout(90_000);
    for (const later of [false, true]) {
      await device(context);
      const app = await tab(context);
      await write(app, "kept");
      await hearsLeaving(app);
      const holder = await holdsMessages(context);
      await leaves(app, how);
      await expect.poll(() => heard(app), { timeout: 20_000 }).toEqual([LEFT_OPEN, ...(how === "removed" ? ["removed"] : [])]);
      expect(await holdsAccount(app.page)).toBe(false);
      let now: Pick<Tab, "page" | "worker"> = app;
      if (later) {
        await app.page.close();
        now = await loaded(context);
        await hearsLeaving(now);
        // Nobody is kept from signing in by it.
        expect(await opensWith(now)).toEqual([false, true]);
        expect(await heard(now)).toEqual([LEFT_OPEN]);
      }
      await holder.close();
      await expect.poll(async () => (await heard(now)).at(-1), { timeout: 40_000 }).toBe(null);
      expect(await databases(now.page)).not.toContain("moose-history");
      expect(await now.page.evaluate(() => caches.has("leaving"))).toBe(false);
      await now.page.close();
    }
  });

test("an account that left goes at a later start with what the app copied of it, though the disk is too full to mend it first", async ({ context }) => {
  test.skip(FIREFOX || WEBKIT, "only the installed apps mend files, and they are Chromium");
  test.setTimeout(60_000);
  await context.addInitScript(() => Object.assign(globalThis, { free: 60e6, ways: { mendStart: { mended: 0, whole: true } } }));
  await device(context, false, { token: "a token" });
  const app = await tab(context);
  await keepsDatabase(app, Infinity);
  await app.page.evaluate(() => ((globalThis as any).free = 30e6));
  await leaves(app, "signed out");
  await app.page.close();
  for (const [error, code] of [["full", "LEFT_MEND_FULL"], ["later", "LEFT_IN_USE"], ["unread", "LEFT_UNREAD"]]) {
    const full = await loaded(context);
    await full.page.evaluate((error) => Object.assign(globalThis, { files: { error, takes: 3e9 }, ways: {} }), error);
    const said = await full.worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }).then(() => "opened", (e: any) => [e.code, e.message]));
    expect(said).toEqual([code, expect.stringContaining(error === "full" ? "Free up about" : "such as a virus scanner, or restart this device, then open")]);
    expect(await holdsAccount(full.page)).toBe(true);
    await full.page.close();
  }
  const next = await loaded(context);
  await next.page.evaluate(() => Object.assign(globalThis, { files: { mended: 0, whole: false }, ways: {} }));
  expect(await opensWith(next)).toEqual([false, true]);
  expect(await holdsAccount(next.page)).toBe(false);
  expect(await next.page.evaluate(() => (globalThis as any).told)).toContainEqual(expect.stringMatching(/^mendGone /));
});

test("an account that can't be read goes though a sleeping tab holds its messages, but not the app's copy of it, and one that comes then can leave too", async ({ context }) => {
  test.setTimeout(60_000);
  await context.addInitScript(() => Object.assign(globalThis, { ways: { mendStart: { mended: 0, whole: true }, mendNew: { mended: 0 } } }));
  await device(context);
  await (await tab(context)).page.close();
  const app = await loaded(context);
  await hearsLeaving(app);
  await app.worker.evaluate(async () => {
    const { Store } = (globalThis as any).inside.stores;
    const { load } = Store.prototype;
    Store.prototype.load = () => Promise.reject(new DOMException("Data lost due to missing file.", "NotReadableError"));
    await (globalThis as any).inside.serve({ op: "init" }).catch(() => null);
    Store.prototype.load = load;
  });
  const holder = await holdsMessages(context);
  expect(await leaves(app, "damaged")).toMatchObject({ account: false });
  expect(await heard(app)).toEqual([LEFT_OPEN]);
  expect(await holdsAccount(app.page)).toBe(false);
  await app.page.close();
  await holder.close();
  const next = await loaded(context);
  expect(await opensWith(next)).toEqual([false, false]);
  expect(await next.page.evaluate(() => (globalThis as any).told)).not.toContainEqual(expect.stringMatching(/^mend(Gone|Drop)/));
  await next.page.close();

  await device(context);
  const same = await loaded(context);
  const left = await same.worker.evaluate(async (snapshot) => {
    const { inside } = globalThis as any;
    const { Store } = inside.stores;
    const { load } = Store.prototype;
    Store.prototype.load = () => Promise.reject(new DOMException("Data lost due to missing file.", "NotReadableError"));
    await inside.serve({ op: "init" }).catch(() => null);
    Store.prototype.load = load;
    await inside.serve({ op: "eraseDamaged" });
    const account = { home: "here.example", identity: JSON.stringify({ document: "" }), servers: { "here.example": { snapshot, intent: null, inviteLink: null } }, list: [], vaultKey: null, recovery: null, recoveryMadeAt: 0, friends: [], verified: [], keyNotices: [], conversations: [], asked: {}, outbox: [], dmsToStart: [], dmsAtHome: true, profileKey: "AA", spaces: {} };
    await inside.readyForAccount();
    await inside.finishAccount(account, { token: "t" });
    const there = await inside.store().hasAccount();
    await inside.serve({ op: "signOutHere", anyway: true });
    return [there];
  }, snapshotOf("9"));
  expect(left).toEqual([true]);
  expect(await holdsAccount(same.page)).toBe(false);
});

test.describe(() => {
  test.use({ userAgent: SAFARI });

  test("in Safari no database is read and written at once, as a page that ends then has it answer nothing until the browser is quit", async ({ context }) => {
    await device(context);
    const app = await loaded(context);
    await app.worker.evaluate(() => {
      const g = globalThis as any;
      const { transaction } = IDBDatabase.prototype;
      const running: Record<string, number> = {};
      g.most = {};
      IDBDatabase.prototype.transaction = function (...args) {
        const tx = transaction.apply(this, args);
        const { name } = this;
        g.most[name] = Math.max(g.most[name] ?? 0, (running[name] = (running[name] ?? 0) + 1));
        for (const end of ["complete", "abort"]) tx.addEventListener(end, () => void running[name]--);
        return tx;
      };
    });
    expect(await opensWith(app)).toBeTruthy();
    await app.worker.evaluate(async () => {
      const { inside } = globalThis as any;
      await Promise.all([inside.saver.save(), ...Array.from({ length: 5 }, () => inside.store().hasAccount()), inside.saver.save()]);
    });
    const most = await app.worker.evaluate(() => (globalThis as any).most as Record<string, number>);
    expect(Object.keys(most)).toEqual(expect.arrayContaining(["moose", "moose-history", "moose-search"]));
    expect(Object.entries(most).filter(([, n]) => n > 1)).toEqual([]);
  });

  /// Without turns WebKit's storage answered nothing after 2 to 14 of these.
  /// Whether it still does is seen with "Android" added to the user agent.
  test("a page that ends again and again while it reads and writes finds its storage answering each time", async ({ context }) => {
    test.skip(!WEBKIT, "Only WebKit has the fault.");
    test.setTimeout(240_000);
    await device(context);
    const page = await context.newPage();
    for (let round = 0; round < 30; round++) {
      await page.goto(origin);
      const opened = await page.evaluate(
        (store) =>
          new Promise<string>((done) => {
            const works = `const { Store } = await import("${store}");
              const store = await Store.open().catch((e) => (postMessage(e.message), null));
              const on = async (work) => { for (;;) await work(); };
              if (store) for (const work of [() => store.hasAccount(), () => store.dropFiller(), () => store.hasAccount()]) void on(work);
              if (store) postMessage("open");`;
            const worker = new Worker(URL.createObjectURL(new Blob([works], { type: "text/javascript" })), { type: "module" });
            worker.onmessage = ({ data }) => done(data);
            worker.onerror = (e) => done(`failed: ${e.message}`);
          }),
        `${origin}src/shared/store.ts`,
      );
      expect(opened, `round ${round}`).toBe("open");
      await page.waitForTimeout(Math.random() * 60);
    }
  });

  test("the turns on a database don't lock up: one begun within another comes, one without an end is given up after a minute awake, and those after it hear so", async ({ page }) => {
    await page.clock.install();
    await page.goto(origin);
    await page.evaluate(async () => {
      const g = globalThis as any;
      const turns = "/src/shared/turns.ts";
      const { begun, turnOn } = await import(turns);
      const db = await new Promise<IDBDatabase>((done) => {
        const opening = indexedDB.open("turns", 1);
        opening.onupgradeneeded = () => void opening.result.createObjectStore("kv");
        opening.onsuccess = () => done(opening.result);
      });
      g.said = [];
      /// `on`: goes on for as long as that says.
      g.take = async (name: string, on: () => boolean = () => false, inner?: () => Promise<void>) => {
        try {
          const turn = await turnOn("turns");
          await new Promise<void>((done, failed) => {
            const tx: IDBTransaction = begun(turn, () => db.transaction("kv", "readwrite"), failed);
            const kv = tx.objectStore("kv");
            const again = () => {
              kv.get("x").onsuccess = () => {
                // WebKit may still bring an answer once it was given up.
                try {
                  if (on()) again();
                } catch (error) {
                  if ((error as Error).name !== "TransactionInactiveError") throw error;
                }
              };
            };
            again();
            tx.oncomplete = () => (inner ? within.then(done) : done());
            const within = inner?.() ?? Promise.resolve();
          });
          g.said.push(name);
        } catch (error) {
          g.said.push(`${name}: ${(error as Error).constructor.name}`);
        }
      };
      await g.take("outer", undefined, () => g.take("inner"));
      g.endless = true;
      void g.take("endless", () => g.endless);
      void g.take("behind");
      void g.take("behind that");
    });
    const said = () => page.evaluate(() => (globalThis as any).said);
    expect(await said()).toEqual(["inner", "outer"]);
    // Asleep for an hour, which isn't an hour without an answer.
    await page.clock.fastForward(3_600_000);
    await page.clock.runFor(50_000);
    expect(await said()).toEqual(["inner", "outer"]);
    await page.clock.runFor(10_000);
    await expect.poll(said).toEqual(["inner", "outer", "endless: Unanswered", "behind: Unanswered", "behind that: Unanswered"]);
    await page.evaluate(() => (globalThis as any).take("after"));
    expect((await said()).at(-1)).toBe("after");
  });
});

test("a start whose storage opens but answers nothing says so, and goes on once it does", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context);
  const holder = await context.newPage();
  await holder.goto(origin);
  await holder.evaluate(
    () =>
      new Promise<void>((held) => {
        const opening = indexedDB.open("moose");
        opening.onsuccess = () => {
          const kv = opening.result.transaction("kv", "readwrite").objectStore("kv");
          const hold = (): unknown => (kv.get("none").onsuccess = () => (held(), hold()));
          hold();
        };
      }),
  );
  const says = ({ worker }: Tab) => worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }).then(() => "opened", (e: any) => e.message));
  const app = await loaded(context);
  expect(await Promise.race([says(app), app.page.waitForTimeout(30_000)])).toContain("This device's storage doesn't open. Reloading may not help: quit the browser, or the app, and open it again.");
  await app.page.close();
  await holder.close();
  expect(await says(await loaded(context))).toBe("opened");
});

test("a start whose storage another tab deletes as it opens goes on with what is there then", async ({ context }) => {
  await device(context);
  const app = await loaded(context);
  await app.worker.evaluate(async () => {
    const { Store } = (globalThis as any).inside.stores;
    const { load } = Store.prototype;
    let reads = 0;
    Store.prototype.load = function () {
      if (reads++ === 0) this.close();
      return load.call(this);
    };
  });
  expect(await opensWith(app)).toEqual([true, false]);
});

test("a start that can't tell whether an account left asks again, and opens it only at the person's word", async ({ context }) => {
  test.setTimeout(90_000);
  await device(context);
  const start = async (fails: number, stays: boolean, noted: boolean) => {
    const app = await loaded(context);
    await app.worker.evaluate(
      async ([fails, noted]) => {
        if (noted) {
          const { signIn, epoch } = await new Promise<any>((done) => {
            indexedDB.open("moose").onsuccess = (e) => {
              const db = (e.target as IDBOpenDBRequest).result;
              const kv = db.transaction("kv").objectStore("kv");
              const [signIn, epoch] = [kv.get("signIn"), kv.get("epoch")];
              epoch.onsuccess = () => (db.close(), done({ signIn: signIn.result, epoch: epoch.result }));
            };
          });
          await (await caches.open("leaving")).put("/what", new Response(JSON.stringify({ signIn, epoch, step: "left", at: Date.now() })));
        }
        const { has } = CacheStorage.prototype;
        let left = fails;
        CacheStorage.prototype.has = function (name) {
          return name === "leaving" && left-- > 0 ? Promise.reject(new DOMException("Not now.", "UnknownError")) : has.call(this, name);
        };
      },
      [fails, noted] as const,
    );
    const said = await opensWith(app, stays);
    await app.page.close();
    return said;
  };
  expect(await start(1e9, false, false)).toContain("can't tell right now whether the account on this device was signed out, so it isn't opened.");
  expect(await start(1e9, true, false)).toEqual([true, false]);
  expect(await start(1, false, true)).toEqual([false, true]);
});

for (const how of ["signed out", "erased"] as const)
  test(`where neither the deletion nor a note of it works, an account that is ${how} says so, and goes once there is room`, async ({ context }) => {
    await context.addInitScript(() => ((globalThis as any).free = 60e6));
    await device(context);
    const app = await tab(context);
    await keepsDatabase(app, Infinity);
    await app.worker.evaluate(() => {
      const g = globalThis as any;
      const { open } = CacheStorage.prototype;
      CacheStorage.prototype.open = function (name) {
        return g.failures > 0 ? Promise.reject(new DOMException("Quota exceeded.", "QuotaExceededError")) : open.call(this, name);
      };
    });
    await app.page.evaluate(() => {
      (globalThis as any).free = 30e6;
      Storage.prototype.setItem = () => {
        throw new DOMException("Quota exceeded.", "QuotaExceededError");
      };
    });
    await hearsLeaving(app);
    // As often as it is asked for.
    for (let times = 0; times < 2; times++) await expect(leaves(app, how)).rejects.toThrow("Leave Moose open until this is done");
    await app.worker.evaluate(() => void ((globalThis as any).failures = 0));
    await expect.poll(() => holdsAccount(app.page), { timeout: 20_000 }).toBe(false);
    await expect.poll(async () => (await heard(app)).at(-1)).toBe(null);
    await leaves(app, how);
  });

/// An account leaving, whatever comes between: a walk over the real worker and
/// the real storage, each step drawn at random. `MOOSE_LEAVINGS=<from>..<to>`
/// has it take the walks of those numbers, a failure names its own.
/// After every step: an account that left doesn't open, and one that didn't is here.
const LEAVINGS = (process.env.MOOSE_LEAVINGS ?? "1..13").split("..").map(Number);
const LEAVING_STEPS = 26;
interface Disk {
  full: boolean;
  store: "well" | "hangs" | "fails" | "late" | "keeps";
  caches: "well" | "hangs" | "fails";
  page: "well" | "full" | "fails";
  skew: number;
}
/// Has a worker's or a page's storage do what `disk` says from now on, and its
/// clocks run eight times as fast.
const badDisk = (disk: Disk) => {
  const g = globalThis as any;
  const now = g.disk as Disk | undefined;
  g.disk = disk;
  if (now) return;
  const FAST = 8;
  const { setTimeout: later } = g;
  g.setTimeout = (act: unknown, ms = 0, ...more: unknown[]) => later(act, ms / FAST, ...more);
  const { timeout } = AbortSignal;
  AbortSignal.timeout = (ms) => timeout.call(AbortSignal, Math.ceil(ms / FAST));
  const clock = Date.now;
  Date.now = () => clock() + g.disk.skew;
  const no = (name: string) => new DOMException(name === "QuotaExceededError" ? "Quota exceeded." : "Internal error.", name);
  const asks = (real: () => IDBOpenDBRequest, how: Disk["store"] | "well") => {
    if (how === "well") return real();
    const asked = {} as any;
    if (how === "hangs") return asked;
    if (how === "fails") {
      asked.error = no("UnknownError");
      later(() => asked.onerror?.({ target: asked }), 5);
      return asked;
    }
    later(() => {
      const on = real();
      for (const type of ["upgradeneeded", "success", "error", "blocked"])
        on.addEventListener(type, () => {
          if (type !== "blocked") Object.assign(asked, type === "error" ? { error: on.error } : { result: on.result, transaction: on.transaction });
          asked[`on${type}`]?.({ target: asked });
        });
    }, 150);
    return asked;
  };
  const { open, deleteDatabase } = IDBFactory.prototype;
  IDBFactory.prototype.open = function (...of) {
    return asks(() => open.apply(this, of), g.disk.store === "keeps" ? "well" : g.disk.store);
  };
  IDBFactory.prototype.deleteDatabase = function (name) {
    return asks(() => deleteDatabase.call(this, name), g.disk.store === "keeps" ? "fails" : g.disk.store);
  };
  for (const word of ["put", "add"] as const) {
    const real = IDBObjectStore.prototype[word];
    IDBObjectStore.prototype[word] = function (...of: [unknown, IDBValidKey?]) {
      if (g.disk.full) throw no("QuotaExceededError");
      return real.apply(this, of);
    };
  }
  for (const word of ["open", "has", "delete"] as const) {
    const real = CacheStorage.prototype[word] as (name: string) => Promise<any>;
    (CacheStorage.prototype as any)[word] = function (name: string) {
      if (g.disk.caches === "hangs") return new Promise(() => {});
      return g.disk.caches === "fails" ? Promise.reject(no("UnknownError")) : real.call(this, name);
    };
  }
  const { put } = Cache.prototype;
  Cache.prototype.put = function (...of) {
    return g.disk.full ? Promise.reject(no("QuotaExceededError")) : put.apply(this, of);
  };
  if (typeof Storage === "undefined") return;
  const { getItem, setItem } = Storage.prototype;
  Storage.prototype.getItem = function (name) {
    if (g.disk.page === "fails") throw no("UnknownError");
    return getItem.call(this, name);
  };
  Storage.prototype.setItem = function (name, says) {
    if (g.disk.page !== "well") throw no("QuotaExceededError");
    setItem.call(this, name, says);
  };
};

const walkOfLeaving = async (browser: Browser, seed: number): Promise<string | null> => {
  // Mulberry32: the same steps for the same number.
  let drawnFrom = seed * 7919;
  const draw = () => {
    let t = (drawnFrom = (drawnFrom + 0x6d2b79f5) | 0);
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
  };
  const one = <T>(...of: T[]): T => of[Math.floor(draw() * of.length)];
  const inApp = draw() < 0.5;
  const did: string[] = [];
  const context = await browser.newContext();
  const disk: Disk = { full: false, store: "well", caches: "well", page: "well", skew: 0 };
  // The app's file beside the databases, and the room kept for it.
  let out: string | true | undefined;
  let spare = draw() < 0.5;
  const notes = (sign: string | true) => {
    if (disk.full && !spare) return { error: "full" };
    if (disk.full) spare = false;
    out = sign;
    return { mended: 0 };
  };
  await context.exposeBinding("theApp", (_, call: string) => {
    const [word, sign] = call.split(" ");
    if (word === "mendStart" || word === "mendAgain" || word === "mendKeep") return { mended: 0, whole: true, ...(out && { out }) };
    if (word === "mendLeaves") return notes(sign ?? true);
    if (word === "mendGone") return notes(sign ?? out ?? true);
    if (word === "mendStays" || word === "mendNew") out = undefined;
    return { mended: 0 };
  });
  const eye = await context.newPage();
  await eye.goto(origin);
  /// Whose account the disk holds.
  const here = () =>
    eye.evaluate(
      () =>
        new Promise<string | null>((done) => {
          const asked = indexedDB.open("moose");
          asked.onupgradeneeded = () => asked.transaction!.abort();
          asked.onerror = () => done(null);
          asked.onsuccess = () => {
            const db = asked.result;
            const kv = db.transaction("kv").objectStore("kv");
            const [held, signIn] = [kv.count(IDBKeyRange.bound("account", "account@2")), kv.get("signIn")];
            kv.transaction.oncomplete = () => (db.close(), done(held.result > 0 ? signIn.result : null));
          };
        }),
    );
  type Open = Pick<Tab, "page" | "worker"> & { opened: boolean; locked: boolean; asks: number; fresh: boolean };
  let tabs: Open[] = [];
  /// `is`: "here", or "left" once that is decided; `cut`: a sign-out was asked
  /// for and nobody heard what came of it, so that either is right. `wanted`:
  /// one that nothing refuses was asked for; `went`: it went while its home was asked.
  /// `noted`: where that it left can still be read, unless all of it is lost.
  let account: { sign: string; is: "here" | "left"; cut: boolean; noted: Set<string>; wanted?: boolean; went?: boolean } | null = null;
  let wrong: string | null = null;
  const nowSo = (disk: Disk) => void ((globalThis as any).disk = disk);
  const answered = <T>(said: Promise<T>) => Promise.race([said, eye.waitForTimeout(90_000).then((): never => { throw new Error("A start never said anything."); })]);
  const opens = (tab: Open, how: string) => {
    tab.opened = true;
    tab.locked = false;
    if (!account || account.is === "left") throw new Error(`An account that left opened, by ${how}.`);
    account.cut = false;
  };
  const kill = async (tab: Open) => {
    tabs = tabs.filter((each) => each !== tab);
    if (tab.asks > 0 && account) account.cut = true;
    await tab.page.close();
  };
  const start = async (stays = false): Promise<void> => {
    const tab = { ...(await loaded(context)), opened: false, locked: false, asks: 0, fresh: false };
    await tab.page.evaluate((inApp) => {
      const g = globalThis as any;
      if (inApp) g.app = g.theApp;
      g.worker.addEventListener("message", ({ data }: MessageEvent) => data.type === "reload" && (g.stale = true));
    }, inApp);
    await Promise.all([tab.page.evaluate(badDisk, disk), tab.worker.evaluate(badDisk, disk)]);
    await tab.worker.evaluate(() => {
      const g = globalThis as any;
      g.documents = { AQ: { devices: [{ device: "device" }] } };
      g.fetch = (url: unknown, how: RequestInit = {}) => {
        const [home, wait] = [g.home ?? "yes", (ms: number) => new Promise((done) => setTimeout(done, ms))];
        const answer = async () => {
          if ((how.method ?? "GET") !== "GET") return home.endsWith("no") ? Response.json({ message: "No." }, { status: 403 }) : Response.json({});
          return String(url).includes("/.well-known/moose/id/") ? new Response(Uint8Array.from([1])) : new Response(null, { status: 404 });
        };
        if (home === "never") return new Promise((_, no) => how.signal?.addEventListener("abort", () => no(how.signal!.reason)));
        return home.startsWith("late") ? wait(6_000).then(answer) : answer();
      };
    });
    tabs.push(tab);
    // However odd the disk is, a start says something.
    const said = await answered(tab.worker.evaluate(
      (stays) => (globalThis as any).inside.serve({ op: "init", stays }).then((r: any) => (r.locked ? "locked" : r.account ? "open" : "none"), (e: any) => e.code ?? e.message),
      stays,
    ));
    did.push(`  starts${stays ? " at the person's word" : ""}: ${said}`);
    if (said === "open") return opens(tab, "a start");
    if (said === "locked") {
      tab.locked = true;
      // The person knows whether they left, and says so truly.
      const by = await tab.worker.evaluate(() => (globalThis as any).inside.serve({ op: "unlock", pin: "482913" }).then((r: any) => r.account, (e: any) => e.message));
      did.push(`  unlocks: ${by}`);
      if (by === true) opens(tab, "an unlock");
      return;
    }
    if (said === "none") {
      tab.fresh = true;
      return;
    }
    if (said === "UNSURE" && account?.is === "here" && draw() < 0.7) {
      await kill(tab);
      return start(true);
    }
  };
  const asksToLeave = async (tab: Open) => {
    const [anyway, home] = [draw() < 0.4, one("yes", "no", "late yes", "late no", "never")];
    const mine = account!;
    if (anyway) mine.wanted = true;
    const takes = () => new Set([...(disk.caches === "well" && !disk.full ? ["caches"] : []), ...(disk.page === "well" ? ["page"] : []), ...(inApp && (!disk.full || spare) ? ["app"] : [])]);
    const before = takes();
    const leaves = () => {
      const now = takes();
      // Nothing that lasts may say so, and what is stored may be there still.
      mine.noted = new Set([...before].filter((place) => now.has(place)));
      if (mine.noted.size > 0) mine.is = "left";
      else mine.cut = true;
    };
    did.push(`  signs out${anyway ? " anyway" : ""}, the home says ${home}`);
    tab.asks++;
    const asked = tab.worker
      .evaluate(
        ([anyway, home]) => {
          (globalThis as any).home = home;
          return (globalThis as any).inside.serve({ op: "signOutHere", anyway }).then(() => "left", (e: any) => e.code ?? e.message);
        },
        [anyway, home] as const,
      )
      .catch(() => "closed");
    const heard = asked.then(async (said) => {
      if (said === "closed") return;
      did.push(`  the sign-out: ${said}`);
      tab.asks--;
      if (said === "left") mine.wanted = true;
      if (said === "STILL_LISTED" && mine.went && !mine.wanted && !mine.cut) wrong = "The home refused, and the account is gone.";
      if (said !== "left" && said !== "UNDELETED") return;
      tab.opened = false;
      if (mine.is === "here") leaves();
      if (said === "left") await clearsBrowser(tab.page).catch(() => undefined);
    });
    await Promise.race([heard, tab.page.waitForTimeout(one(0, 60, 400, 1_500, 8_000))]);
    // By then whatever takes a note has it.
    if (anyway && tab.asks > 0) {
      await tab.page.waitForTimeout(500);
      leaves();
    }
  };
  const loses = (place: string) => {
    if (account?.is === "left" && account.noted.delete(place) && account.noted.size === 0) Object.assign(account, { is: "here", cut: true });
  };
  const moves: [number, string, () => Promise<unknown> | undefined][] = [
    [6, "a tab opens", () => (tabs.length < (inApp ? 1 : 3) ? start() : undefined)],
    [4, "a tab is closed", () => (tabs.length > 0 ? kill(one(...tabs)) : undefined)],
    [5, "a tab is loaded anew", () => (tabs.length > 0 ? kill(one(...tabs)).then(() => start()) : undefined)],
    [7, "somebody signs out", () => ((of) => (of.length > 0 ? asksToLeave(one(...of)) : undefined))(tabs.filter((t) => t.opened))],
    [2, "time goes by", () => eye.waitForTimeout(one(300, 1_300))],
    [3, "the disk is full", async () => void (disk.full = true)],
    [2, "the store is odd", async () => void (disk.store = one("hangs", "fails", "late", "keeps", "keeps"))],
    [2, "the caches are odd", async () => void (disk.caches = one("hangs", "fails"))],
    [1, "the page's own storage is odd", async () => void (disk.page = one("full", "fails"))],
    [5, "all of it is well", async () => void (Object.assign(disk, { full: false, store: "well", caches: "well", page: "well" }), (spare = true))],
    [2, "the clock jumps", async () => void (disk.skew = one(-3_600_000, 0, 3_600_000, 86_400_000))],
    [1, "the page's own storage is cleared", () => (loses("page"), eye.evaluate(() => localStorage.clear()))],
    [1, "the app's file is lost", async () => (loses("app"), void (out = undefined))],
    [1, "the app's file can't be read", async () => void (inApp && (out = true))],
    [
      5,
      "somebody signs in",
      async () => {
        const tab = tabs.find((t) => t.fresh);
        if (!tab || (await here())) return;
        const said = await tab.worker.evaluate(async (snapshot) => {
          const { inside } = globalThis as any;
          const made = { home: "here.example", identity: JSON.stringify({ document: "AQ" }), servers: {}, list: [], vaultKey: null, recovery: null, recoveryMadeAt: 0, friends: [], verified: [], keyNotices: [], conversations: [], asked: {}, outbox: [], dmsToStart: [], dmsAtHome: true, profileKey: "AA", spaces: { "here.example/7": { snapshot, intent: null, invites: [] } } };
          try {
            await inside.readyForAccount();
            await inside.finishAccount(made, { token: "a token" });
            return "signed in";
          } catch (e: any) {
            return e.message as string;
          }
        }, snapshotOf("7"));
        did.push(`  the sign-in: ${said}`);
        const sign = await here();
        if (!sign) return;
        account = { sign, is: "here", cut: said !== "signed in", noted: new Set() };
        tab.opened = said === "signed in";
        tab.fresh = false;
      },
    ],
    [
      2,
      "a PIN is set",
      async () => {
        const tab = tabs.find((t) => t.opened && t.asks === 0);
        if (!tab || disk.full || disk.store !== "well") return;
        did.push(`  ${await tab.worker.evaluate(() => (globalThis as any).inside.serve({ op: "lockSet", current: null, pin: { pin: "482913" }, passkey: null }).then(() => "set", (e: any) => e.message))}`);
      },
    ],
  ];
  // Some of it often and some hardly ever, another in each walk: what needs
  // several of the same kind one after the other comes up too.
  for (const move of moves) move[0] *= one(0.3, 1, 1, 4);
  const all = moves.reduce((sum, [weight]) => sum + weight, 0);
  try {
    await device(context, false, { token: "a token", identity: JSON.stringify({ document: "AQ" }) });
    account = { sign: (await here())!, is: "here", cut: false, noted: new Set() };
    await start();
    for (let step = 0; step < LEAVING_STEPS; step++) {
      let at = draw() * all;
      const [, name, move] = moves.find(([weight]) => (at -= weight) < 0)!;
      did.push(name);
      await move();
      await Promise.all(tabs.flatMap(({ page, worker }) => [page.evaluate(nowSo, disk), worker.evaluate(nowSo, disk)]));
      for (const tab of tabs) if (await tab.page.evaluate(() => (globalThis as any).stale)) await kill(tab).then(() => start());
      const is = await here();
      const asked = tabs.some((t) => t.asks > 0);
      if (account && is !== account.sign) {
        if (account.is === "here" && !account.cut && !asked) throw new Error(is ? "Another account took its place." : "An account that didn't leave is gone.");
        account.is = "left";
        account.went = true;
      }
      if (wrong) throw new Error(wrong);
    }
    return null;
  } catch (error) {
    did.push(`FAILED${inApp ? ", in an app" : ""}: ${(error as Error).message}`);
    return `walk ${seed}: ${did.at(-1)}\n${did.join("\n")}`;
  } finally {
    if (process.env.MOOSE_LEAVINGS) console.log(`walk ${seed}\n${did.join("\n")}`);
    await context.close();
  }
};

test("in no order of steps does an account that left open again, or one that didn't leave go", async ({ browser }) => {
  test.skip(FIREFOX || WEBKIT, "what is made to fail here fails by Chromium's words");
  const [from, to] = LEAVINGS;
  test.setTimeout(60_000 + (to - from) * 60_000);
  const seeds = Array.from({ length: to - from }, (_, n) => from + n);
  const bad: string[] = [];
  await Promise.all([0, 1, 2].map(async () => {
    for (let seed = seeds.shift(); seed !== undefined; seed = seeds.shift()) {
      const said = await walkOfLeaving(browser, seed);
      if (said) bad.push(said);
    }
  }));
  expect(bad.join("\n\n")).toBe("");
});

lasting("an account signed out while something holds all that is stored is noted to have left, and doesn't open at a later start", async ({ context }) => {
  test.setTimeout(120_000);
  await device(context);
  const app = await tab(context);
  const holder = await context.newPage();
  await holder.goto(origin);
  await holder.evaluate(
    () =>
      new Promise<void>((done) => {
        indexedDB.open("moose").onsuccess = (e) => {
          const db = (e.target as IDBOpenDBRequest).result;
          const kv = db.transaction("kv", "readwrite").objectStore("kv");
          const again = () => {
            kv.count().onsuccess = again;
            done();
          };
          again();
        };
      }),
  );
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    g.answer = null;
    g.inside.serve({ op: "signOutHere", anyway: true }).then(
      () => (g.answer = "done"),
      (error: Error) => (g.answer = error.message),
    );
  });
  await expect.poll(() => app.page.evaluate(() => caches.has("leaving")), { timeout: 20_000 }).toBe(true);
  // The page isn't left waiting for it either.
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).answer), { timeout: 30_000 }).not.toBeNull();
  await app.page.close();
  await holder.close();
  const next = await loaded(context);
  expect(await opensWith(next)).toEqual([false, true]);
  expect(await holdsAccount(next.page)).toBe(false);
});

test("an account whose key doesn't open it is said to be damaged, and goes only at the person's word", async ({ context }) => {
  await device(context);
  const beside = await context.newPage();
  await beside.goto(origin);
  await beside.evaluate(
    () =>
      new Promise<void>((done) => {
        indexedDB.open("moose").onsuccess = (e) => {
          const db = (e.target as IDBOpenDBRequest).result;
          const kv = db.transaction("kv", "readwrite").objectStore("kv");
          const was = kv.get("account");
          was.onsuccess = () => {
            new Uint8Array(was.result.data)[0] ^= 1;
            kv.put(was.result, "account").onsuccess = () => (db.close(), done());
          };
        };
      }),
  );
  const app = await loaded(context);
  const init = () => app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "init" }).then((r: any) => r.account, (e: any) => [e.code, e.message]));
  expect(await init()).toEqual(["UNREAD", expect.stringMatching(/^The file that holds your account is missing or damaged on this device\./)]);
  expect(await holdsAccount(beside)).toBe(true);
  expect(await app.worker.evaluate(() => (globalThis as any).inside.serve({ op: "eraseDamaged" }))).toMatchObject({ account: false });
  expect(await holdsAccount(beside)).toBe(false);
});

test("no server is asked to make an account where this device has no room for it, or can't put away what was here", async ({ context }) => {
  await context.addInitScript(() => Object.assign(globalThis, { free: 60e6, ways: { mendStart: { mended: 0, whole: true }, mendNew: { mended: 0 } } }));
  const app = await loaded(context);
  await app.worker.evaluate(async () => {
    const g = globalThis as any;
    g.asked = [];
    g.fetch = async (url: string) => {
      g.asked.push(String(url).split("/").at(-1));
      return Response.json({ ceremony: "c", options: {}, token: "t" });
    };
    await g.inside.serve({ op: "init" });
    g.asked = [];
  });
  const free = (bytes: number) => app.page.evaluate((bytes) => ((globalThis as any).free = bytes), bytes);
  const asks = (request: object) =>
    app.worker.evaluate(async (request) => {
      const g = globalThis as any;
      const said = await g.inside.serve(request).then(() => "done", (e: Error) => e.message);
      return [said, g.asked.filter((each: string) => /^(start|finish)$/.test(each))];
    }, request);
  const start = { op: "passkeyStart", displayName: "Ada", admission: { open: true } };
  const finish = { op: "passkeyFinish", credentialId: "AQ", prfOutput: "AQ", credential: {} };
  await free(30e6);
  expect(await asks(start)).toEqual(["The disk is full.", []]);
  await free(3e9);
  expect(await asks(start)).toEqual(["done", ["start"]]);
  // As it has been full before, clearly more is to be free again; what is free is asked for only now and then while there is plenty.
  await app.page.waitForTimeout(2_100);
  await free(30e6);
  await app.page.waitForTimeout(8_100);
  expect(await asks(finish)).toEqual(["The disk is full.", ["start"]]);
  await free(3e9);
  // Something was made for it by then, so nothing says that nothing was.
  const refused = await app.worker.evaluate(async () => {
    const { inside } = globalThis as any;
    const { put } = IDBObjectStore.prototype;
    IDBObjectStore.prototype.put = () => {
      throw new DOMException("No room.", "QuotaExceededError");
    };
    return inside.readyForAccount().then(() => "ready", (e: Error) => e.message).finally(() => (IDBObjectStore.prototype.put = put));
  });
  expect(refused).toMatch(/^This device is full\. .* on it, then try again\.$/);
  await app.page.evaluate(() => ((globalThis as any).ways.mendNew = { error: "later" }));
  expect(await asks(finish)).toEqual([expect.stringMatching(/couldn't put away what was stored here before/), ["start"]]);
  // The passkey made for it is still good.
  await app.page.evaluate(() => ((globalThis as any).ways.mendNew = { mended: 0 }));
  expect(await asks(finish)).toEqual(["done", ["start", "finish"]]);
});

test("no server is asked to make an account where the browser doesn't take what one needs", async ({ context }) => {
  const app = await loaded(context);
  await app.worker.evaluate(async () => {
    const g = globalThis as any;
    await g.inside.serve({ op: "init" });
    g.asked = [];
    g.fetch = async (url: string) => (g.asked.push(String(url).split("/").at(-1)), Response.json({ ceremony: "c", options: {} }));
    const { put } = IDBObjectStore.prototype;
    IDBObjectStore.prototype.put = function (...args) {
      if (g.full && args[0]?.length > 500_000) throw new DOMException("No room.", "QuotaExceededError");
      return put.apply(this, args);
    };
  });
  const asks = (full: boolean) =>
    app.worker.evaluate(async (full) => {
      const g = globalThis as any;
      g.full = full;
      const said = await g.inside.serve({ op: "passkeyStart", displayName: "Ada", admission: { open: true } }).then(() => "done", (e: Error) => e.message);
      return [said, g.asked.filter((each: string) => each === "start")];
    }, full);
  expect(await asks(true)).toEqual(["This device is full. Free up some space on it, then try again. Nothing was changed.", []]);
  // Nor where this tab's storage was closed for good.
  await app.worker.evaluate(() => (globalThis as any).inside.store().close());
  expect(await asks(true)).toEqual([expect.stringContaining("This device is full."), []]);
  expect(await asks(false)).toEqual(["done", ["start"]]);
  // Nothing of the try is left.
  expect(
    await app.page.evaluate(
      () =>
        new Promise((done) => {
          indexedDB.open("moose").onsuccess = (e) => {
            const db = (e.target as IDBOpenDBRequest).result;
            const names = db.transaction("kv").objectStore("kv").getAllKeys();
            names.onsuccess = () => (db.close(), done(names.result.filter((name) => String(name).startsWith("traces"))));
          };
        }),
    ),
  ).toEqual([]);
});

test("a first page whose storage was closed for good makes no account over one made in another tab since", async ({ context }) => {
  const app = await loaded(context);
  await app.worker.evaluate(async () => {
    const g = globalThis as any;
    await g.inside.serve({ op: "init" });
    g.asked = [];
    g.fetch = async (url: string) => (g.asked.push(String(url).split("/").at(-1)), Response.json({ ceremony: "c", options: {} }));
    g.inside.store().close();
  });
  await device(context);
  const said = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    const said = await g.inside.serve({ op: "passkeyStart", displayName: "Ada", admission: { open: true } }).then(() => "done", (e: Error) => e.message);
    return [said, g.asked.includes("start")];
  });
  expect(said).toEqual([expect.not.stringMatching(/^done$/), false]);
  expect(await holdsAccount(app.page)).toBe(true);
});

test("the warning of a full disk goes once there is room, though the browser refused even to look for it", async ({ context }) => {
  test.skip(FIREFOX || WEBKIT, "only Chromium closes its databases on a full disk");
  test.setTimeout(60_000);
  await device(context);
  const app = await tab(context);
  await write(app, "before");
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    const { open } = CacheStorage.prototype;
    g.refused = 0;
    CacheStorage.prototype.open = function (name) {
      if (g.roomAgain) return open.call(this, name);
      g.refused++;
      return Promise.reject(new DOMException("Quota exceeded.", "QuotaExceededError"));
    };
    const { transaction } = IDBDatabase.prototype;
    const closed = new Set<IDBDatabase>();
    IDBDatabase.prototype.transaction = function (...asked: Parameters<typeof transaction>) {
      if (!g.roomAgain && !closed.has(this)) {
        closed.add(this);
        this.close();
        setTimeout(() => this.dispatchEvent(new Event("close")));
      }
      return transaction.apply(this, asked);
    };
  });
  await write(app, "kept back").catch(() => undefined);
  const warns = () => app.worker.evaluate(() => (globalThis as any).inside.accountWarning());
  await expect.poll(warns).toMatch(/^This device is full\./);
  // Longer than it waits between two tries at first.
  await app.page.waitForTimeout(6_000);
  expect(await app.worker.evaluate(() => (globalThis as any).refused)).toBeGreaterThan(2);
  expect(await warns()).toMatch(/^This device is full\./);
  await app.worker.evaluate(() => void ((globalThis as any).roomAgain = true));
  await expect.poll(warns, { timeout: 20_000 }).not.toMatch(/nothing is sent or received/);
  expect(await rows(app)).toEqual([["before", "on its way"], ["kept back", "not sent"]]);
});

/// A page whose worker is a stand-in: what it was last given of a draft goes
/// with each handing over, which takes a while, and fails with `stale` set.
async function handing(context: BrowserContext) {
  const page = await context.newPage();
  await page.addInitScript(() => {
    let draft = "";
    globalThis.Worker = class extends EventTarget {
      onmessage: ((e: { data: unknown }) => void) | null = null;
      constructor() {
        super();
        ((globalThis as any).made ??= []).push(this);
      }
      terminate() {}
      postMessage({ id, request }: any) {
        const says = (value: unknown) => this.onmessage?.({ data: { id, reply: { ok: true, value } } });
        if (request.op === "keepDrafts") [{ text: draft }] = Object.values(request.drafts) as [{ text: string }];
        if (request.op === "handOver") return request.to.postMessage(draft), says(true);
        if (request.op === "saveFor")
          return void (request.from.onmessage = ({ data }: MessageEvent) => {
            sessionStorage.setItem("handed", `${sessionStorage.getItem("handed") ?? ""}${data};`);
            const stale = (globalThis as any).stale;
            setTimeout(() => (stale ? this.onmessage?.({ data: { id, reply: { ok: false, message: "changed", code: "STALE" } } }) : says({ epoch: "next" })), 800);
          });
        if (request.op === "savedBy") sessionStorage.setItem("saved", `${sessionStorage.getItem("saved") ?? ""}${request.marks.epoch};`);
        says(null);
      }
    } as unknown as typeof Worker;
  });
  await page.goto(origin);
  const loads = { times: 0 };
  page.on("load", () => loads.times++);
  return { page, loads };
}

test("what is written while the page is about to start anew is stored before it does", async ({ context }) => {
  const { page, loads } = await handing(context);
  await page.evaluate(async () => {
    const [session, drafts] = ["/src/session.ts", "/src/drafts.ts"];
    const { client } = await import(session);
    const { keepDraft, store } = await import(drafts);
    client.mayStartAnew = () => (store(), true);
    keepDraft("a", { text: "half" });
    (globalThis as any).made[0].onmessage({ data: { type: "anew" } });
    const handed = async () => {
      while (!sessionStorage.getItem("handed")) await new Promise((done) => setTimeout(done, 20));
    };
    void handed().then(() => keepDraft("a", { text: "half a sentence" }));
  });
  await expect.poll(() => loads.times, { timeout: 15_000 }).toBe(1);
  expect(await page.evaluate(() => sessionStorage.getItem("handed"))).toBe("half;half a sentence;");
  // The first worker heard of each, or its next would pass for another tab's.
  expect(await page.evaluate(() => sessionStorage.getItem("saved"))).toBe("next;next;");
});

test("the page doesn't start anew while something is written that no draft keeps, nor in a call where another tab changed the keys", async ({ context }) => {
  const { page, loads } = await handing(context);
  await page.evaluate(async () => {
    const session = "/src/session.ts";
    const { client } = await import(session);
    const g = globalThis as any;
    Object.assign(g, { client, anew: () => g.made[0].onmessage({ data: { type: "anew" } }) });
    document.body.innerHTML = '<form data-kept><textarea aria-label="Message"></textarea></form><input aria-label="Profile" /><input aria-label="Name" value="Ada" /><input type="search" aria-label="Search" />';
  });
  const asked = async () => {
    await page.evaluate(() => (globalThis as any).anew());
    await page.waitForTimeout(3_500);
    return [loads.times, await page.evaluate(() => sessionStorage.getItem("handed"))];
  };
  await page.getByLabel("Profile").fill("half a sentence");
  expect(await asked()).toEqual([0, null]);
  await page.getByLabel("Profile").fill("");
  // A call begins while the other worker stores.
  await page.evaluate(() => {
    const g = globalThis as any;
    g.stale = true;
    g.client.mayStartAnew = () => !g.sessionStorage.getItem("handed");
  });
  expect(await asked()).toEqual([0, ";"]);
  await page.evaluate(() => {
    const g = globalThis as any;
    g.stale = false;
    g.client.mayStartAnew = () => true;
  });
  await page.getByLabel("Message").fill("in the drafts");
  await page.getByLabel("Search").fill("anything");
  // What was put back as it was is no loss.
  await page.getByLabel("Name").fill("Ada L");
  await page.getByLabel("Name").fill("Ada");
  await page.evaluate(() => (globalThis as any).anew());
  await expect.poll(() => loads.times, { timeout: 15_000 }).toBe(1);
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
        // One of another home is passed over.
        if (address.endsWith(`@${hub}`)) await g.until(() => g.inside.saved().heardMove);
        else await new Promise((done) => setTimeout(done, 300));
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
    const read = () => Array.from({ length: 50 }, (_, i) => inside.profiles.has(`f${i}@here.example`)).filter(Boolean).length;
    await (globalThis as any).until(() => told > 0 && read() === 50);
    // Nor is it told again.
    await new Promise((r) => setTimeout(r, 300));
    return { told, read: read() };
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

test("an invite to a community that moved leads to its new place, however large that one's number is", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await app.worker.evaluate(() => {
    (globalThis as any).fetch = async (url: string) =>
      url.includes("new.example")
        ? Response.json({ name: "Quilting", member_count: 3 })
        : new Response('{"code":"SPACE_MOVED","message":"It moved.","moved_to":{"domain":"new.example","space": 3214383187386243922}}', { status: 409 });
  });
  const seen = (await ask(app, { op: "preview", host: HUB, inviteCode: INVITE_THERE })) as { movedTo: string };
  expect(seen.movedTo).toMatch(new RegExp(`^https?://new\\.example/invite#${INVITE_THERE}\\.3214383187386243922$`));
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

test("an odd answer where the home should say what was done to the account leaves what it said before, and the app goes on", async ({ context }) => {
  const app = await amongFriends(context, { friends: [] });
  const after = await app.worker.evaluate(async () => {
    const g = globalThis as any;
    const { readNotices, homeScreen, push } = g.inside;
    const { fetch } = g;
    let says: unknown;
    g.fetch = async (url: string, init: RequestInit = {}) => (String(url).endsWith("/v1/account/notices") ? new Response(says as string) : fetch(url, init));
    const shows = async (said: string) => {
      says = said;
      await readNotices();
      push();
      await new Promise((done) => setTimeout(done, 50));
      const { passwordChanged, passwordWaiting } = homeScreen();
      return [passwordChanged?.ids, passwordWaiting?.due];
    };
    const good = { notices: [{ id: 3, kind: "password", device_key: null, at: 5 }], request: { at: 6, due: 7, device_key: "k" } };
    const cut = JSON.stringify(good).slice(0, 40);
    const first = await shows(JSON.stringify(good));
    const odd: unknown[] = [];
    for (const said of ["", "<html></html>", cut, "null", "[]", "{}", '{"items":[]}', '{"notices":null}', '{"notices":[null]}', '{"notices":[{"kind":"password"}]}', '{"notices":[],"request":{}}', '{"notices":[],"request":"soon"}']) odd.push(await shows(said));
    return { first, odd: [...new Set(odd.map((o) => JSON.stringify(o)))], none: await shows('{"notices":[],"request":null}') };
  });
  expect(after).toEqual({ first: [[3], 7], odd: ["[[3],7]"], none: [undefined, undefined] });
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

test("a join of a conversation that moved goes on where it is now, and not to and fro between two servers", async ({ context }) => {
  const join = JSON.stringify({ join: { inviteCode: "AA" }, root: "AA" });
  await device(context, false, { spaces: { [ROOM]: { snapshot: null, intent: join, invites: [] } } });
  const app = await tab(context);
  const place = () =>
    app.worker.evaluate((room) => {
      const { saved, sessionOf } = (globalThis as any).inside;
      const { host, space, refused, screen } = sessionOf(room).conn.spaces.get(room);
      return { host, space, at: saved().spaces[room].at, intent: saved().spaces[room].intent, refused, notice: screen.notice };
    }, ROOM);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: false }] });
  await says(app, HOME, { space: "7", events: [{ type: "joinMoved", domain: "b.example", space: "5" }] });
  const at = { host: "b.example", space: "5" };
  expect(await place()).toEqual({ ...at, at, intent: join, refused: false, notice: null });
  await says(app, "b.example", { space: "", events: [{ type: "signedIn", member: false }] });
  await says(app, "b.example", { space: "5", events: [{ type: "joinMoved", domain: HOME, space: "7" }] });
  expect(await place()).toEqual({ ...at, at, intent: join, refused: true, notice: expect.stringContaining("each say that this conversation is at the other one") });
});

test("a join of a community that two servers send to each other ends, and says why", async ({ context }) => {
  const kept = { snapshot: null, intent: JSON.stringify({ join: { inviteCode: "AA" } }), inviteLink: null };
  await device(context, false, { servers: { "a.example": kept } });
  const app = await tab(context);
  const after = await app.worker.evaluate(async () => {
    const { joinAt, conns, saved } = (globalThis as any).inside;
    Object.assign(globalThis, { outOf: ["0", "5", "", undefined] });
    const places = () => Object.keys(saved().servers).filter((s) => !s.startsWith("here"));
    joinAt(conns.get("a.example"), "b.example", "5");
    const [there] = places();
    const refused = new Promise((_, no) => (conns.get(there).joining = { resolve() {}, reject: no })).catch((e: Error) => e.message);
    joinAt(conns.get(there), "a.example", "0");
    return { there, left: places(), said: await refused };
  });
  expect(after).toEqual({ there: "b.example!5", left: [], said: expect.stringContaining("each say that this community is at the other one") });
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
      // Until it is read there is none either.
      if (i < 2) await new Promise((r) => setTimeout(r, 100));
      else await (globalThis as any).until(() => inside.networkOf(host).length > 0);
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
      await g.until(() => g.inside.requests().length === 2);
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
    c.session.invites = () => JSON.stringify(links.map((_, id) => ({ id: `${id}`, state: "open", joined: [] })));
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
      IDBFactory.prototype.open = (name: string, version?: number) => {
        if (name !== bad) return real(name, version);
        const failed: any = { error: new DOMException("Internal error opening backing store for indexedDB.open.", "UnknownError") };
        setTimeout(() => failed.onerror?.());
        return failed;
      };
      // Damaged until it is deleted.
      const drop = indexedDB.deleteDatabase.bind(indexedDB);
      IDBFactory.prototype.deleteDatabase = (name: string) => {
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
      (IDBFactory.prototype as any)[does] = (of: string, ...rest: unknown[]) => (of === name ? {} : real(of, ...rest));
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
  await hearsLeaving(app);
  await leaves(app, "erased");
  expect(await heard(app)).toEqual([LEFT_OPEN]);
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
  await leaves(app, "erased");
  expect(await names()).toEqual(["moose", "moose-history"]);
  expect(await holdsAccount(other)).toBe(false);
  expect(await other.evaluate(() => (globalThis as any).heard)).toBe("signed out");
  await other.evaluate(() => (globalThis as any).held.close());
  await expect.poll(names, { timeout: 20_000 }).toEqual(["moose"]);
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
      ["/src/shared/ways.ts", silentOne] as const,
    );
    expect(answer).toBe("ok");
  });

test("files uploaded again give up the room of the first ones, one that fails gives up its own, and the next try sends the rest as it is", async ({ context }) => {
  await device(context);
  const one = await tab(context);
  await says(one, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await one.worker.evaluate(async (room) => {
    const g = globalThis as any;
    const { inside } = g;
    g.answers = [204, 204, 204, 400, 204];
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
    await g.uploaded(room);
    await inside.serve({ op: "send", conversation: room, key: "k1", channel: 1, text: "both", files });
    g.givenUp = 0;
  }, ROOM);
  // Its server hasn't got both: they are uploaded once more by themselves.
  await says(one, HOME, { space: "7", refuse: "both", missing: true });
  await expect.poll(() => rows(one)).toEqual([["both", "not sent"]]);
  const seen = () => one.worker.evaluate(() => [(globalThis as any).givenUp, (globalThis as any).answers.length]);
  expect(await seen()).toEqual([3, 1]);
  await one.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await ask(one, { op: "sendAgain", key: "k1" });
  await expect.poll(() => sends(one)).toEqual(["both"]);
  expect(await rows(one)).toEqual([["both", "on its way"]]);
  expect(await seen()).toEqual([3, 0]);
});

/// Has the messages' database say it is damaged until it is deleted: it
/// doesn't open ("shut"), or the message `torn` can't be read, nor with
/// `keys` any list of keys it is in. `stops`: what a repair does to it never
/// ends, once it was deleted or before.
const damaged = ({ worker }: Tab, torn: number | "shut", stops: "after" | "before" | null = null, keys = false) =>
  worker.evaluate(
    ([torn, stops, keys]) => {
      // On the prototype: WebKit's worker may forget what is put on `indexedDB` itself.
      let bad = true;
      const broken = () => {
        const failed: any = { error: new DOMException("Internal error.", "UnknownError") };
        setTimeout(() => failed.onerror?.());
        return failed;
      };
      const open = indexedDB.open.bind(indexedDB);
      IDBFactory.prototype.open = (name: string, version?: number) => (bad && torn === "shut" && name === "moose-history" ? broken() : open(name, version));
      const drop = indexedDB.deleteDatabase.bind(indexedDB);
      IDBFactory.prototype.deleteDatabase = (name: string) => {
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
  expect(await next.worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.heardAgain, ROOM)).toEqual([[1, 0]]);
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
  await expect(ask(app, { op: "followMove", address: "ada@old.example", removed: false })).rejects.toThrow("has just changed");
  await expect(ask(app, { op: "followMove", address: "ada@new.example", removed: true })).rejects.toThrow("has just changed");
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

  // The move they were asked about.
  await look(`(i) => { i.saved().heardMove = "moved"; i.moveAsked(); }`);
  await ask(app, { op: "followMove", address: "ada@new.example", removed: false });
  expect(await look("(i) => [i.saved().heardMove ?? null, i.saved().moveMine ?? false, JSON.parse(i.saved().identity).document]")).toEqual([null, true, "moved"]);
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

// -- After a failover ---------------------------------------------------------------

const BEFORE = [message(1, "one"), message(2, "two"), message(3, "three"), message(4, "four")];
/// The channels the engine was told are settled.
const settled = ({ worker }: Tab): Promise<number[]> =>
  worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.settles, ROOM);
const unsettled = ({ worker }: Tab): Promise<any> => worker.evaluate((room) => (globalThis as any).inside.saved().anew?.[room] ?? null, ROOM);
/// The numbers shown, with each message's text.
const numbers = ({ worker }: Tab): Promise<[number, string][]> =>
  worker.evaluate((room) => ((globalThis as any).inside.sessionOf(room).screen.messages[1] ?? []).map((m: any) => [m.id, m.text]), ROOM);
/// Closes the tab, once all it was told is on the disk, and opens another.
async function again(context: BrowserContext, app: Tab): Promise<Tab> {
  await keeps(app);
  await save(app);
  await app.page.close();
  return tab(context);
}

test("after a failover what is here stays, and none of it is taken for a message the new server gives its number", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, {
    space: "7",
    events: [...BEFORE, message(5, "👍", { text: "", reaction: { target: 3, emoji: "👍", custom: null, remove: false }, targetRef: "r3" })],
  });
  await keeps(app);
  await says(app, HOME, { space: "7", anew: [1] });
  await says(app, HOME, { space: "7", events: [message(3, "new three", { ref: "n3", hash: "k3" })] });
  await expect.poll(() => numbers(app)).toEqual([[1, "one"], [2, "two"], [3, "new three"], [3.5, "three"], [4, "four"], [5, ""]]);
  // By its number the disk still has only the old one.
  expect(await keeps(app)).toEqual(["", "four", "one", "three", "two"]);
  const refused = (request: Record<string, unknown>) => ask(app, { channel: 1, ...request }).then(() => null, (e: Error) => e.message);
  for (const target of [3.5, 4]) {
    expect(await refused({ op: "react", target, targetRef: "r4", emoji: "👍", remove: false })).toContain("Another server took over");
    expect(await refused({ op: "deleteMessage", id: target })).toContain("Another server took over");
  }
  expect(await refused({ op: "react", target: 3, targetRef: "n3", emoji: "👍", remove: false })).toBeNull();
  await says(app, HOME, { space: "7", through: [1, 2] });
  await expect.poll(() => numbers(app)).toEqual([[1, "one"], [2, "two"], [3, "new three"]]);
  await expect.poll(() => settled(app)).toEqual([1]);
  expect(await keeps(app)).toEqual(["new three", "one", "two"]);
  expect(await unsettled(app)).toBeNull();
});

test("answers count for who started the thread, also where another message has its number since a failover", async ({ context }) => {
  await device(context, false, {
    conversations: [{ conversation: ROOM, host: HOME, space: "7", kind: "direct", name: "Bea", root: "root 7", addedAt: 1 }],
    read: { [ROOM]: { since: 0, channels: { 1: 4 } } },
  });
  const app = await tab(context);
  await says(app, HOME, { space: "7", events: [message(3, "three", { sender: "me" }), message(4, "four")] });
  await says(app, HOME, { space: "7", anew: [1] });
  await says(app, HOME, { space: "7", events: [message(3, "new three", { ref: "n3", hash: "k3" }), message(6, "an answer", { thread: { id: 3, hash: "h3" } })] });
  await expect.poll(() => numbers(app)).toEqual([[3, "new three"], [3.5, "three"], [4, "four"], [6, "an answer"]]);
  const seen = () => app.worker.evaluate((room) => {
    const its = (globalThis as any).inside.homeScreen().conversations.find((c: any) => c.key === room);
    return [its.count, its.mentions];
  }, ROOM);
  await expect.poll(seen).toEqual([2, 1]);
});

test("where nobody can tell how far the copy of a failover went, nothing goes, and it is settled for good", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context);
  for (const heard of [true, false]) {
    let app = await tab(context);
    const at = heard ? 0 : 100;
    await says(app, HOME, { space: "7", events: [1, 2, 3, 4].map((id) => message(at + id, `old ${at + id}`)) });
    await keeps(app);
    await says(app, HOME, { space: "7", anew: [1] });
    await says(app, HOME, { space: "7", events: [message(at + 3, `new ${at + 3}`, { ref: `n${at + 3}` }), message(at + 5, `old ${at + 4}`, { ref: `r${at + 4}` })] });
    const right: [number, string][] = [[1, "old 1"], [2, "old 2"], [3, "new 3"], [3.5, "old 3"], [5, "old 4"]];
    const all = heard ? right : [...right, ...right.map(([id, text]): [number, string] => [id + 100, text.replace(/\d+/, (n) => String(Number(n) + 100))])];
    await expect.poll(() => numbers(app)).toEqual(all);
    // Or the app closed before it heard, and its engine knows of nothing any more.
    if (heard) await says(app, HOME, { space: "7", through: [1, null] });
    else {
      await app.worker.evaluate((room) => void ((globalThis as any).inside.sessionOf(room).session.unsettled = {}), ROOM);
      // Saved only after it says that something changed.
      await says(app, HOME, { space: "7", events: [] });
    }
    if (heard) await expect.poll(() => unsettled(app)).toBeNull();
    app = await again(context, app);
    await expect.poll(() => numbers(app)).toEqual(all);
    await expect.poll(() => unsettled(app)).toBeNull();
    await expect.poll(() => onDisk(app)).toEqual(all);
    await app.page.close();
  }
});

test("a message the new server gives by another number shows once, with what names it", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "7", events: BEFORE });
  await keeps(app);
  await says(app, HOME, { space: "7", anew: [1] });
  await says(app, HOME, { space: "7", events: [message(3, "new three", { ref: "n3" }), message(4, "three", { ref: "r3" })] });
  await expect.poll(() => numbers(app)).toEqual([[1, "one"], [2, "two"], [3, "new three"], [4, "three"], [4.5, "four"]]);
  await says(app, HOME, { space: "7", through: [1, 2] });
  await expect.poll(() => settled(app)).toEqual([1]);
  expect(await numbers(app)).toEqual([[1, "one"], [2, "two"], [3, "new three"], [4, "three"]]);
  expect(await keeps(app)).toEqual(["new three", "one", "three", "two"]);
});

test("two failovers one after the other, with the app closed before each is settled, mix nothing up", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context);
  let app = await tab(context);
  await says(app, HOME, { space: "7", events: BEFORE });
  await says(app, HOME, { space: "7", anew: [1] });
  await says(app, HOME, { space: "7", events: [message(3, "of the second", { ref: "s3" })] });
  app = await again(context, app);
  await expect.poll(async () => (await shows(app)).sort()).toEqual(["four", "of the second", "one", "three", "two"]);
  expect((await unsettled(app)).eras).toHaveLength(1);
  await says(app, HOME, { space: "7", anew: [1] });
  await says(app, HOME, { space: "7", events: [message(3, "of the third", { ref: "t3" })] });
  await expect.poll(async () => (await numbers(app)).find(([id]) => id === 3)).toEqual([3, "of the third"]);
  app = await again(context, app);
  await expect.poll(async () => (await numbers(app)).find(([id]) => id === 3)).toEqual([3, "of the third"]);
  await expect.poll(async () => (await shows(app)).sort()).toEqual(["four", "of the second", "of the third", "one", "three", "two"]);
  expect((await unsettled(app)).eras).toHaveLength(2);
  await says(app, HOME, { space: "7", through: [1, 2] });
  await expect.poll(() => numbers(app)).toEqual([[1, "one"], [2, "two"], [3, "of the third"]]);
  app = await again(context, app);
  await expect.poll(() => numbers(app)).toEqual([[1, "one"], [2, "two"], [3, "of the third"]]);
  expect(await unsettled(app)).toBeNull();
});

test("a failover is settled at the next start where the app closed once it was known how far the copy went", async ({ context }) => {
  await device(context);
  const before = await tab(context);
  await says(before, HOME, { space: "7", events: BEFORE });
  await says(before, HOME, { space: "7", anew: [1] });
  await says(before, HOME, { space: "7", events: [message(3, "new three", { ref: "n3" })] });
  await keeps(before);
  // Nothing can be moved any more.
  await before.worker.evaluate(() => {
    (globalThis as any).inside.kept().settle = () => new Promise(() => {});
  });
  await says(before, HOME, { space: "7", through: [1, 2] });
  await save(before);
  await before.page.close();
  const next = await tab(context);
  await says(next, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  await expect.poll(() => settled(next)).toEqual([1]);
  expect(await numbers(next)).toEqual([[1, "one"], [2, "two"], [3, "new three"]]);
});

test("the read mark waits for a failover to be settled, is lowered once, and what is read again doesn't ring", async ({ context }) => {
  await device(context, false, {
    notify: { on: true, text: true, levels: {}, push: null, tokens: {} },
    conversations: [{ conversation: ROOM, host: HOME, space: "7", kind: "direct", name: "Bea", root: "root 7", addedAt: 1 }],
    read: { [ROOM]: { since: 0, channels: { 1: 4 } } },
  });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const { postMessage: tell } = globalThis;
    globalThis.postMessage = ((m: any, ...more: []) => (m?.type === "notify" && ((globalThis as any).notified ??= []).push(m.body), tell(m, ...more))) as typeof tell;
  });
  await says(app, HOME, { space: "7", events: BEFORE });
  await says(app, HOME, { space: "7", anew: [1] });
  const now = ago(0);
  const fresh = [message(3, "read again", { ref: "n3", history: true, serverTime: now }), message(4, "just now", { ref: "n4", serverTime: now })];
  await says(app, HOME, { space: "7", events: fresh });
  await expect.poll(() => app.worker.evaluate(() => (globalThis as any).notified ?? [])).toEqual(["just now"]);
  const mark = () => app.worker.evaluate((room) => (globalThis as any).inside.saved().read[room].channels[1], ROOM);
  const count = () => app.worker.evaluate((room) => (globalThis as any).inside.homeScreen().conversations.find((c: any) => c.key === room)?.count, ROOM);
  expect(await mark()).toBe(4);
  // What was read before stays read, though another has its number now.
  await app.page.waitForTimeout(300);
  await expect.poll(count).toBe(2);
  await says(app, HOME, { space: "7", through: [1, 2] });
  await expect.poll(() => settled(app)).toEqual([1]);
  expect(await mark()).toBe(2);
  await expect.poll(count).toBe(2);
  // Said again, it lowers nothing.
  await app.worker.evaluate((room) => void ((globalThis as any).inside.saved().read[room].channels[1] = 4), ROOM);
  await says(app, HOME, { space: "7", events: [{ type: "copiedThrough", channel: 1, id: 2, refused: false }] });
  await app.page.waitForTimeout(300);
  expect(await mark()).toBe(4);
});

test("a deletion by number waits for a failover to be settled, and what was deleted here before stays so", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "7", events: BEFORE });
  await ask(app, { op: "deleteMessage", channel: 1, id: 2, hide: true });
  await says(app, HOME, { space: "7", anew: [1] });
  await says(app, HOME, { space: "7", events: [{ type: "deleted", channel: 1, id: 1 }, { type: "deleted", channel: 1, id: 4 }] });
  await app.page.waitForTimeout(300);
  expect((await shows(app)).filter(Boolean)).toEqual(["one", "three", "four"]);
  await says(app, HOME, { space: "7", events: [message(2, "two"), message(3, "new three", { ref: "n3" })] });
  await expect.poll(async () => (await shows(app)).filter(Boolean)).toEqual(["one", "new three", "three", "four"]);
  await says(app, HOME, { space: "7", through: [1, 2] });
  await expect.poll(async () => (await shows(app)).filter(Boolean)).toEqual(["new three"]);
  await expect.poll(async () => (await keeps(app)).filter(Boolean)).toEqual(["new three"]);
});

test("a deleted thread's replies go before a failover is settled too, also those that are only on this device's disk", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "7", events: [...BEFORE, message(5, "an old reply", { thread: { id: 1, hash: "h1" } })] });
  await keeps(app);
  await says(app, HOME, { space: "7", anew: [1] });
  const within = (id: number, text: string) => message(id, text, { ref: `n${id}`, thread: { id: 6, hash: "k6" } });
  await says(app, HOME, { space: "7", events: [message(6, "new root", { ref: "n6", hash: "k6" }), within(7, "new reply"), message(8, "the last", { ref: "n8" })] });
  await expect.poll(async () => (await numbers(app)).at(-1)).toEqual([8, "the last"]);
  await app.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await shownOnly(app, 8);
  await says(app, HOME, { space: "7", events: [{ type: "deleted", channel: 1, id: 6 }] });
  await says(app, HOME, { space: "7", through: [1, 5] });
  await expect.poll(() => settled(app)).toEqual([1]);
  await expect.poll(() => keeps(app)).toEqual(["an old reply", "four", "one", "the last", "three", "two"]);
});

test("what a webhook that is gone posted is nobody's own words, in a notification, in search and after a start", async ({ context }) => {
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } }, notify: { on: true, text: true, levels: { [HUB]: "all" }, push: null, tokens: {} } });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const { postMessage: tell } = globalThis;
    globalThis.postMessage = ((m: any, ...more: []) => (m?.type === "notify" && ((globalThis as any).notified ??= []).push([m.title, m.body]), tell(m, ...more))) as typeof tell;
  });
  const members = [{ id: "bea", identity: "", name: "Bea", nickname: "", roles: [] }];
  const community = { name: "Quilting", members, channels: [{ id: 1, kind: "text", name: "general", topic: "", canView: true, voice: [] }], webhooks: [{ id: 7, channel: 1, name: "Weather" }] };
  await says(app, HUB, { space: "", community, events: [{ type: "signedIn", member: true }] });
  const now = ago(0);
  const posts = [message(1, "word own", { serverTime: now }), message(2, "word hook", { serverTime: now, webhook: 7 }), message(3, "word left", { serverTime: now, webhook: 8 }), message(4, "word gone", { serverTime: now, webhook: null, webhookGone: true })];
  await says(app, HUB, { space: "", events: posts });
  const removed = "A webhook that was removed";
  const by = (name: string) => `${name} in #general (Quilting)`;
  await expect
    .poll(() => app.worker.evaluate(() => (globalThis as any).notified ?? []))
    .toEqual([[by("Bea"), "word own"], [by("Weather"), "word hook"], [by(removed), "word left"], [by(removed), "word gone"]]);
  const relayed = async (at: Tab) => {
    const { hits } = (await ask(at, { op: "search", query: "word", everywhere: true, limit: 10 })) as { hits: { id: number; relayed: string | null }[] };
    return hits.map((h) => [h.id, h.relayed]).sort(([a], [b]) => (a as number) - (b as number));
  };
  const all = [[1, null], [2, "Weather"], [3, removed], [4, removed]];
  await expect.poll(() => relayed(app)).toEqual(all);
  await save(app);
  await app.page.close();
  const next = await tab(context);
  await says(next, HUB, { space: "", community });
  await expect.poll(() => relayed(next)).toEqual(all);
  const kept = await next.worker.evaluate((hub) => (globalThis as any).inside.conns.get(hub).screen.messages[1].map((m: any) => [m.id, m.webhook ?? null, !!m.webhookGone]), HUB);
  expect(kept).toEqual([[1, null, false], [2, 7, false], [3, 8, false], [4, null, true]]);
});

test("what a takeover left open stays open once the person says so, also in a community that isn't shown", async ({ context }) => {
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  await says(app, HUB, { space: "", left: ["one", "two"] });
  const open = (at = app) => at.worker.evaluate((hub) => (globalThis as any).inside.conns.get(hub).screen.view?.leftOpen?.map((l: any) => l.id), HUB);
  await expect.poll(() => open()).toEqual(["one", "two"]);
  expect(await ask(app, { op: "letBe", host: HUB, id: "one" })).toBeNull();
  await expect.poll(() => open()).toEqual(["two"]);
  // One gone meanwhile, or whose community is, is no error.
  expect(await ask(app, { op: "letBe", host: HUB, id: "one" })).toBeNull();
  expect(await ask(app, { op: "letBe", host: "gone.example", id: "two" })).toBeNull();
  expect(await open()).toEqual(["two"]);
  await app.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await app.page.close();
  const next = await tab(context);
  await expect.poll(() => open(next)).toEqual(["two"]);
});

test("what somebody had no right to take away is taken away from here, or it is said that it can't be", async ({ context }) => {
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  await says(app, HUB, { space: "", left: ["one", "refused"], events: [{ type: "signedIn", member: true }] });
  const at = () =>
    app.worker.evaluate((hub) => (({ view, notice }) => ({ open: view?.leftOpen?.map((l: any) => l.id), notice }))((globalThis as any).inside.conns.get(hub).screen), HUB);
  await expect.poll(at).toEqual({ open: ["one", "refused"], notice: null });
  const take = (id: string, host = HUB) => ask(app, { op: "takeAgain", host, id });
  expect(await take("refused")).toBe(false);
  expect(await at()).toEqual({ open: ["one", "refused"], notice: "You may not do that here." });
  expect(await take("one")).toBe(true);
  expect(await at()).toEqual({ open: ["refused"], notice: null });
  // One gone meanwhile, or whose community is.
  expect(await take("one")).toBe(false);
  expect(await take("refused", "gone.example")).toBe(false);
});

test("what is given back again stands until the log has it, whoever did it, and nothing is said of what only an invite brings", async ({ context }) => {
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  await says(app, HUB, { space: "", left: ["asked", "invite"], events: [{ type: "signedIn", member: true }] });
  const at = () =>
    app.worker.evaluate((hub) => (({ view, notice }) => ({ open: view?.leftOpen?.map((l: any) => l.id), notice }))((globalThis as any).inside.conns.get(hub).screen), HUB);
  await expect.poll(at).toEqual({ open: ["asked", "invite"], notice: null });
  const give = (id: string) => ask(app, { op: "takeAgain", host: HUB, id });
  expect(await give("asked")).toBe(true);
  expect(await at()).toEqual({ open: ["asked", "invite"], notice: null });
  // The community refuses it: that is said, and it can be tried again.
  await says(app, HUB, { space: "", events: [{ type: "failed", message: "You may not do that here." }] });
  await expect.poll(at).toEqual({ open: ["asked", "invite"], notice: "You may not do that here." });
  expect(await give("asked")).toBe(true);
  expect(await at()).toEqual({ open: ["asked", "invite"], notice: null });
  await says(app, HUB, { space: "", left: ["invite"] });
  await expect.poll(at).toEqual({ open: ["invite"], notice: null });
  expect(await give("invite")).toBe(false);
  expect(await at()).toEqual({ open: ["invite"], notice: null });
  expect(await ask(app, { op: "letBe", host: HUB, id: "invite" })).toBeNull();
  await expect.poll(at).toEqual({ open: [], notice: null });
});

test("the person goes on with the state of a server that went back, in a community and in a conversation", async ({ context }) => {
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  const missing = [{ text: "Ada removed Cara", at: 1, isIn: true, again: "here", who: [] }];
  const wentOn = { id: "a1", missing, others: 0, also: [], looking: false, readable: true };
  const at = (where: string) => app.worker.evaluate((where) => (globalThis as any).inside.sessionOf(where)?.screen.view?.wentOn ?? null, where);
  await says(app, HUB, { space: "", wentOn });
  await says(app, HOME, { space: ROOM.split("/")[1], wentOn });
  for (const where of [HUB, ROOM]) {
    await expect.poll(() => at(where)).toEqual(wentOn);
    // What was shown says something else by now.
    expect(await ask(app, { op: "goOn", where, id: "a0" })).toBe(false);
    expect(await at(where)).toEqual(wentOn);
    expect(await ask(app, { op: "goOn", where, id: "a1" })).toBe(true);
    await expect.poll(() => at(where)).toBeNull();
    // Pressed twice, or gone meanwhile.
    expect(await ask(app, { op: "goOn", where, id: "a1" })).toBe(false);
  }
  expect(await ask(app, { op: "goOn", where: "gone.example", id: "a1" })).toBe(false);
});

test("whoever joins a community again keeps the keys of its older messages, unless another is there now or it is refused", async ({ context }) => {
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf("7"), intent: null, inviteLink: null } } });
  const app = await tab(context);
  const joined = (root: string) =>
    app.worker.evaluate(
      async ([hub, root]) => {
        const { inside } = globalThis as any;
        const c = inside.conns.get(hub);
        const kept = inside.saved().servers[hub];
        inside.rejoin(c, kept, JSON.stringify({ join: { inviteCode: "x" }, root })).catch(() => {});
        const during = [kept.inherit ?? null, kept.inheritNames ?? null];
        inside.fail(c, "Refused.");
        return { during, after: ["inherit" in kept, "inheritNames" in kept, "before" in kept] };
      },
      [HUB, root] as const,
    );
  expect(await joined("another root")).toEqual({ during: [null, null], after: [false, false, false] });
  expect(await joined("root 7")).toEqual({ during: ['{"of":"7"}', '["7"]'], after: [false, false, false] });
});

test("when a text sent again was first written is kept with it", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const events = [message(1, "before"), { ...message(2, "again"), firstSentAt: 1 }, { ...message(3, "after"), firstSentAt: null }];
  await says(app, HOME, { space: "7", events });
  const at = ({ worker }: Tab) =>
    worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).screen.messages[1]?.map((m: any) => [m.text, m.firstSentAt ?? null]), ROOM);
  const all = [["before", null], ["again", 1], ["after", null]];
  await expect.poll(() => at(app)).toEqual(all);
  await app.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await app.page.close();
  const next = await tab(context);
  await expect.poll(() => at(next)).toEqual(all);
});

test("three changes lost at once all stay until each was read", async ({ context }) => {
  await device(context);
  const all = ["Your pins were lost.", "Your deletion was lost.", "Your timer was lost."];
  const lost = ({ worker }: Tab) => worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).screen.changesLost, ROOM);
  let app = await tab(context);
  await says(app, HOME, { space: "7", events: all.map((text) => ({ type: "changeLost", message: text })) });
  for (const left of [all, all.slice(1), all.slice(2), []]) {
    expect(await lost(app)).toEqual(left);
    await app.worker.evaluate(() => (globalThis as any).inside.saver.settled());
    await app.page.close();
    app = await tab(context);
    expect(await lost(app)).toEqual(left);
    if (left.length) await ask(app, { op: "changeLostRead", key: ROOM, text: left[0] });
  }
});

test("what is found after a failover is shown by the number it has here, and once", async ({ context }) => {
  await device(context, false, { conversations: [{ conversation: ROOM, host: HOME, space: "7", kind: "direct", name: "Bea", root: "root 7", addedAt: 1 }] });
  const app = await tab(context);
  await says(app, HOME, { space: "7", community: { channels: [{ id: 1, kind: "text", name: "", topic: "", canView: true, voice: [] }] } });
  await says(app, HOME, { space: "7", events: [message(1, "word one"), message(2, "word two"), message(3, "word three")] });
  await says(app, HOME, { space: "7", anew: [1] });
  await says(app, HOME, { space: "7", events: [message(2, "word new", { ref: "n2" }), message(3, "word two", { ref: "r2" })] });
  const finds = async () => {
    const { hits } = (await ask(app, { op: "search", query: "word", everywhere: false, limit: 10 })) as { hits: { id: number; text: string }[] };
    return hits.map((h) => [h.id, h.text]).sort(([a], [b]) => (a as number) - (b as number));
  };
  const all = [[1, "word one"], [2, "word new"], [3, "word two"], [3.5, "word three"]];
  await expect.poll(finds).toEqual(all);
  await keeps(app);
  await expect.poll(finds).toEqual(all);
  // One the log names by the new server's number is no other here.
  await app.worker.evaluate(() => void ((globalThis as any).deletedByLog = [[1, 3]]));
  await expect.poll(finds).toEqual(all);
  await app.worker.evaluate(() => void ((globalThis as any).deletedByLog = []));
  await says(app, HOME, { space: "7", through: [1, 1] });
  await expect.poll(finds).toEqual(all.slice(0, 3));
});

test("a picture of a message whose number another took is still read from this device", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const file = { blob: "bold", readSecret: "s", key: "k", name: "p.png", type: "image/png", size: 3, paddedSize: 3 };
  await says(app, HOME, { space: "7", events: [message(1, "one"), message(2, "a picture", { attachments: [file] })] });
  await keeps(app);
  await app.worker.evaluate((where) => (globalThis as any).inside.kept().keepFile({ where, root: "root 7" }, 1, 2, 0, "bold", new Uint8Array([1, 2, 3])), ROOM);
  await says(app, HOME, { space: "7", anew: [1] });
  await says(app, HOME, { space: "7", events: [message(2, "new two", { ref: "n2" })] });
  await expect.poll(() => numbers(app)).toEqual([[1, "one"], [2, "new two"], [2.5, "a picture"]]);
  const asked = await app.worker.evaluate(async (where) => {
    const { inside } = globalThis as any;
    const read: (number[] | null)[] = [];
    const file = inside.kept().file;
    inside.kept().file = async function (...of: unknown[]) {
      const its = await file.apply(this, of);
      read.push(its && [...its]);
      return its;
    };
    void inside.fetchFile(where, 1, 2.5, 0).catch(() => {});
    for (let i = 0; i < 100 && read.length < 2; i++) await new Promise((r) => setTimeout(r, 20));
    return read.filter(Boolean);
  }, ROOM);
  expect(asked).toEqual([[1, 2, 3]]);
});

// -- After its server was put back ---------------------------------------------------

/// Past the numbers a restored server skips.
const LATER = 2 ** 26;
const READ = {
  notify: { on: true, text: true, levels: {}, push: null, tokens: {} },
  conversations: [{ conversation: ROOM, host: HOME, space: "7", kind: "direct", name: "Bea", root: "root 7", addedAt: 1 }],
};
const TEXTS = { space: "7", community: { channels: [{ id: 1, kind: "text", name: "", topic: "", canView: true, voice: [] }] } };
const hears = ({ worker }: Tab) =>
  worker.evaluate(() => {
    const { postMessage: tell } = globalThis;
    (globalThis as any).notified = [];
    globalThis.postMessage = ((m: any, ...more: []) => (m?.type === "notify" && (globalThis as any).notified.push(m.body), tell(m, ...more))) as typeof tell;
  });
const notified = ({ worker }: Tab): Promise<string[]> => worker.evaluate(() => (globalThis as any).notified);
const unread = ({ worker }: Tab): Promise<number> =>
  worker.evaluate((room) => (globalThis as any).inside.homeScreen().conversations.find((c: any) => c.key === room)?.count ?? 0, ROOM);
const listed = ({ worker }: Tab): Promise<ChatMessage[]> => worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).screen.messages[1] ?? [], ROOM);
/// What is kept of `ROOM`, by number.
const onDisk = ({ worker }: Tab): Promise<[number, string][]> =>
  worker.evaluate(async (where) => {
    const history = (globalThis as any).inside.kept();
    await history.count({ where, root: "" }, 1, 0);
    const { messages } = await history.newest({ where, root: "root 7" }, 500);
    return messages.map((m: any) => [m.id, m.text]);
  }, ROOM);
const finds = async (app: Tab, query: string) => {
  const { hits } = (await ask(app, { op: "search", query, everywhere: false, limit: 10 })) as { hits: { id: number }[] };
  return hits.map((h) => h.id).sort((a, b) => a - b);
};

test("a message sent again after its server was put back stays once, by its new number, with all that names it", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context, false, { ...READ, read: { [ROOM]: { since: 0, channels: { 1: 9 } } } });
  let app = await tab(context);
  await hears(app);
  await says(app, HOME, TEXTS);
  await says(app, HOME, {
    space: "7",
    events: [
      message(1, "one"),
      message(3, "word three", { sender: "bea" }),
      message(5, "", { sender: "cy", reaction: { target: 3, emoji: "👍", custom: null, remove: false }, targetRef: "r3" }),
      message(6, "word three, changed", { edit: { target: 3 }, targetRef: "r3" }),
      message(7, "an answer", { sender: "cy", replyTo: 3, targetRef: "r3" }),
      message(8, "in its thread", { sender: "cy", thread: { id: 3, hash: "h3" } }),
      message(9, "last"),
    ],
  });
  await expect.poll(() => onDisk(app)).toHaveLength(7);
  const now = ago(0);
  await says(app, HOME, { space: "7", events: [message(LATER + 1, "word three", { ref: "r3", hash: "k3", serverTime: now })] });
  const right = async () => {
    const list = await listed(app);
    expect(list.map((m) => m.id)).toEqual([1, 5, 6, 7, 8, 9, LATER + 1]);
    const shown = fold(list, "me", true).find((s) => s.message.id === LATER + 1)!;
    expect([shown.text, shown.edited, shown.reactions.map((r) => [r.emoji, r.who])]).toEqual(["word three, changed", true, [["👍", ["cy"]]]]);
    expect(fold(list, "me", true).find((s) => s.message.id === 7)!.replied).toMatchObject({ message: { id: LATER + 1 } });
    expect(repliesOf(shown.message, list).map((m) => m.text)).toEqual(["in its thread"]);
    expect(pinned({ id: 3, hash: "h3" }, list)).toMatchObject({ id: LATER + 1 });
    expect(await unread(app)).toBe(0);
  };
  await expect.poll(async () => (await listed(app)).at(-1)?.id).toBe(LATER + 1);
  await right();
  // What was sent before, and comes only now, names it by its old number.
  await says(app, HOME, { space: "7", events: [message(LATER + 2, "", { sender: "dan", reaction: { target: 3, emoji: "👍", custom: null, remove: false }, targetRef: "r3" })] });
  const liked = async () => fold(await listed(app), "me", true).find((s) => s.message.id === LATER + 1)?.reactions[0]?.who;
  await expect.poll(liked).toEqual(["cy", "dan"]);
  const kept = [[1, "one"], [5, ""], [6, "word three, changed"], [7, "an answer"], [8, "in its thread"], [9, "last"], [LATER + 1, "word three"], [LATER + 2, ""]];
  await expect.poll(() => onDisk(app)).toEqual(kept);
  await expect.poll(() => finds(app, "changed")).toEqual([LATER + 1]);
  expect(await notified(app)).toEqual([]);
  app = await again(context, app);
  await expect.poll(async () => (await listed(app)).length).toBe(8);
  expect(await liked()).toEqual(["cy", "dan"]);
  expect(await unread(app)).toBe(0);
  expect(await onDisk(app)).toEqual(kept);
  // Someone's next one is new.
  await hears(app);
  await says(app, HOME, { space: "7", events: [message(LATER + 3, "word three", { ref: "another", serverTime: now })] });
  await expect.poll(() => notified(app)).toEqual(["word three"]);
  expect(await unread(app)).toBe(1);
});

test("of a message sent again the newer number stays also where the older is heard of last", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await says(app, HOME, { space: "7", events: [message(1, "one"), message(LATER + 1, "three", { ref: "r3", hash: "k3" })] });
  await says(app, HOME, { space: "7", events: [message(3, "three", { history: true }), message(4, "", { reaction: { target: 3, emoji: "👍", custom: null, remove: false }, targetRef: "r3", history: true })] });
  await expect.poll(() => numbers(app)).toEqual([[1, "one"], [4, ""], [LATER + 1, "three"]]);
  expect(fold(await listed(app), "me", true).at(-1)!.reactions).toHaveLength(1);
  await expect.poll(() => onDisk(app)).toEqual([[1, "one"], [4, ""], [LATER + 1, "three"]]);
});

test("a message sent again that is only on the disk any more is known, and is no new one", async ({ context }) => {
  test.setTimeout(60_000);
  await device(context, false, { ...READ, read: { [ROOM]: { since: 0, channels: { 1: 90 } } } });
  let app = await tab(context);
  await says(app, HOME, { space: "7", events: [message(3, "three"), ...Array.from({ length: 80 }, (_, i) => message(i + 10, `later ${i}`))] });
  await keeps(app);
  app = await again(context, app);
  await expect.poll(async () => (await listed(app)).length).toBeGreaterThan(10);
  expect((await listed(app)).some((m) => m.id === 3)).toBe(false);
  await hears(app);
  const now = ago(0);
  await says(app, HOME, { space: "7", events: [message(LATER + 1, "three", { ref: "r3", serverTime: now }), message(LATER + 2, "new", { serverTime: now })] });
  await expect.poll(() => notified(app)).toEqual(["new"]);
  await expect.poll(() => unread(app)).toBe(1);
  await expect.poll(async () => (await onDisk(app)).filter(([, text]) => text === "three")).toEqual([[LATER + 1, "three"]]);
});

test("nothing takes the place of a message but the same one: not what only looks like it, nor another under its ref", async ({ context }) => {
  await device(context, false, { ...READ, read: { [ROOM]: { since: 0, channels: { 1: 9 } } } });
  const app = await tab(context);
  await hears(app);
  const file = (blob: string) => ({ blob, name: "plan.pdf", type: "application/pdf", size: 9, readSecret: "s", key: "k" });
  await says(app, HOME, { space: "7", events: [message(1, "yes"), message(2, "I owe you 100"), message(3, "", { attachments: [file("a")] }), message(4, "with a file", { attachments: [file("b")] })] });
  await expect.poll(() => numbers(app)).toHaveLength(4);
  const now = ago(0);
  await says(app, HOME, {
    space: "7",
    events: [
      message(LATER + 1, "yes", { ref: "other", serverTime: now }),
      message(LATER + 2, "I owe you 1", { ref: "r2", serverTime: now }),
      message(LATER + 3, "", { ref: "r3", attachments: [file("c")], serverTime: now }),
      message(LATER + 4, "with a file", { ref: "r4", serverTime: now }),
      message(LATER + 5, "yes", { ref: "r1", sender: "cy", serverTime: now }),
    ],
  });
  const all = [1, 2, 3, 4, LATER + 1, LATER + 2, LATER + 3, LATER + 4, LATER + 5];
  await expect.poll(async () => (await numbers(app)).map(([id]) => id)).toEqual(all);
  await expect.poll(() => unread(app)).toBe(5);
  await app.page.waitForTimeout(1_500);
  expect((await onDisk(app)).map(([id]) => id)).toEqual(all);
});

test("a picture kept of a message goes along as the message comes again", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  const attachments = [{ blob: "bold", readSecret: "s", key: "k", name: "p.png", type: "image/png", size: 3, paddedSize: 3 }];
  await says(app, HOME, { space: "7", events: [message(1, "one"), message(2, "a picture", { attachments })] });
  await keeps(app);
  const has = (id: number) =>
    app.worker.evaluate(async ([where, id]) => [...((await (globalThis as any).inside.kept().file({ where, root: "root 7" }, 1, id, 0, "bold")) ?? [])], [ROOM, id] as const);
  await app.worker.evaluate((where) => (globalThis as any).inside.kept().keepFile({ where, root: "root 7" }, 1, 2, 0, "bold", new Uint8Array([1, 2, 3])), ROOM);
  expect(await has(2)).toEqual([1, 2, 3]);
  await says(app, HOME, { space: "7", events: [message(LATER + 2, "a picture", { ref: "r2", attachments })] });
  await expect.poll(() => onDisk(app)).toEqual([[1, "one"], [LATER + 2, "a picture"]]);
  expect(await has(LATER + 2)).toEqual([1, 2, 3]);
  expect(await has(2)).toEqual([]);
});

test("the person is told in which communities somebody else may be using their key, and where a change of keys can't end it", async ({ context }) => {
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    const { postMessage: tell } = g;
    g.postMessage = (m: any, ...more: []) => {
      if (m?.type === "screen" && m.change?.set && "keyTakenIn" in m.change.set) g.taken = m.change.set.keyTakenIn;
      tell(m, ...more);
    };
  });
  const give = (keyTaken: boolean) => says(app, HUB, { space: "", community: { name: "Quilting", keyTaken }, events: [{ type: "signedIn", member: true }] });
  const taken = () => app.worker.evaluate(() => (globalThis as any).taken);
  await give(true);
  await expect.poll(taken).toEqual([{ name: "Quilting", stays: false }]);
  await app.worker.evaluate((hub) => {
    const saved = (globalThis as any).inside.saved();
    const entry = saved.list.find((e: any) => e.server === hub);
    if (entry) entry.root = "r";
    else saved.list.push({ server: hub, root: "r", addedAt: 1 });
    saved.members = [{ root: "r", seed: "", recovery: "", sealedRecovery: "", sealedTo: "another", addedAt: 1 }];
  }, HUB);
  await give(true);
  await expect.poll(taken).toEqual([{ name: "Quilting", stays: true }]);
  await give(false);
  await expect.poll(taken).toEqual([]);
});

test("somebody is doubted aloud once their home has answered, or gave no answer for 15 seconds, and not before", async ({ context }) => {
  const hex = (n: number) => n.toString(16).padStart(2, "0").repeat(32);
  const key = (n: number) => Buffer.from(hex(n), "hex").toString("base64url");
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  await app.worker.evaluate(([slow, never]) => {
    const g = globalThis as any;
    const none = () => new Response(null, { status: 404 });
    // Of one the home answers when it is let, of the other it never does.
    g.fetch = (url: unknown) => new Promise((resolve) => {
      if (String(url).endsWith(`/rotation/${never}`)) return;
      if (String(url).endsWith(`/rotation/${slow}`)) g.answers = () => resolve(none());
      else resolve(none());
    });
    g.compares = (held: any, _seen: any, _statements: string[], no: string[]) => (no.includes(held.key) ? { is: "differs" } : { is: "unsettled", keys: [held.key] });
  }, [key(1), key(4)] as const);
  const names = (n: number) => ({ key: key(n), recovery: key(9), address: "ada@here.example" });
  const person = (id: string, held: number, seen: number, fresh = true) => ({
    ...{ id, identity: id, memberKey: true, name: "Ada", nickname: "", address: `${id}@member.invalid`, roles: [] },
    ...{ keysChanged: "doubted", doubt: { held: names(held), seen: [names(seen)], fresh } },
  });
  const give = (seen: number) =>
    says(app, HUB, { space: "", community: { members: [person("m1", 1, seen), person("m2", 4, seen), person("m3", 4, seen, false)] }, events: [{ type: "signedIn", member: true }] });
  const from = Date.now();
  await give(2);
  const shown = () => app.worker.evaluate((hub) => (globalThis as any).inside.conns.get(hub).screen.view?.community?.members.map((m: any) => m.keysChanged), HUB);
  // A doubt from before this start stands as it did, however long the home takes.
  await expect.poll(shown).toEqual(["checking", "checking", "doubted"]);
  await expect.poll(() => app.worker.evaluate(() => typeof (globalThis as any).answers)).toBe("function");
  await app.worker.evaluate(() => (globalThis as any).answers());
  await expect.poll(shown).toEqual(["doubted", "checking", "doubted"]);
  // Another name under the same key begins no new wait.
  await give(3);
  await expect.poll(shown).toEqual(["doubted", "checking", "doubted"]);
  await expect.poll(shown, { timeout: 20_000 }).toEqual(["doubted", "doubted", "doubted"]);
  expect(Date.now() - from).toBeGreaterThan(14_000);
});

test("of two changes of keys asked about at once the newest counts, whichever answer comes first", async ({ context }) => {
  const hex = (n: number) => n.toString(16).padStart(2, "0").repeat(32);
  const key = (n: number) => Buffer.from(hex(n), "hex").toString("base64url");
  const [ada, second, third] = [1, 2, 3];
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  await app.worker.evaluate(
    ([first, ...later]) => {
      const g = globalThis as any;
      const all = [first, ...later];
      g.held = [];
      // Her home's answer about the first key is asked for twice, once for each of
      // the two, and comes when it is let.
      g.fetch = (url: unknown) => {
        const nothing = () => new Response(null, { status: 404 });
        if (!String(url).endsWith(`/rotation/${first}`)) return Promise.resolve(nothing());
        return new Promise((resolve) => g.held.push(() => resolve(nothing())));
      };
      g.compares = (held: any, seen: any, _statements: string[], none: string[]) => {
        if (held.key === first && !none.includes(first)) return { is: "unsettled", keys: [first] };
        return { is: all.indexOf(seen.key) > all.indexOf(held.key) ? "moved" : "same" };
      };
    },
    [key(ada), key(second), key(third)] as const,
  );
  const names = (n: number) => ({ key: key(n), recovery: key(9), address: "ada@here.example" });
  const person = (id: string) => ({
    ...{ id, identity: hex(ada), memberKey: true, name: "Ada", nickname: "", address: `${id}@member.invalid`, roles: [] },
    ...{ keysChanged: "doubted", doubt: { held: names(ada), seen: [names(second), names(third)], fresh: true } },
  });
  const held = () => app.worker.evaluate(() => (globalThis as any).held.length);
  const shown = () =>
    app.worker.evaluate((hub) => (globalThis as any).inside.conns.get(hub).screen.view?.community?.members.map((m: any) => [m.id, m.identity.slice(0, 2), m.keysChanged ?? null]), HUB);
  for (const [id, order] of [["m1", [0, 1]], ["m2", [1, 0]]] as const) {
    const before = await held();
    await says(app, HUB, { space: "", community: { members: [person(id)] }, events: [{ type: "signedIn", member: true }] });
    await expect.poll(held).toBe(before + 2);
    await app.worker.evaluate((at) => (globalThis as any).held[at](), before + order[0]);
    // The first settles one of them, before the other's answer is there.
    await expect.poll(async () => (await shown())[0][1]).not.toBe("01");
    await app.worker.evaluate((at) => (globalThis as any).held[at](), before + order[1]);
    await expect.poll(shown).toEqual([[id, "03", null]]);
  }
});

test("a member whose name isn't confirmed is blocked by their key here, and as the same person once it is", async ({ context }) => {
  const [m1, ada] = ["01".repeat(32), "02".repeat(32)];
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } } });
  const app = await tab(context);
  await app.worker.evaluate(() => void ((globalThis as any).marks = true));
  const person = (more: object) => ({ id: m1, identity: m1, memberKey: true, name: "Ada", nickname: "", address: "m1@member.invalid", roles: [], keysChanged: "unconfirmed", ...more });
  const comes = (more: object) => says(app, HUB, { space: "", community: { members: [person(more)] }, events: [{ type: "changed" }] });
  const keys = () => app.worker.evaluate(() => (globalThis as any).inside.saved().blocked.filter((e: any) => e.addedAt).flatMap((e: any) => [e.identity, ...(e.also ?? [])]).sort());
  await comes({});
  // Blocked by who they are alone, they aren't found.
  await ask(app, { op: "block", identity: ada, name: "Ada" });
  await comes({});
  expect(await keys()).toEqual([ada]);
  await ask(app, { op: "unblock", identity: ada });
  await ask(app, { op: "block", identity: m1, name: "Ada" });
  await comes({});
  expect(await keys()).toContain(m1);
  await comes({ identity: ada, keysChanged: null });
  await expect.poll(keys).toEqual(expect.arrayContaining([m1, ada]));
});

test("what a member writes who is blocked by their key here isn't counted, notified of or found, while nothing confirms who they are", async ({ context }) => {
  const [m1, m2] = ["01".repeat(32), "02".repeat(32)];
  await device(context, false, { servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } }, read: { [HUB]: { since: ago(60), channels: {} } }, notify: { on: true, text: true, levels: { [HUB]: "all" }, push: null, tokens: {} } });
  const app = await tab(context);
  await app.worker.evaluate(() => {
    const g = globalThis as any;
    const { postMessage: tell } = globalThis;
    [g.marks, g.notified] = [true, []];
    globalThis.postMessage = ((m: any, ...more: []) => (m?.type === "notify" && g.notified.push(m.body), tell(m, ...more))) as typeof tell;
  });
  const person = (id: string, name: string) => ({ id, identity: id, memberKey: true, name, nickname: "", address: `${id.slice(0, 2)}@member.invalid`, roles: [], keysChanged: "unconfirmed" });
  const channels = [{ id: 1, kind: "text", name: "general", topic: "", canView: true, voice: [] }];
  await says(app, HUB, { space: "", community: { name: "Quilting", members: [person(m1, "Ada"), person(m2, "Bea")], channels }, events: [{ type: "signedIn", member: true }] });
  const writes = (first: number, words: string) => {
    const at = { serverTime: ago(0) };
    return says(app, HUB, { space: "", events: [message(first, `word ${words} ada`, { ...at, sender: m1 }), message(first + 1, `word ${words} bea`, { ...at, sender: m2 })] });
  };
  const notified = () => app.worker.evaluate(() => (globalThis as any).notified);
  const found = async () => ((await ask(app, { op: "search", query: "word", everywhere: true, limit: 10 })) as { hits: { id: number }[] }).hits.map((h) => h.id).sort();
  const counted = () => app.worker.evaluate((hub) => (({ badges, conns }) => badges(hub, conns.get(hub)).channels[1]?.count ?? 0)((globalThis as any).inside), HUB);
  await writes(1, "one");
  await expect.poll(notified).toEqual(["word one ada", "word one bea"]);
  await expect.poll(found).toEqual([1, 2]);
  await expect.poll(counted).toBe(2);
  await ask(app, { op: "block", identity: m1, name: "Ada" });
  await writes(3, "two");
  await expect.poll(notified).toEqual(["word one ada", "word one bea", "word two bea"]);
  await expect.poll(found).toEqual([2, 4]);
  await expect.poll(counted).toBe(2);
  // They change their keys: the log says that both are theirs.
  const m3 = "03".repeat(32);
  await says(app, HUB, { space: "", community: { members: [{ ...person(m3, "Ada"), earlier: [m1] }, person(m2, "Bea")] }, events: [{ type: "changed" }] });
  await says(app, HUB, { space: "", events: [message(5, "word three ada", { serverTime: ago(0), sender: m3 }), message(6, "word three bea", { serverTime: ago(0), sender: m2 })] });
  await expect.poll(notified).toEqual(["word one ada", "word one bea", "word two bea", "word three bea"]);
  await expect.poll(found).toEqual([2, 4, 6]);
  await expect.poll(counted).toBe(3);
  await ask(app, { op: "unblock", identity: m3 });
  await expect.poll(found).toEqual([1, 2, 3, 4, 5, 6]);
  await expect.poll(counted).toBe(6);
});

test("where a text under a member's key names somebody else, their home settles whether they changed keys, and only what is signed counts", async ({ context }) => {
  const hex = (n: number) => n.toString(16).padStart(2, "0").repeat(32);
  const key = (n: number) => Buffer.from(hex(n), "hex").toString("base64url");
  const [ada, later, eve, zed, since] = [1, 2, 3, 4, 5];
  await device(context, false, {
    servers: { [HUB]: { snapshot: snapshotOf(""), intent: null, inviteLink: null } },
    verified: [
      { identity: key(ada), addedAt: 1 },
      { identity: key(zed), addedAt: 1 },
    ],
  });
  const app = await tab(context);
  await app.worker.evaluate(
    ([from, to]) => {
      const g = globalThis as any;
      g.marks = true;
      g.asked = [];
      // Ada's home has one statement, which her recovery key signed.
      g.fetch = (url: unknown) => {
        g.asked.push(String(url).split("/.well-known/moose/")[1] ?? String(url));
        return Promise.resolve(String(url).endsWith(`/rotation/${from}`) ? new Response(Uint8Array.from([7])) : new Response(null, { status: 404 }));
      };
      g.compares = (held: any, seen: any, statements: string[], none: string[]) => {
        if (held.key === from && seen.key === to && statements.includes("Bw")) return { is: "moved" };
        return none.includes(held.key) || statements.length > 0 ? { is: "differs" } : { is: "unsettled", keys: [held.key] };
      };
    },
    [key(ada), key(later)] as const,
  );
  const names = (n: number) => ({ key: key(n), recovery: key(9), address: "ada@here.example" });
  const person = (id: string, more: object) => ({ id, identity: id, memberKey: true, name: "Ada", nickname: "", address: `${id}@member.invalid`, roles: [], ...more });
  const members = [
    person("m1", { identity: hex(ada), keysChanged: "doubted", doubt: { held: names(ada), seen: [names(later)], fresh: true } }),
    person("m2", { name: "Cy", keysChanged: "unread" }),
    person("m3", { keysChanged: "doubted", doubt: { held: names(ada), seen: [names(eve), names(later)], fresh: true } }),
  ];
  await says(app, HUB, { space: "", community: { members }, events: [{ type: "signedIn", member: true }] });
  const at = (one: Tab) =>
    one.worker.evaluate((hub) => {
      const { inside } = globalThis as any;
      const { screen } = inside.conns.get(hub);
      return {
        shown: screen.view?.community?.members.map((m: any) => [m.id, m.identity.slice(0, 2), m.keysChanged ?? null, !!m.keysTold]),
        changed: inside.saved().keyNotices.map((n: any) => n.next),
      };
    }, HUB);
  const unread = ["m2", "m2", "unread", false];
  // One of the two is them by keys they changed to: the other is still somebody else.
  const doubted = ["m3", "02", "doubted", false];
  // Whom they verified is another now: that is a change of keys, asked about.
  await expect.poll(() => at(app)).toEqual({ shown: [["m1", "02", null, false], unread, doubted], changed: [key(later)] });
  // Not again and again, however often its view is read.
  const asked = () => app.worker.evaluate(() => (globalThis as any).asked.filter((url: string) => url.includes("rotation/")).length);
  const times = await asked();
  for (let i = 0; i < 3; i++) await says(app, HUB, { space: "", community: {} });
  expect(await asked()).toBe(times);
  await ask(app, { op: "keysShown", member: "m2" });

  // Somebody verified whose key another had changes keys: the doubt stays with the
  // old one, and they are asked about as whoever they verified is.
  const zeds = person("m5", { identity: hex(since), name: "Zed", was: [hex(zed)] });
  await says(app, HUB, { space: "", community: { members: [members[1], zeds] }, events: [{ type: "changed" }] });
  await expect.poll(() => at(app)).toEqual({ shown: [unread, ["m5", "05", null, false]], changed: [key(later), key(since)] });
  expect(await app.worker.evaluate(() => (globalThis as any).inside.saved().verified.map((v: any) => v.identity))).toEqual([key(ada), key(zed)]);

  // In the next run only the card says that somebody's keys changed.
  await app.worker.evaluate(() => (globalThis as any).inside.saver.settled());
  await app.page.close();
  const next = await tab(context);
  await says(next, HUB, { space: "", community: { members: members.slice(1, 2) }, events: [{ type: "signedIn", member: true }] });
  await expect.poll(async () => (await at(next)).shown).toEqual([["m2", "m2", "unread", true]]);
});

/// An account whose home can wake this device, signed in there, and what its
/// engine was told of the wake.
async function woken(context: BrowserContext, more: Record<string, unknown> = {}) {
  const notify = { on: true, text: true, levels: {}, push: { on: true }, tokens: { [HOME]: "A".repeat(54) } };
  await device(context, false, { token: "t", places: [], notify, ...more });
  const app = await tab(context);
  await app.worker.evaluate((home) => {
    const g = globalThis as any;
    g.marks = true;
    g.inside.conns.get(home).session.listed = true;
  }, HOME);
  await says(app, HOME, { space: "", events: [{ type: "signedIn", member: true }] });
  const told = (): Promise<any> => app.worker.evaluate((home) => (globalThis as any).inside.conns.get(home).session.wakes.at(-1), HOME);
  return { app, told };
}

test("a channel's level holds with the app closed", async ({ context }) => {
  const { app, told } = await woken(context, {
    places: [{ place: `${HOME}#2:9`, level: "all", addedAt: 1 }],
    // Written in alone, which the server isn't told.
    inThreads: [`${HOME}#2:10`],
  });
  const followed = [{ channel: 2, thread: 9, follow: true }];
  await expect.poll(told).toMatchObject({ level: "mentions", places: { channels: [], threads: followed } });
  await ask(app, { op: "place", place: `${HOME}#2`, level: "all" });
  await expect
    .poll(told, { timeout: 30_000 })
    .toMatchObject({ level: "mentions", places: { channels: [{ channel: 2, level: "all" }], threads: followed } });
  // Turned off, nothing of it is told, and the server forgets what it had.
  await ask(app, { op: "notify", on: false });
  await expect.poll(told).toEqual({ token: "", level: "none", places: { channels: [], threads: [] } });
});

test("a mute ends and the server is told", async ({ context }) => {
  const { app, told } = await woken(context);
  await expect.poll(told).toMatchObject({ places: { channels: [] } });
  await ask(app, { op: "place", place: `${HOME}#2`, level: "all", until: Date.now() + 15_000 });
  const channels = async () => (await told()).places.channels;
  await expect.poll(channels, { timeout: 30_000 }).toEqual([{ channel: 2, level: "none" }]);
  await expect.poll(channels, { timeout: 30_000 }).toEqual([{ channel: 2, level: "all" }]);
});

