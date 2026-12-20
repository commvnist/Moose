// What the app's worker does between its engines and its disk: the worker
// itself in a real browser, with the real disk, on a stand-in engine
// (tests/fake/engine.ts), with no server. Each page is a tab of its own.

import { test, expect, type BrowserContext, type Page, type Worker } from "@playwright/test";
import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";
import type { Frame } from "./fake/engine";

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
  constructor() { sockets.push(this); }
  send() {}
  close() {}
};
`;
/// Put after it: what a test asks of it and looks at.
const INSIDE = "\nglobalThis.inside = { serve, sessionOf, conns, saver, communityCards };";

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
    define: { "import.meta.env.VITE_COMVOIP_COMMUNITY_COPIES": '"1"' },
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

/// Keeps an account in one conversation in this browser.
async function device(context: BrowserContext) {
  const page = await context.newPage();
  await page.goto(origin);
  await page.evaluate(
    async ([home, room, store, engine]) => {
      const { Store } = await import(store);
      const { snapshotOf } = await import(engine);
      const account = {
        ...{ home, identity: JSON.stringify({ document: "" }), servers: {}, list: [], vaultKey: null, token: null },
        ...{ recovery: null, recoveryMadeAt: 0, friends: [], verified: [], keyNotices: [], conversations: [] },
        ...{ asked: {}, outbox: [], dmsToStart: [], dmsAtHome: true, profileKey: "AA" },
        spaces: { [room]: { snapshot: snapshotOf("7"), intent: null, invites: [] } },
      };
      await (await Store.open()).save(account, []);
    },
    [HOME, ROOM, "/src/store.ts", "/tests/fake/engine.ts"] as const,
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
async function write(tab: Tab, text: string) {
  await ask(tab, { op: "send", key: text, channel: 1, text });
  await tab.worker.evaluate(() => (globalThis as any).inside.saver.settled());
}
/// Has the tab save its account, over any other tab's.
const save = (tab: Tab) => ask(tab, { op: "keepEmoji", used: [] });
/// The messages shown on their way or not sent.
const rows = ({ worker }: Tab): Promise<[string, string][]> =>
  worker.evaluate(
    (room) => (globalThis as any).inside.sessionOf(room).screen.pending.map((p: any) => [p.text, p.failed ? "not sent" : "on its way"]),
    ROOM,
  );
/// What the tab's engine is to send.
const sends = ({ worker }: Tab): Promise<string[]> =>
  worker.evaluate((room) => (globalThis as any).inside.sessionOf(room).session.texts.map((t: any) => t.text), ROOM);
/// Has the server say `frame` on the tab's newest connection.
const says = ({ worker }: Tab, frame: Frame) =>
  worker.evaluate((f) => {
    const data = new TextEncoder().encode(JSON.stringify(f)).buffer;
    (globalThis as any).sockets.at(-1).onmessage({ data });
  }, frame);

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
  await says(one, { space: "7", refuse: "taken back" });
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

test("an engine that breaks on a frame keeps what came in it from no other, and starts again", async ({ context }) => {
  await device(context);
  const app = await tab(context);
  await write(app, "refused");
  const sockets = () => app.worker.evaluate(() => (globalThis as any).sockets.length as number);
  const before = await sockets();
  await app.worker.evaluate(
    ([home, frames]) => {
      const { inside, sockets } = globalThis as any;
      const c = inside.conns.get(home);
      // One frame for both: the connection's own engine breaks on it.
      const receive = c.session.receive;
      const [breaks, refuses] = frames.map((f) => new TextEncoder().encode(JSON.stringify(f)));
      c.session = new Proxy(c.session, { get: (s, name) => (name === "receive" ? () => receive(breaks) : s[name]) });
      sockets.at(-1).onmessage({ data: refuses.buffer });
    },
    [HOME, [{ space: "", breaks: true }, { space: "7", refuse: "refused" }]] as const,
  );
  expect(await rows(app)).toEqual([["refused", "not sent"]]);
  await expect.poll(sockets).toBe(before + 1);
  await write(app, "after");
  await says(app, { space: "7", refuse: "after" });
  expect(await rows(app)).toEqual([["refused", "not sent"], ["after", "not sent"]]);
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
  const tell = (host: string, event: unknown) =>
    app.worker.evaluate(
      ([at, e]) => {
        const data = new TextEncoder().encode(JSON.stringify({ space: "", events: [e] })).buffer;
        (globalThis as any).inside.conns.get(at)?.socket?.onmessage({ data });
      },
      [host, event] as const,
    );
  await tell(HOME, { type: "signedIn", member: true });
  await tell(NEW, { type: "signedIn", member: false });
  const moved = async () => {
    await tell(NEW, { type: "replicaProgress", from: HOME, space: "0", stage: "ready", to: "5" });
    return app.worker.evaluate(() => (globalThis as any).moved);
  };
  await expect.poll(moved).toEqual([NEW, "5"]);
});
