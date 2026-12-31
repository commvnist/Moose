// Statuses: what each place is told of the account's own (src/statuses.ts),
// when a choice ends, and the page's part of it on the built app, with a
// stand-in for its worker. Between real apps: onboarding.spec.ts.

import { test, expect, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import type { ConversationTab, Member, Screen, View } from "../src/shared/protocol";
import { isIdle, type Use } from "../src/activity";
import { chosenIn, DND_ENDINGS, isEmoji, LINE_ENDINGS, lineOf, stateOf, type OwnStatus, type StatusEntry } from "../src/shared/status";
import { Statuses, type Place } from "../src/statuses";
import { watchConsole } from "./console";
import { baseScreen } from "./fake/screen";

watchConsole();

const shots = process.env.E2E_SHOTS;

// -- What each place is told ---------------------------------------------------------

interface Told {
  status: Record<string, unknown> | null;
  hidden: boolean;
}

/// This account in a community, a group and a direct conversation, each
/// with `others`.
function account(list: StatusEntry[] = [], others: string[] = ["bea"]) {
  const told = new Map<string, [Told, string][]>();
  const idles: [string, boolean][] = [];
  const engine = (place: string) =>
    ({
      use_statuses() {},
      set_idle: (idle: boolean) => void idles.push([place, idle]),
      set_status: (wish: string, from: string) => void (told.get(place) ?? told.set(place, []).get(place)!).push([JSON.parse(wish), from]),
      status_kept: () => JSON.stringify({ served: place !== "old", hidden: false }),
    }) as unknown as Place["session"];
  const view = { me: "me", member: true, community: { members: ["me", ...others].map((id) => ({ id, identity: id })) } } as unknown as View;
  const places: Place[] = (["community", "group", "direct"] as const).map((kind) => ({
    ...{ place: kind, name: kind, host: "here.example", kind, view, copy: false },
    session: engine(kind),
  }));
  const at = { list, blocked: new Set<string>(), old: "" as string | undefined, home: [] as string[], quiet: [] as (number | null)[], me: {} as object, code: 200 };
  const statuses = new Statuses({
    places: () => places,
    home: () => places[0].session,
    list: () => at.list,
    mark(kind, on, fields) {
      const before = at.list.find((e) => e.kind === kind);
      const now = Date.now();
      const next = { ...before, ...fields, kind, addedAt: on ? now : (before?.addedAt ?? 0), ...(on ? {} : { removedAt: now }) } as StatusEntry;
      at.list = [...at.list.filter((e) => e !== before), next];
    },
    act: (place, act) => act(place.session),
    blocked: () => at.blocked,
    lacks: () => false,
    readVault() {},
    async account(method, _path, body) {
      if (method === "GET") return new Response(JSON.stringify(at.me));
      at.home.push(body ? `${method} ${JSON.stringify(body)}` : method);
      return new Response(null, { status: at.code });
    },
    oldLine: () => at.old,
    dropOldLine: async () => void (at.old = ""),
    keepQuiet: async (until) => void at.quiet.push(until),
    changed() {},
  });
  const last = (place: string) => told.get(place)?.at(-1);
  const done = () => new Promise((r) => setTimeout(r));
  /// Every place's connection is there, and the vault answered since.
  const connect = async (read = true) => {
    for (const p of places) statuses.begin(p.session);
    for (const p of places) statuses.signedIn(p.session);
    if (read) statuses.read(performance.now());
    await done();
  };
  return { at, statuses, places, last, done, connect, idles };
}

const entry = (kind: StatusEntry["kind"], fields: Partial<StatusEntry>): StatusEntry => ({ kind, addedAt: 1000, ...fields });

test("until the vault answers on this connection, a place is told only what the device kept", async () => {
  const a = account([entry("state", { state: "offline" })]);
  await a.connect(false);
  expect(a.last("group")).toMatchObject([{ hidden: true }, "kept"]);
  const asked = performance.now();
  // Asked before this connection: another device may have chosen since.
  a.statuses.signedIn(a.places[1].session);
  a.statuses.read(asked - 1);
  await a.done();
  expect(a.last("group")![1]).toBe("kept");
  a.statuses.read(performance.now());
  await a.done();
  expect(a.last("group")).toMatchObject([{ hidden: true }, "read"]);
});

test("someone blocked keeps the status out of the places they are in, unless it is to show there", async () => {
  const a = account([entry("state", { state: "dnd" }), entry("message", { emoji: "🌴", text: "On holiday" })]);
  await a.connect();
  expect(a.last("community")![0]).toMatchObject({ status: { state: "dnd", text: "On holiday", ownText: true }, hidden: false });
  a.at.blocked = new Set(["bea"]);
  a.statuses.settle();
  await a.done();
  for (const place of ["community", "group"]) expect(a.last(place)![0]).toMatchObject({ status: null, hidden: false });
  expect(a.last("direct")![0]).toMatchObject({ status: null, hidden: true });
  expect(a.statuses.own().withheld.map((w) => [w.place, w.anyway])).toEqual([["community", false], ["group", false]]);
  a.statuses.anyway("group", true);
  a.statuses.anyway("direct", true);
  await a.done();
  expect(a.last("group")![0].status).toMatchObject({ text: "On holiday" });
  expect(a.last("community")![0].status).toBeNull();
  expect(a.last("direct")![0]).toMatchObject({ status: null, hidden: true });
});

test("Do not disturb has the home hold pushes back until it ends", async () => {
  const a = account();
  await a.connect();
  expect(a.at.home).toEqual([]);
  a.statuses.choose("dnd", null);
  await a.done();
  expect(a.at.home).toEqual(['PUT {"until":null}']);
  // The service worker silences only what was on its way.
  expect(a.at.quiet.at(-1)! - Date.now()).toBeGreaterThan(100_000);
  expect(a.at.quiet.at(-1)! - Date.now()).toBeLessThanOrEqual(120_000);
  expect(a.statuses.isDnd()).toBe(true);
  a.statuses.choose("online", null);
  await a.done();
  expect(a.at.home.at(-1)).toBe("DELETE");
  expect(a.at.quiet.at(-1)).toBeNull();
  // Chosen on another device, and there already: nothing to say.
  const b = account([entry("state", { state: "dnd", until: null })]);
  b.at.me = { quiet: { until: null } };
  await b.connect();
  await b.done();
  expect(b.at.home).toEqual([]);
});

/// Whether the service worker shows a mention that comes in `after` ms
/// without a sound, while no page is open and `until` is what it was left.
async function silent(until: number | null | undefined, after: number): Promise<boolean> {
  const source = readFileSync(new URL("../sw/sw.js", import.meta.url), "utf8").replace("__RELEASE__", '""').replace("__ASSETS__", "[]");
  const on: Record<string, (event: object) => void> = {};
  const shown: { silent: boolean }[] = [];
  const self = {
    addEventListener: (name: string, does: (event: object) => void) => void (on[name] = does),
    clients: { matchAll: async () => [] },
    registration: { showNotification: async (_: string, how: { silent: boolean }) => void shown.push(how) },
  };
  const asked = <T extends object>(request: T) => (queueMicrotask(() => (request as any).onsuccess()), request);
  const caches = { has: async () => false };
  const get = (id: string) => asked({ result: id === "quiet" && until != null ? { id, until } : undefined });
  const db = { transaction: () => ({ objectStore: () => ({ get }) }), close() {} };
  new Function("self", "indexedDB", "caches", "Date", source)(self, { open: () => asked({ result: db }) }, caches, { now: () => Date.now() + after });
  await new Promise<void>((done) => on.push({ data: { json: () => ({ t: "a place", k: "mention" }) }, waitUntil: (all: Promise<void>) => void all.then(done) }));
  return shown[0].silent;
}

test("a push after a full disk opens no database before the app has mended it, and names nothing", async () => {
  const source = readFileSync(new URL("../sw/sw.js", import.meta.url), "utf8").replace("__RELEASE__", '""').replace("__ASSETS__", "[]");
  const shows = async (well: boolean) => {
    const on: Record<string, (event: object) => void> = {};
    const said: string[] = [];
    const self = {
      addEventListener: (name: string, does: (event: object) => void) => void (on[name] = does),
      clients: { matchAll: async () => [] },
      registration: { showNotification: async (title: string, { body, silent }: { body: string; silent: boolean }) => void said.push(title, body, silent ? "silent" : "heard") },
    };
    const asked = <T extends object>(request: T) => (queueMicrotask(() => (request as any).onsuccess()), request);
    const get = (id: string) => asked({ result: id === "a place" ? { id, name: "Book club", place: "p" } : undefined });
    const open = () => (said.push("opened"), asked({ result: { transaction: () => ({ objectStore: () => ({ get }) }), close() {} } }));
    const caches = { has: async (name: string) => name === "disk", match: async () => (well ? {} : undefined) };
    new Function("self", "indexedDB", "caches", source)(self, { open }, caches);
    await new Promise<void>((done) => on.push({ data: { json: () => ({ t: "a place", k: "mention" }) }, waitUntil: (all: Promise<void>) => void all.then(done) }));
    return said;
  };
  expect(await shows(true)).toEqual(["opened", "opened", "opened", "You were mentioned", "In Book club", "heard"]);
  // Whether the person wants names shown, or any sound, isn't known either.
  expect(await shows(false)).toEqual(["Something new arrived", "Open Moose to read it.", "silent"]);
});

test("a push while the app is looked at shows nothing, but in Safari, which ends notifications after three such, one that goes at once", async () => {
  const source = readFileSync(new URL("../sw/sw.js", import.meta.url), "utf8").replace("__RELEASE__", '""').replace("__ASSETS__", "[]");
  const shows = async (userAgent: string) => {
    const on: Record<string, (event: object) => void> = {};
    const said: string[] = [];
    let there: string[] = [];
    const self = {
      navigator: { userAgent },
      addEventListener: (name: string, does: (event: object) => void) => void (on[name] = does),
      clients: { matchAll: async () => [{ visibilityState: "visible", focused: true }] },
      registration: {
        showNotification: async (_: string, { tag, silent }: { tag: string; silent: boolean }) => void (said.push(silent ? "silent" : "heard"), there.push(tag)),
        getNotifications: async ({ tag }: { tag: string }) => there.filter((t) => t === tag).map(() => ({ close: () => (there = there.filter((t) => t !== tag)) })),
      },
    };
    new Function("self", source)(self);
    await new Promise<void>((done) => on.push({ data: { json: () => ({ t: "a place", k: "mention" }) }, waitUntil: (all: Promise<void>) => void all.then(done) }));
    return [...said, ...there];
  };
  const iPhone = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
  expect(await shows(iPhone)).toEqual(["silent"]);
  expect(await shows("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36")).toEqual([]);
  expect(await shows("Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0")).toEqual([]);
});

test("a closed app sounds again once another device ends Do not disturb", async () => {
  const minute = 60_000;
  const phone = account([entry("state", { state: "dnd", until: null })]);
  phone.at.me = { quiet: { until: null } };
  await phone.connect();
  // The phone's app is closed from here on, and a laptop chooses Online.
  expect(await silent(phone.at.quiet.at(-1), 1_000)).toBe(true);
  expect(await silent(phone.at.quiet.at(-1), 3 * minute)).toBe(false);
  // An end that comes sooner counts.
  phone.statuses.choose("dnd", Date.now() + minute);
  await phone.done();
  expect(await silent(phone.at.quiet.at(-1), minute + 1_000)).toBe(false);
  // Opened again without reaching its home, it leaves that as it was.
  const again = account([entry("state", { state: "dnd", until: null })]);
  await again.connect(false);
  expect(again.at.quiet).toEqual([]);
});

test("a home that couldn't be told is told again until it was", async () => {
  const real = globalThis.setTimeout;
  globalThis.setTimeout = ((does: () => void, ms?: number) => real(does, ms === 30_000 ? 5 : ms)) as typeof setTimeout;
  try {
    const a = account();
    await a.connect();
    a.statuses.choose("dnd", null);
    await a.done();
    a.at.code = 503;
    a.statuses.choose("online", null);
    await expect.poll(() => a.at.home.length, { timeout: 2_000 }).toBeGreaterThan(3);
    a.at.code = 200;
    const failed = a.at.home.length;
    await expect.poll(() => a.at.home.length, { timeout: 2_000 }).toBeGreaterThan(failed);
    const told = a.at.home.length;
    expect(a.at.home.at(-1)).toBe("DELETE");
    await new Promise((r) => real(r, 50));
    expect(a.at.home.length).toBe(told);
  } finally {
    globalThis.setTimeout = real;
  }
});

test("the account shows as away while none of its devices is in use, and only its home hears of that", async () => {
  const a = account();
  await a.connect();
  // Its other device is left; this one isn't.
  a.statuses.setInUse(false);
  await a.done();
  expect(a.last("group")![0]).toMatchObject({ status: { state: "online" }, automatic: false });
  a.statuses.setIdle(true);
  await a.done();
  expect(a.last("group")![0].status).toMatchObject({ state: "online" });
  a.statuses.setInUse(false);
  await a.done();
  expect(a.last("group")![0]).toMatchObject({ status: { state: "away" }, automatic: true });
  expect(a.statuses.own()).toMatchObject({ choice: "online", away: true });
  a.statuses.setIdle(false);
  await a.done();
  expect(a.last("group")![0]).toMatchObject({ status: { state: "online" }, automatic: true });
  expect([...new Set(a.idles.map(([place]) => place))]).toEqual(["community"]);
  expect(a.idles.map(([, idle]) => idle)).toEqual([false, true, false]);
  // What someone chose stays, used or not.
  a.statuses.choose("dnd", null);
  a.statuses.setIdle(true);
  a.statuses.setInUse(false);
  await a.done();
  expect(a.last("group")![0]).toMatchObject({ status: { state: "dnd" }, automatic: false });
});

test("a device is idle by the computer's use, else by the app's, and never in a call", () => {
  const minute = 60_000;
  const use: Use = { phone: false, visible: true, inCall: false, since: 0, system: null };
  expect(isIdle({ ...use, since: 9 * minute })).toBe(false);
  expect(isIdle({ ...use, since: 10 * minute })).toBe(true);
  expect(isIdle({ ...use, since: 30 * minute, system: 5 })).toBe(false);
  expect(isIdle({ ...use, system: 600 })).toBe(true);
  expect(isIdle({ ...use, since: 30 * minute, system: 1800, inCall: true })).toBe(false);
  expect(isIdle({ ...use, phone: true, since: 30 * minute })).toBe(false);
  expect(isIdle({ ...use, phone: true, visible: false, since: minute })).toBe(true);
});

test("a quiet time ends by itself", async () => {
  const a = account();
  await a.connect();
  a.statuses.choose("dnd", Date.now() + 120);
  expect(a.statuses.isDnd()).toBe(true);
  await expect.poll(() => a.at.quiet.at(-1)).toBeNull();
  expect(a.statuses.own().choice).toBe("online");
});

test("the profile's old line goes on as the status' own, and leaves the profile", async () => {
  const a = account();
  a.at.old = "Out sailing";
  await a.connect();
  expect(a.last("group")![0].status).toMatchObject({ ownText: false, text: "" });
  expect(a.statuses.own().line?.text).toBe("Out sailing");
  expect(a.at.old).toBe("Out sailing");
  a.statuses.choose("away", null);
  await a.done();
  expect(a.last("group")![0].status).toMatchObject({ state: "away", ownText: true, text: "Out sailing" });
  expect(a.at.old).toBe("");
});

test("a state and a message stand and end apart", () => {
  const list = [entry("state", { state: "dnd", until: 5000 }), entry("message", { emoji: "", text: "Lunch", until: 9000, addedAt: 3000 })];
  expect(chosenIn(list, 4000)).toMatchObject({ choice: "dnd", text: "Lunch", changedAt: 3000, ends: 5000 });
  expect(chosenIn(list, 5000)).toMatchObject({ choice: "online", text: "Lunch", ends: 9000 });
  expect(chosenIn(list, 9000)).toMatchObject({ choice: "online", text: "", ownText: true, ends: null });
  expect(chosenIn([entry("message", { text: "gone", removedAt: 7000 })], 8000)).toMatchObject({ text: "", ownText: true, changedAt: 7000 });
});

test("what a choice lasts for ends at this place's own midnight, week and morning", () => {
  const now = new Date(2026, 11, 23, 22, 30).getTime(); // a Wednesday
  const at = (list: typeof LINE_ENDINGS, key: string) => list.find((e) => e.key === key)!.at(now);
  expect(at(LINE_ENDINGS, "today")).toBe(new Date(2026, 11, 24).getTime());
  expect(at(DND_ENDINGS, "tomorrow")).toBe(new Date(2026, 11, 24, 8).getTime());
  const week = new Date(at(LINE_ENDINGS, "week")!);
  expect(week.getHours()).toBe(0);
  expect(week.getTime() - now).toBeLessThanOrEqual(7 * 86_400_000);
  expect(week.getTime()).toBeGreaterThan(now);
  expect(at(LINE_ENDINGS, "never")).toBeNull();
});

test("only one emoji counts as someone's emoji, and offline outdoes what they chose", () => {
  for (const yes of ["🌴", "👩🏽‍🚀", "❤️", "🇳🇱", "1️⃣", "👍🏿"]) expect(isEmoji(yes), yes).toBe(true);
  for (const no of ["", "a", "🌴🌴", "🌴 now", "\u202e"]) expect(isEmoji(no), no).toBe(false);
  const status = { state: "dnd" as const, stateUntil: 0, emoji: "", text: "", textUntil: 0, ownText: true };
  expect(stateOf({ online: false, status })).toBe("offline");
  expect(stateOf({ online: true, status })).toBe("dnd");
  expect(lineOf(status, "old")).toBeNull();
  expect(lineOf({ ...status, ownText: false }, "old")?.text).toBe("old");
});

// -- The page -------------------------------------------------------------------------

const me = "01".repeat(32);
const person = (n: number, name: string, more: Partial<Member> = {}): Member => ({
  ...{ id: String(n).padStart(2, "0").repeat(32), identity: String(n).padStart(2, "0").repeat(32), memberKey: false, name },
  ...{ address: `${name.toLowerCase().split(" ")[0]}@here.example`, nickname: "", owner: n === 1, roles: [], timeoutUntil: 0 },
  ...{ online: true, joinedAt: 0, unverified: false, bot: null, ...more },
});
const says = (state: "online" | "away" | "dnd", emoji = "", text = "") => ({ state, stateUntil: 0, emoji, text, textUntil: 0, ownText: true });
const members = [
  person(1, "Ada"),
  person(2, "Bea Holt", { status: says("away", "🌴", "On holiday until the second week of January, back then") }),
  person(3, "Cem", { status: says("dnd", "", "Writing") }),
  person(4, "Dov"),
  person(5, "Eli", { online: false, status: says("online", "🚲", "On the road") }),
];
const own: OwnStatus = { choice: "online", until: null, away: false, line: null, ownText: false, old: [], withheld: [] };
const tab = (n: number, more: Partial<ConversationTab> = {}): ConversationTab => ({
  ...{ key: `here.example/${n}`, name: members[n - 1].name, kind: "direct", replaced: false, unread: false, count: 0, mentions: 0 },
  ...{ muted: false, heard: true, call: null, other: { online: members[n - 1].online, status: members[n - 1].status }, ...more },
});
const screen = (status: Partial<OwnStatus> = {}, more: Partial<Screen> = {}): Screen => ({
  ...baseScreen(),
  host: "here.example",
  status: { ...own, ...status },
  servers: [{ host: "here.example", name: "Book club", connection: "online", unread: false, mentions: 0, home: true, member: true, out: null, confirmed: true, heard: true }],
  view: {
    ...{ me, member: true, removed: false, reading: false, hubClears: true, serverAhead: 0, newestSent: 0 },
    community: {
      ...{ name: "Book club", root: "", namesKey: null, categories: [], members, roles: [], bans: [], invited: [], replicasOnHomes: true, replicaServers: [] },
      ...{ verification: "none", automod: [], verifyWait: 0, moderates: true, revealingInvites: 0, messageTimer: 0, mayChangeTimer: false },
      ...{ offeredTo: null, permissions: 1, webhooks: [] },
      channels: [
        {
          ...{ id: 1, name: "general", topic: "", kind: "text", forum: false, category: null, position: 1, canView: true, canSend: true },
          ...{ canMentionEveryone: true, canAttach: true, canManageMessages: true, canConnect: true, canSpeak: true, canVideo: true, canShareScreen: true },
          ...{ slowmode: 0, slowmodeExempt: true, slowWait: 0, voice: [], callStarted: null, overwrites: [], synced: true, viewers: null },
        },
      ],
    },
  } as View,
  ready: [1],
  home: {
    friends: members.slice(1).map((m, i) => ({ identity: m.id, hex: m.id, address: m.address, name: m.name, conversation: `here.example/${i + 2}`, waiting: false })),
    ...{ requests: [], asked: [], conversations: [tab(2), tab(3, { muted: true }), tab(4, { unread: true, count: 3 }), tab(5)], conversation: null },
    ...{ dmsAtHome: false, devices: [], address: "ada@here.example", displayName: "Ada", moved: null, notice: null, passwordChanged: null, newSignIns: null },
    ...{ heardMove: null, heardKeys: false, listsChangedAt: null, listsFrom: null, lacking: null, signedOut: [] },
  },
  ...more,
});

/// Opens the app on `first`; its worker keeps what it is asked in `asked`.
async function open(page: Page, first: Screen) {
  await page.route(/\/assets\/worker-[\w-]+\.js$/, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `self.asked = [];
        self.show = (set) => postMessage({ type: "screen", change: { set } });
        onmessage = ({ data: { id, request } }) => {
          self.asked.push(request);
          const value = { init: { account: true }, lockState: { pin: null, passkey: null, idle: 0, remote: false } }[request.op] ?? null;
          postMessage({ id, reply: { ok: true, value } });
          if (request.op === "init") self.show(${JSON.stringify(first)});
        };`,
    }),
  );
  await page.goto("/");
}
const asked = (page: Page, op: string) =>
  page.workers()[0].evaluate((op) => (self as any).asked.filter((r: { op: string }) => r.op === op).at(-1), op);
const show = (page: Page, set: Partial<Screen>) => page.workers()[0].evaluate((set) => (self as any).show(set), set);
async function shot(page: Page, name: string) {
  if (!shots) return;
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme });
    await page.waitForTimeout(250);
    await page.screenshot({ path: `${shots}/${name}${colorScheme === "dark" ? "-dark" : ""}.png` });
  }
}

test("an Android user agent with a fine pointer and hover is not a phone for idleness", async ({ page }) => {
  await page.clock.install();
  await page.addInitScript(() => {
    Object.defineProperty(Navigator.prototype, "userAgent", {
      get: () => "Mozilla/5.0 (Linux; Android 15; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36",
    });
    const real = window.matchMedia.bind(window);
    window.matchMedia = ((query: string) => {
      if (query !== "(pointer: coarse) and (hover: none)") return real(query);
      return { media: query, matches: false, onchange: null, addListener() {}, removeListener() {},
        addEventListener() {}, removeEventListener() {}, dispatchEvent: () => false } as MediaQueryList;
    }) as typeof window.matchMedia;
  });
  await open(page, screen());
  await expect(page.locator(".app")).toBeVisible();
  await page.clock.runFor(11 * 60_000);
  await expect.poll(() => asked(page, "idle")).toEqual({ op: "idle", idle: true });
});

test("a member shows their state and message, on the list and on their card", async ({ page }) => {
  await open(page, screen());
  const list = page.getByRole("complementary", { name: /^Members/ });
  await expect(list.getByRole("button", { name: /Bea Holt/ })).toContainText("🌴 On holiday");
  await expect(list.locator(".status-mark.away")).toHaveCount(1);
  await expect(list.locator(".status-mark.dnd")).toHaveCount(1);
  await expect(list.locator(".status-mark.offline")).toHaveCount(1);
  // Whoever is away or not to be disturbed is online all the same.
  await expect(list.getByRole("region", { name: "Online, 4" })).toContainText("Cem");
  const tall = await list.locator(".member").evaluateAll((rows) => rows.map((r) => r.getBoundingClientRect().height));
  expect(new Set(tall).size, "rows of one height").toBe(1);
  await shot(page, "70-status-members");
  await list.getByRole("button", { name: /Bea Holt/ }).click();
  await expect(page.getByRole("dialog", { name: "Bea Holt" })).toContainText("bea@here.example · Away");
  await shot(page, "71-status-card");
});

test("one is listed as online from the start, before the server says who is, unless they appear offline", async ({ page }) => {
  const first = screen();
  const { community } = first.view!;
  const unheard = { ...first.view!, community: { ...community!, members: members.map((m) => ({ ...m, online: false })) } } as View;
  await open(page, { ...first, view: unheard });
  const list = page.getByRole("complementary", { name: /^Members/ });
  await expect(list.getByRole("region", { name: "Online, 1" })).toContainText("Ada");
  await expect(list.getByRole("region", { name: "Offline, 4" })).toBeVisible();
  await show(page, { status: { ...own, choice: "offline" } });
  await expect(list.getByRole("region", { name: "Offline, 5" })).toContainText("Ada");
});

test("one's own is chosen at the foot, with a message that clears by itself", async ({ page }) => {
  await open(page, screen());
  await page.getByRole("button", { name: /^Ada\b.*, Online$/ }).click();
  const panel = page.getByRole("dialog", { name: "Your status" });
  await expect(panel.getByRole("radio", { name: "Online" })).toBeFocused();
  await expect(panel).toContainText("People still see you when you write, join a call or change your message, and in rare cases when a server fails.");
  await shot(page, "72-status-panel");
  await panel.getByRole("radio", { name: /^Do not disturb/ }).check();
  await expect.poll(() => asked(page, "status")).toEqual({ op: "status", choice: "dnd", until: null });
  await show(page, { status: { ...own, choice: "dnd", withheld: [{ place: "x", name: "Garden", anyway: false }], old: ["Choir"], line: { emoji: "🌴", text: "On holiday", until: Date.now() / 1000 + 86_400 } } });
  await panel.getByLabel("Until").selectOption({ label: "1 hour from now" });
  await expect.poll(async () => Math.round(((await asked(page, "status")).until - Date.now()) / 60_000)).toBe(60);
  await shot(page, "73-status-dnd");
  await panel.getByRole("button", { name: "Show it there anyway" }).click();
  expect(await asked(page, "statusAnyway")).toEqual({ op: "statusAnyway", place: "x", on: true });
  await panel.getByRole("button", { name: "Clear your status message" }).click();
  expect(await asked(page, "statusLine")).toMatchObject({ emoji: "", text: "" });
  await show(page, { status: own });
  await panel.getByRole("button", { name: "Set a status message…" }).click();
  const dialog = page.getByRole("dialog", { name: "Status message" });
  await dialog.getByLabel("What's going on?").fill("Lunch");
  await dialog.getByRole("button", { name: "Add an emoji" }).click();
  await page.getByRole("dialog", { name: "Emoji of your status" }).getByRole("button", { name: /^thumbs up/i }).first().click();
  await expect(dialog.getByLabel("Clear after")).toHaveValue("today");
  await shot(page, "74-status-message");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toHaveCount(0);
  const midnight = new Date();
  midnight.setHours(24, 0, 0, 0);
  expect(await asked(page, "statusLine")).toEqual({ op: "statusLine", emoji: "👍", text: "Lunch", until: midnight.getTime() });
});

/// Counts the notes that `page` plays from its start on.
async function listen(page: Page) {
  await page.addInitScript(() => {
    const start = AudioScheduledSourceNode.prototype.start;
    AudioScheduledSourceNode.prototype.start = function (...a) {
      (globalThis as any).sounds = ((globalThis as any).sounds ?? 0) + 1;
      return start.apply(this, a);
    };
  });
  return () => page.evaluate(() => (globalThis as any).sounds ?? 0);
}

test("a message that arrives sounds also where the device's clock is ten minutes fast, and an old one doesn't", async ({ page }) => {
  const sounds = await listen(page);
  const at = Math.floor(Date.now() / 1000);
  const message = (id: number, serverTime: number) =>
    ({ id, channel: 2, sender: members[1].id, sentAt: serverTime, serverTime, text: `Message ${id}`, attachments: [] }) as unknown as Screen["messages"][number][number];
  const first = screen();
  const fast = { ...first, view: { ...first.view!, serverAhead: -600 }, messages: { 2: [message(1, at - 700)] } };
  await open(page, fast);
  await expect(page.getByRole("heading", { name: "Book club" })).toBeVisible();
  await page.mouse.click(5, 5);
  // Ten minutes old by the server's clock.
  await show(page, { messages: { 2: [message(1, at - 700), message(2, at - 1200)] } });
  await page.waitForTimeout(500);
  expect(await sounds()).toBe(0);
  await show(page, { messages: { 2: [message(1, at - 700), message(2, at - 1200), message(3, at - 600)] } });
  await expect.poll(sounds).toBeGreaterThan(0);
});

test("Do not disturb leaves the tab's title and the calling card without number and sound", async ({ page }) => {
  const sounds = await listen(page);
  const home = screen({ choice: "dnd" }, { atHome: true });
  await open(page, home);
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
  await page.mouse.click(5, 5);
  expect(await page.title()).not.toContain("(3)");
  const call = { channel: 1, names: ["Bea Holt"], mine: false, startedAt: Date.now(), canConnect: true, canSpeak: true, canVideo: true, canShareScreen: true };
  const ringing = { ...home.home!, conversations: [tab(2, { call } as Partial<ConversationTab>), tab(4, { unread: true, count: 3 }), tab(5, { unread: true, count: 1 })] };
  await show(page, { home: ringing });
  await expect(page.getByRole("region", { name: "Incoming call" })).toBeVisible();
  await page.waitForTimeout(500);
  expect(await sounds()).toBe(0);
  await show(page, { status: own });
  await expect.poll(sounds).toBeGreaterThan(0);
  await expect.poll(() => page.title()).toContain("(4)");
});

test("friends and conversations show who is there, and a phone sets a status from the rail", async ({ page }) => {
  await open(page, screen({ choice: "away", line: { emoji: "☕", text: "Back in ten", until: 0 }, ownText: true }, { atHome: true }));
  const friends = page.getByRole("region", { name: "Your friends" });
  await expect(friends).toContainText("On the road");
  await expect(friends.locator(".status-mark")).toHaveCount(4);
  await expect(page.getByRole("navigation", { name: "Conversations" }).locator(".status-mark")).toHaveCount(4);
  await shot(page, "75-status-home");
  await page.setViewportSize({ width: 360, height: 740 });
  await shot(page, "76-phone-status-home-360");
  await page.getByRole("button", { name: "Your status and settings, Away" }).click();
  const panel = page.getByRole("dialog", { name: "Your status" });
  await expect(panel).toBeInViewport({ ratio: 1 });
  await shot(page, "77-phone-status-panel-360");
  await panel.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Settings", exact: true })).toBeVisible();
});
