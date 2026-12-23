// Which door the worker takes to a server (src/ways.ts), against stand-in
// servers that let in as a private one's Caddy does.

import { expect, test } from "@playwright/test";
import { watchConsole } from "./console";

watchConsole();

const FIRST = "11111111111111111111111111111111";
const SECOND = "22222222222222222222222222222222";
const global = globalThis as any;
const real = { fetch: global.fetch, now: Date.now };
let ways: typeof import("../src/ways");

/// A server at `host`: the doors it opens to, and what happens first to a
/// request.
interface Server {
  doors: string[];
  before?(path: string, init: RequestInit): Promise<void> | void;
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
    await there.before?.(pathname, init);
    const door = pathname.match(/^\/([0-9a-f]{32})\//)?.[1];
    if (door && there.doors.includes(door)) return new Response(pathname.endsWith("/enter") ? null : "ok", { status: pathname.endsWith("/enter") ? 204 : 200 });
    if (init.mode === "no-cors") return new Response("");
    throw new TypeError("closed");
  };
  ways = await import("../src/ways");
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
