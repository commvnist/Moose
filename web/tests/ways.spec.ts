// Which door the worker takes to a server (src/ways.ts), against stand-in
// servers that let in as a private one's Caddy does.

import { expect, test } from "@playwright/test";
import { watchConsole } from "./console";

watchConsole();

const FIRST = "11111111111111111111111111111111";
const SECOND = "22222222222222222222222222222222";
const global = globalThis as any;
const real = { fetch: global.fetch, now: Date.now };
let ways: typeof import("../src/shared/ways");

/// A server at `host`: the doors it opens to, and what happens first to a
/// request.
interface Server {
  doors: string[];
  before?(path: string, init: RequestInit): Promise<Response | void> | Response | void;
  asked: string[];
}
const servers = new Map<string, Server>();
function server(host: string, doors: string[], before?: Server["before"]): Server {
  const one = { doors, before, asked: [] };
  servers.set(host, one);
  return one;
}

test.beforeAll(async () => {
  global.location = { protocol: "https:", host: "own.example", origin: "https://own.example" };
  global.indexedDB = {
    open() {
      const asked = {} as { onerror(): void };
      queueMicrotask(() => asked.onerror());
      return asked;
    },
  };
  // As from another site: what the wall answers can't be read.
  global.fetch = async (url: string, init: RequestInit = {}) => {
    const { host, pathname } = new URL(url);
    const there = servers.get(host);
    if (!there) throw new TypeError("away");
    there.asked.push(`${init.method ?? "GET"} ${pathname}`);
    const first = await there.before?.(pathname, init);
    if (first) return first;
    const door = pathname.match(/^\/([0-9a-f]{32})\//)?.[1];
    if (door && there.doors.includes(door)) return new Response(pathname.endsWith("/enter") ? null : "ok", { status: pathname.endsWith("/enter") ? 204 : 200 });
    if (init.mode === "no-cors") return new Response("");
    throw new TypeError("closed");
  };
  ways = await import("../src/shared/ways");
});
test.afterAll(() => {
  global.fetch = real.fetch;
  Date.now = real.now;
  delete global.location;
  delete global.indexedDB;
});
test.afterEach(() => void (Date.now = real.now));

for (const [what, open] of [
  ["still", [FIRST, SECOND]],
  ["no longer", [SECOND]],
] as const)
  test(`a door given while one that ${what} leads in is tried is tried too, before anyone is told`, async () => {
    const host = `${what.replace(" ", "-")}.example`;
    let go = () => undefined as void;
    const held = new Promise<void>((done) => (go = done));
    server(host, [...open], (path) => (path === `/${FIRST}/enter` ? held : undefined));
    ways.takeWays({ [host]: { door: FIRST, hidden: true } });
    const entering = ways.enter(host);
    await ways.offer(host, SECOND);
    go();
    expect(await entering).toBe(SECOND);
    expect(ways.doorOf(host)).toBe(SECOND);
  });

test("what a server may have taken isn't sent twice, though the answer and a door's word were lost", async () => {
  test.setTimeout(20_000);
  let slow = true;
  const there = server("slow.example", [FIRST], async (path, { method, signal }) => {
    if (path.endsWith("/enter") && slow) {
      slow = false;
      await new Promise((_, lost) => signal!.addEventListener("abort", () => lost(signal!.reason)));
    }
    if (method !== "POST") return;
    // Taken, and long after it no answer.
    Date.now = () => real.now() + 60_000;
    throw new TypeError("lost");
  });
  ways.takeWays({ "slow.example": { door: FIRST, hidden: true } });
  await expect(ways.fetch("https://slow.example/v1/inbox/bea", { method: "POST", body: "{}" })).rejects.toThrow();
  expect(there.asked.filter((a) => a.startsWith("POST"))).toHaveLength(1);
});

test("an answer without end breaks off, one that refuses a file too, and a file is read by its own size", async () => {
  const { fetch } = global;
  let given = 0;
  const endless = () => new ReadableStream({ pull: (on) => (on.enqueue(new Uint8Array(1024 * 1024)), void given++) });
  global.fetch = async () => new Response(endless(), { headers: { "x-kept": "yes" } });
  try {
    const answer = await ways.fetch("https://own.example/v1/network");
    expect(answer.headers.get("x-kept")).toBe("yes");
    await expect(answer.arrayBuffer()).rejects.toThrow();
    expect(given).toBeLessThan(80);
    const file = (await ways.fetch("https://own.example/v1/media/00")).body!.getReader();
    for (let i = 0; i < 80; i++) expect((await file.read()).done).toBe(false);
    await file.cancel();
    // One that refuses the file isn't one.
    global.fetch = async () => new Response(endless(), { status: 500 });
    for (const path of ["v1/media/00", "v1/network"]) {
      given = 0;
      await expect((await ways.fetch(`https://own.example/${path}`)).text()).rejects.toThrow();
      expect(given).toBeLessThan(5);
    }
    // As Chromium gives one without a body.
    global.fetch = async () => Object.defineProperty(new Response(null, { status: 204 }), "body", { value: new ReadableStream({ start: (on) => on.close() }) });
    expect((await ways.fetch("https://own.example/v1/account/session")).status).toBe(204);
  } finally {
    global.fetch = fetch;
  }
});

test("a door isn't turned down by a server that is asked too often to say", async () => {
  const host = "often.example";
  let busy = true;
  server(host, [FIRST], () => (busy ? new Response("", { status: 429 }) : undefined));
  await ways.offer(host, FIRST);
  expect(await ways.enter(host)).toBeNull();
  expect(ways.isRefused(host, FIRST)).toBe(false);
  server("firm.example", []);
  await ways.offer("firm.example", FIRST);
  expect(await ways.enter("firm.example")).toBeNull();
  expect(ways.isRefused("firm.example", FIRST)).toBe(true);
  busy = false;
  const later = Date.now() + 10 * 60_000;
  Date.now = () => later;
  expect(await ways.enter(host)).toBe(FIRST);
});

test("what a wall turned away is sent through the new door", async () => {
  const there = server("anew.example", [FIRST]);
  ways.takeWays({ "anew.example": { door: FIRST, hidden: true } });
  expect(await ways.enter("anew.example")).toBe(FIRST);
  there.doors = [SECOND];
  ways.spare("anew.example", SECOND);
  const answer = await ways.fetch("https://anew.example/v1/inbox/bea", { method: "POST", body: "{}" });
  expect(await answer.text()).toBe("ok");
  expect(there.asked.filter((a) => a.startsWith("POST"))).toEqual([`POST /${FIRST}/v1/inbox/bea`, `POST /${SECOND}/v1/inbox/bea`]);
});

test("each door friends gave of a server is tried, and one from a stranger hides none of them", async () => {
  const there = server("many.example", [SECOND]);
  ways.spare("many.example", SECOND);
  ways.spare("many.example", FIRST);
  ways.spare("many.example", "33333333333333333333333333333333", true);
  ways.spare("many.example", "44444444444444444444444444444444", true);
  expect(await ways.enter("many.example")).toBe(SECOND);
  expect(there.asked.join()).not.toMatch(/3{32}|4{32}/);
});

test("a request without a limit of its own ends once its server says nothing, at first or in the middle, and not before", async () => {
  const { setTimeout: wait } = global;
  let waits: (() => void)[] = [];
  global.setTimeout = (act: () => void, ms: number) => (ms >= 120_000 ? waits.push(act) : wait(act, ms));
  const { clearTimeout: stop } = global;
  global.clearTimeout = (id: any) => (typeof id === "number" ? void (waits[id - 1] = () => undefined) : stop(id));
  const { fetch } = global;
  /// Two minutes in which nothing came.
  const quiet = () => waits.splice(0).forEach((over) => over());
  try {
    let more: ReadableStreamDefaultController<Uint8Array>;
    global.fetch = async (_: string, { signal }: RequestInit) => {
      if (!more) return new Response(new ReadableStream({ start: (to) => ((more = to), signal!.addEventListener("abort", () => to.error(signal!.reason))) }));
      return new Promise((_, lost) => signal!.addEventListener("abort", () => lost(signal!.reason)));
    };
    const reader = (await ways.fetch("https://large.example/v1/inbox")).body!.getReader();
    for (const part of [1, 2, 3]) {
      const read = reader.read();
      more!.enqueue(new Uint8Array([part]));
      expect((await read).value).toEqual(new Uint8Array([part]));
      // While nobody waits for it.
      quiet();
    }
    const cut = reader.read().catch((error: Error) => error.name);
    await new Promise((done) => wait(done, 10));
    quiet();
    expect(await cut).toBe("TimeoutError");
    const never = ways.fetch("https://large.example/v1/inbox", { method: "POST" }).catch((error: Error) => error.name);
    await new Promise((done) => wait(done, 10));
    quiet();
    expect(await never).toBe("TimeoutError");
  } finally {
    Object.assign(global, { fetch, setTimeout: wait, clearTimeout: stop });
  }
});
