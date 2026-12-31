// What the app says of the friends who can give an account back, and when it
// passes on what this account has for one: with a home that says what the test
// has it say.

import { expect, test } from "@playwright/test";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { Helpers, HELP_WAIT_MS, type ChosenEntry, type HelperEntry, type HelpersHost, type HelperTrouble, type HelpingEntry } from "../src/shared/helpers";
import { sharedHome } from "../src/shared/majority";
import type { FriendEntry } from "../src/shared/store";
import { helper_answer, helper_pass, helper_set, helper_token, initSync, new_recovery_key, public_key_of } from "../src/wasm/moose_wasm.js";

test.beforeAll(() => void initSync({ module: readFileSync(`${process.cwd()}/src/wasm/moose_wasm_bg.wasm`) }));

const NAMES = ["Ann", "Ben", "Cho", "Dan"];
const friend = (name: string): FriendEntry => ({ identity: name.toLowerCase(), address: `${name.toLowerCase()}@x.example`, name, addedAt: 1 });
const set = (names: string[]): ChosenEntry => ({ id: "set", addedAt: 2, set: "S", friends: names.map(friend) });

/// What the test has the friend's home, the chat and the lists do; it may be
/// changed on the way.
interface Given {
  trouble?: Record<string, HelperTrouble>;
  owns?: boolean | null;
  gone?: string[];
  /// Whether the friend wrote; null: the chat can't be read.
  chat?: boolean | null;
  writes?: boolean;
  /// The home's answer to a path; null: it is lost.
  answers?: (path: string) => number | null;
  /// What another device's change does, once the lists are read.
  elsewhere?: (list: HelperEntry[]) => HelperEntry[];
  /// Null: some of them are lost.
  settled?: boolean | null;
}
/// What `alone` runs, one after the other.
let turn: Promise<unknown> = Promise.resolve();
function account(list: HelperEntry[], held: object, given: Given = {}, more: Partial<HelpersHost> = {}) {
  const posted: string[] = [];
  const written: string[] = [];
  const lookedSince: number[] = [];
  let request: unknown = null;
  const host: HelpersHost = {
    me: () => ({ seed: "", identity: "me", address: "me@home.example" }),
    list: () => list,
    async mark(id, on, fields) {
      const before = list.find((e) => e.id === id);
      const entry = { ...before, ...fields, id, ...(on ? { addedAt: (before?.addedAt ?? 0) + 10 } : { removedAt: (before?.addedAt ?? 0) + 1 }) } as HelperEntry;
      list = [...list.filter((e) => e !== before), entry];
    },
    account: async () => Response.json({ set: null, needed: 0, slots: [], drops_at: null, gives_at: null, given: [], ...held }),
    refusal: async () => {},
    async post(_, path) {
      posted.push(path);
      const status = given.answers ? given.answers(path) : 403;
      if (status === null) throw new Error("no answer");
      return Response.json(status === 404 ? { code: "NOT_FOUND" } : {}, { status });
    },
    order: () => "",
    unsaved: () => null,
    friends: () => NAMES.filter((n) => !given.gone?.includes(n)).map(friend),
    follow: async () => {},
    trouble: (f) => given.trouble?.[f.name] ?? null,
    ownServer: () => (given.owns === undefined ? false : given.owns),
    async settled() {
      if (given.elsewhere) list = given.elsewhere(list);
      return given.settled === undefined ? true : given.settled;
    },
    async wroteSince(_, since) {
      lookedSince.push(since);
      return given.chat === undefined ? false : given.chat;
    },
    async write(_, __, key) {
      if (given.writes === false) return false;
      written.push(key);
      return true;
    },
    notices: () => [],
    homeTime: async () => Math.floor(Date.now() / 1000),
    loadRequest: async () => request,
    saveRequest: async (r) => void (request = r),
    alone: (change) => (turn = turn.then(change, change)) as ReturnType<typeof change>,
    nameHere: (typed) => typed,
    signIn: async () => {},
    isOtherKey: (error) => (error as Error).message === "another key",
    replaceKeys: async () => null,
    finishing: () => false,
    push: () => {},
    problem: (message) => new Error(message),
    ...more,
  };
  return { helpers: new Helpers(host), posted, written, lookedSince, entries: () => list };
}
const slots = (n: number) => Array.from({ length: n }, (_, slot) => [slot, null]);

test("two of three are too few once the server's community has another owner", async () => {
  const held = { set: "S", needed: 2, slots: slots(3) };
  // Not known, as while the community isn't here yet, isn't another owner.
  for (const owns of [true, false, null]) {
    const { helpers } = account([set(NAMES.slice(0, 3))], held, { owns });
    await helpers.read();
    expect(helpers.screen()).toMatchObject({ lapsed: owns === false, ended: false });
  }
  const { helpers } = account([set(NAMES)], { set: "S", needed: 3, slots: slots(4) });
  await helpers.read();
  expect(helpers.screen().lapsed).toBe(false);
});

test("a set that ended is told of only once the home says so, and who left it is named", async () => {
  const ended = account([set(NAMES)], {});
  expect(ended.helpers.screen().ended).toBe(false);
  await ended.helpers.read();
  expect(ended.helpers.screen()).toMatchObject({ ended: true, set: null });
  await ended.helpers.handle({ do: "endSeen" });
  expect(ended.helpers.screen().ended).toBe(false);

  const { helpers } = account([set(NAMES)], { set: "S", needed: 3, slots: slots(4) }, { gone: ["Ben"], trouble: { Cho: "runs", Dan: "changed" } });
  await helpers.read();
  expect(helpers.screen().set!.friends.map((f) => f.trouble)).toEqual([null, "gone", "runs", "changed"]);
  // Another device chose anew, and this one's lists don't know it yet.
  const newer = account([set(NAMES)], { set: "T", needed: 3, slots: slots(4) });
  await newer.helpers.read();
  expect(newer.helpers.screen()).toMatchObject({ ended: false, set: { needed: 3 } });
});

test("the friend removed is the one shown, also after another left and once friends were chosen anew", async () => {
  const asked: unknown[] = [];
  const held = { set: "S", needed: 3, slots: [[0, null], [2, null], [3, null]] };
  const { helpers } = account([set(NAMES)], held, {}, {
    account: async (method, _path, body) => (method === "POST" && asked.push(body), Response.json({ drops_at: null, gives_at: null, given: [], ...held })),
  });
  await helpers.read();
  const shown = helpers.screen().set!;
  expect(shown.friends.map((f) => [f.slot, f.name])).toEqual([[0, "Ann"], [2, "Cho"], [3, "Dan"]]);
  await helpers.handle({ do: "drop", set: shown.of, slot: shown.friends[1].slot, recovery: null });
  expect(asked).toMatchObject([{ set: "S", slot: 2 }]);
  held.set = "T";
  await helpers.read();
  await expect(helpers.handle({ do: "drop", set: shown.of, slot: 3, recovery: null })).rejects.toThrow("chosen anew");
  expect(asked).toHaveLength(1);
});

test("a server that a majority of those chosen use is named, and no other", () => {
  const at = (...homes: string[]) => sharedHome(homes.map((home, n) => `f${n}@${home}`));
  expect(at("a.example", "b.example", "a.example", "a.example")).toBe("a.example");
  expect(at("b.example", "a.example", "a.example")).toBe("a.example");
  // Two of four aren't enough to give an account back.
  expect(at("a.example", "a.example", "b.example", "b.example")).toBeNull();
  expect(at("a.example", "a.example", "b.example", "c.example", "d.example")).toBeNull();
  expect(at()).toBeNull();
});

test("nobody runs the server, is unverified or one of three among those chosen", async () => {
  const { helpers } = account([], {}, { trouble: { Dan: "runs" } });
  const choose = (names: string[], alone = false) => helpers.handle({ do: "choose", friends: names.map((n) => n.toLowerCase()), recovery: "", alone });
  await expect(choose(NAMES)).rejects.toThrow("nobody who runs your server");
  await expect(choose(["Ann", "Ben", "Cho"])).rejects.toThrow("at least 4");
  // Ticking the box isn't enough where the community is somebody else's.
  await expect(choose(["Ann", "Ben", "Cho"], true)).rejects.toThrow("at least 4");
  const unknown = account([], {}, { owns: null });
  await expect(unknown.helpers.handle({ do: "choose", friends: NAMES.map((n) => n.toLowerCase()), recovery: "", alone: false })).rejects.toThrow("isn't known yet");
  const own = account([], {}, { owns: true });
  await expect(own.helpers.handle({ do: "choose", friends: ["ann", "ben", "cho"], recovery: "", alone: true })).rejects.toThrow("Enter your recovery key.");
});

/// A yes said `ago`, which Ann and her home heard of at once.
const yes = (ago: number, more: Partial<HelpingEntry> = {}): HelpingEntry => ({
  id: "for:N",
  addedAt: 5,
  friend: "ann",
  address: "ann@x.example",
  name: "Ann",
  set: "S",
  slot: 0,
  request: "R",
  key: "K",
  tie: "T",
  answer: "A",
  yesAt: Date.now() - ago,
  since: Date.now() - ago,
  endsAt: Date.now() - ago + 29 * 86_400_000,
  confirmed: true,
  note: "N",
  toldAt: Date.now() - ago,
  wroteAt: 0,
  sureAt: 0,
  sureOf: [],
  ...more,
});
const OVER = HELP_WAIT_MS + 60_000;

test("a share is asked for only 7 days after this account's own yes, and not once the friend wrote", async () => {
  const early = account([yes(HELP_WAIT_MS - 60_000)], {});
  await early.helpers.tend();
  expect(early.posted).toEqual([]);
  const due = account([yes(HELP_WAIT_MS + 60_000)], {});
  await due.helpers.tend();
  expect(due.posted).toEqual(["/v1/helpers/share"]);

  const wrote = account([yes(HELP_WAIT_MS + 60_000)], {});
  // Older than the yes: nothing new.
  wrote.helpers.wrote("ann", Date.now() - HELP_WAIT_MS - 120_000);
  expect(wrote.helpers.screen().helping[0].doubt).toBe(null);
  wrote.helpers.wrote("ann", Date.now());
  await expect.poll(() => wrote.helpers.screen().helping[0].doubt).toBe("wrote");
  await wrote.helpers.tend();
  expect(wrote.posted).toEqual([]);
  await wrote.helpers.handle({ do: "sure", friend: "ann", of: wrote.helpers.screen().helping[0].doubt! });
  expect(wrote.posted).toEqual(["/v1/helpers/share"]);
});

test("a message or a yes taken back that this device hadn't read keeps the share here", async () => {
  // The app was closed for the week, and Ann wrote.
  const unread = account([yes(OVER)], {}, { chat: true });
  await unread.helpers.tend();
  expect(unread.posted).toEqual([]);
  expect(unread.helpers.screen().helping[0].doubt).toBe("wrote");

  // Taken back on another device.
  const back = account([yes(OVER)], {}, { elsewhere: (list) => list.map((e) => ({ ...e, removedAt: e.addedAt + 1 })) });
  await back.helpers.tend();
  expect(back.posted).toEqual([]);
  // The home doesn't say what the lists hold.
  const unsettled = account([yes(OVER)], {}, { settled: false });
  await unsettled.helpers.tend();
  expect(unsettled.posted).toEqual([]);
});

test("where the chat can't be read, the person who helps is asked first", async () => {
  const given: Given = { chat: null };
  const { helpers, posted } = account([yes(OVER)], {}, given);
  const now = Date.now;
  try {
    await helpers.tend();
    // The server may only be slow.
    expect(helpers.screen().helping[0].doubt).toBe(null);
    Date.now = () => now() + 61_000;
    await helpers.tend();
    expect(helpers.screen().helping[0].doubt).toBe("unread");
    expect(posted).toEqual([]);
    await helpers.handle({ do: "sure", friend: "ann", of: helpers.screen().helping[0].doubt! });
    expect(posted).toEqual(["/v1/helpers/share"]);
    // "Go on" was said of what was known then.
    given.chat = true;
    await helpers.tend();
    expect(posted).toHaveLength(1);
    expect(helpers.screen().helping[0].doubt).toBe("wrote");
  } finally {
    Date.now = now;
  }
});

test("a yes whose answer was lost, or whom nobody could be told of, is made good before the share goes", async () => {
  const given: Given = { answers: (path) => (path.endsWith("/yes") ? null : 403), writes: false };
  const { helpers, posted, written, entries } = account([yes(120_000, { confirmed: false, toldAt: 0 })], {}, given);
  const entry = () => entries()[0] as HelpingEntry;
  // Lost: Ann is told all the same, and the yes stands.
  given.writes = true;
  await helpers.tend();
  expect(written).toEqual(["N"]);
  expect(entry()).toMatchObject({ confirmed: false });
  expect(entry().toldAt).toBeGreaterThan(0);
  given.answers = () => 200;
  await helpers.tend();
  expect(posted).toEqual(["/v1/helpers/yes", "/v1/helpers/yes"]);
  expect(entry().confirmed).toBe(true);
  expect(written).toEqual(["N"]);

  // While the device that said yes does so, no other writes the same.
  const both = account([yes(1000, { toldAt: 0 })], {});
  await both.helpers.tend();
  expect(both.written).toEqual([]);

  // Put back to 0.15.2, the home doesn't know the question.
  const older = account([yes(1000, { confirmed: false })], {}, { answers: () => 405 });
  await older.helpers.tend();
  expect(older.helpers.screen().helping).toHaveLength(1);
  // A clear refusal takes it back.
  const refused = account([yes(1000, { confirmed: false })], {}, { answers: () => 404 });
  await refused.helpers.tend();
  expect(refused.helpers.screen().helping).toEqual([]);

  // Never told: the person who helps is asked, however long ago the yes is.
  const untold = account([yes(OVER, { toldAt: 0 })], {}, { writes: false });
  await untold.helpers.tend();
  expect(untold.posted).toEqual([]);
  expect(untold.helpers.screen().helping[0].doubt).toBe("untold");
  // Told late, Ann has the whole wait from then.
  const late = account([yes(OVER, { toldAt: 0 })], {});
  await late.helpers.tend();
  await late.helpers.tend();
  expect(late.posted).toEqual([]);
  expect(late.helpers.screen().helping[0].givesAt).toBeGreaterThan(Date.now() + HELP_WAIT_MS - 60_000);
});

test("where this device's lists lack something, the person who helps is asked, not left waiting", async () => {
  const { helpers, posted } = account([yes(OVER)], {}, { settled: null });
  const now = Date.now;
  try {
    await helpers.tend();
    expect(helpers.screen().helping[0].doubt).toBe(null);
    Date.now = () => now() + 61_000;
    await helpers.tend();
    expect(helpers.screen().helping[0].doubt).toBe("lists");
    expect(posted).toEqual([]);
    await helpers.handle({ do: "sure", friend: "ann", of: helpers.screen().helping[0].doubt! });
    expect(posted).toEqual(["/v1/helpers/share"]);
  } finally {
    Date.now = now;
  }
});

test("each doubt is asked about by itself: going on with one says nothing of the next", async () => {
  const now = Date.now;
  try {
    for (const first of ["lists", "untold"] as const) {
      Date.now = now;
      const given: Given = { chat: null, ...(first === "lists" ? { settled: null } : { writes: false }) };
      const { helpers, posted } = account([yes(OVER, first === "untold" ? { toldAt: 0 } : {})], {}, given);
      const doubt = () => helpers.screen().helping[0].doubt;
      const later = async (ms: number) => {
        Date.now = () => now() + ms;
        await helpers.tend();
      };
      await later(0);
      await later(61_000);
      expect(doubt()).toBe(first);
      await helpers.handle({ do: "sure", friend: "ann", of: first });
      // The chat can't be read either, and may say that it isn't Ann.
      expect(posted).toEqual([]);
      await later(122_000);
      expect(doubt()).toBe("unread");
      expect(posted).toEqual([]);
      await helpers.handle({ do: "sure", friend: "ann", of: "unread" });
      expect(posted).toEqual(["/v1/helpers/share"]);
      // Read after all.
      given.chat = true;
      await later(123_000);
      expect(doubt()).toBe("wrote");
      expect(posted).toHaveLength(1);
    }
  } finally {
    Date.now = now;
  }
});

test("who said yes to a device that was given the account is named until it is answered", async () => {
  const held = { set: "S", needed: 3, slots: slots(4), given: [{ set: "S", slots: [0, 2, 3] }] };
  const { helpers, entries } = account([set(NAMES)], held);
  await helpers.read();
  expect(helpers.screen().handedBy).toEqual(["Ann", "Cho", "Dan"]);
  // The home forgets it with the recovery key. It's still said of those who
  // can be chosen.
  Object.assign(held, { set: null, slots: [], given: [] });
  await helpers.read();
  expect(helpers.screen().candidates.filter((c) => c.gave).map((c) => c.name)).toEqual(["Ann", "Cho", "Dan"]);
  await helpers.handle({ do: "gaveSeen" });
  expect(helpers.screen()).toMatchObject({ handedBy: [] });
  // Answered, it isn't said again of the same.
  const again = account(entries(), { given: [{ set: "S", slots: [0, 2, 3] }] });
  await again.helpers.read();
  expect(again.helpers.screen().handedBy).toEqual([]);
  // Not on the device that was given it.
  const own = account([set(NAMES)], { given: [{ set: "S", slots: [0] }] }, {}, { finishing: () => true });
  await own.helpers.read();
  expect(own.helpers.screen().handedBy).toEqual([]);
});

const DAY = 86_400_000;
const seedOf = (n: number) => Buffer.alloc(32, n).toString("base64url");
const HOME = "home.example";
/// Mira's set of four friends, made by the app's own core, and a device that
/// asks for the account.
function mira() {
  Object.assign(globalThis, { location: { hostname: HOME } });
  const address = `mira@${HOME}`;
  const recovery = new_recovery_key();
  const identity = public_key_of(seedOf(1));
  const seeds = [2, 3, 4, 5].map(seedOf);
  const made = JSON.parse(helper_set(seedOf(1), address, JSON.stringify(seeds.map(public_key_of)), recovery)) as {
    set: string;
    slots: { answer: string; share: string }[];
    boxes: string;
  };
  return { address, recovery, identity, seeds, made };
}
interface Made {
  token: string;
  key: string;
  tie: string;
  code: string;
  asked: number;
}

test("a friend whose keys changed since is followed at once, not minutes later", async () => {
  const { address, identity, seeds, made } = mira();
  const kept: Made[] = [];
  await account([], {}, {}, { post: async () => Response.json({}), loadRequest: async () => kept.at(-1) ?? null, saveRequest: async (r) => void kept.push(r as Made) }).helpers.handle({ do: "ask", name: "mira" });
  const { token, key, code, asked } = kept[0];
  const id = createHash("sha256").update("moose.v1 helper-request").update(Buffer.from(token, "base64url")).digest("base64url");
  const old = public_key_of(seedOf(8));
  let known = old;
  let follows = 0;
  const looked: string[] = [];
  const mine = helper_token(seeds[1], identity, address);
  const { helpers, entries } = account([], {}, {}, {
    me: () => ({ seed: seeds[1], identity: public_key_of(seeds[1]), address: "ben@home.example" }),
    friends: () => [{ identity: known, address, name: "Mira", addedAt: 1 }],
    follow: async () => void (follows++, (known = identity)),
    async post(_, path, body) {
      if (!path.endsWith("/look")) return Response.json({});
      const { token } = body as { token: string };
      looked.push(token);
      const requests = [{ id, key, asked }];
      return Response.json({ found: token === mine ? { set: made.set, slot: 1, answer: made.slots[1].answer, requests } : null });
    },
  });
  await helpers.handle({ do: "yes", friend: old, code, knows: null });
  expect([follows, looked.length]).toEqual([1, 2]);
  expect(entries().map((e) => (e as HelpingEntry).friend)).toEqual([identity]);
});

test("one bad share, or a recovery key replaced since, leaves room for another friend, over a reload too", async () => {
  const { address, recovery, identity, seeds, made } = mira();
  let kept: string | null = null;
  let said: object = {};
  const signedIn: string[] = [];
  let refuses: string | null = null;
  const device = () =>
    account([], {}, {}, {
      me: () => null,
      post: async () => Response.json({ ended: false, yes: 3, needed: 3, ready_at: 1, given: null, ...said }),
      loadRequest: async () => (kept === null ? null : (JSON.parse(kept) as unknown)),
      saveRequest: async (request) => void (kept = request === null ? null : JSON.stringify(request)),
      async signIn(_, key, __, whose) {
        if (refuses) throw new Error(refuses);
        signedIn.push(key, whose);
      },
    }).helpers;
  await device().handle({ do: "ask", name: "mira" });
  const { tie, key } = JSON.parse(kept!) as Made;
  const share = (slot: number, code = tie) => [slot, helper_pass(seeds[slot], identity, address, made.set, slot, made.slots[slot].share, code, key)];
  const given = (...shares: unknown[]) => ({ given: { set: made.set, shares, boxes: made.boxes } });
  const take = (on = device()) => on.handle({ do: "take", password: "p" });

  // One of three sealed for another code.
  const bad = [share(0), share(1), share(2, seedOf(9))];
  said = given(...bad);
  const first = device();
  // The person isn't asked for a password for that, and is told whose fault
  // it isn't; nor by the same again, here or after a reload.
  for (const on of [first, device()]) expect(await on.handle({ do: "asking" })).toMatchObject({ given: false, failed: true, bad: 1, ended: false, yes: 3 });
  await expect(take(first)).rejects.toThrow("haven't given enough");
  // The fourth adds theirs.
  said = given(...bad, share(3));
  const later = device();
  expect(await later.handle({ do: "asking" })).toMatchObject({ given: true });
  // An answer lost on the way, or a weak password, keeps what was given.
  refuses = "no answer";
  await expect(take(later)).rejects.toThrow("no answer");
  expect(await device().handle({ do: "asking" })).toMatchObject({ given: true });
  // The account has another recovery key: the home says that it is over.
  refuses = "another key";
  const reloaded = device();
  await reloaded.handle({ do: "asking" });
  const before = kept;
  expect(await take(reloaded)).toMatchObject({ failed: true });
  said = { ended: true };
  expect(await reloaded.handle({ do: "asking" })).toMatchObject({ given: false, ended: true });

  kept = before;
  refuses = null;
  const last = device();
  await last.handle({ do: "asking" });
  expect(await take(last)).toMatchObject({ done: true });
  expect(signedIn).toEqual([recovery, identity]);
});

test("the old keys' change isn't offered as unfinished while it is under way, only once it failed", async () => {
  const { identity, address, seeds, made } = mira();
  let kept: unknown = null;
  let said: object = {};
  let back = false;
  const seen: Record<string, boolean> = {};
  const { helpers } = account([], {}, {}, {
    me: () => null,
    post: async () => Response.json({ ended: false, yes: 3, needed: 3, ready_at: 1, given: null, ...said }),
    loadRequest: async () => kept,
    async saveRequest(request) {
      kept = request;
      if (back) seen.forgetting = helpers.screen().finishing;
    },
    async signIn() {
      back = true;
      seen.signedIn = helpers.screen().finishing;
    },
    async replaceKeys() {
      seen.replacing = helpers.screen().finishing;
      throw new Error("no answer");
    },
    finishing: () => back,
  });
  await helpers.handle({ do: "ask", name: "mira" });
  const { tie, key } = kept as Made;
  const shares = [0, 1, 2].map((slot) => [slot, helper_pass(seeds[slot], identity, address, made.set, slot, made.slots[slot].share, tie, key)]);
  said = { given: { set: made.set, shares, boxes: made.boxes } };
  await helpers.handle({ do: "asking" });
  expect(await helpers.handle({ do: "take", password: "p" })).toMatchObject({ done: false, left: null });
  expect(seen).toEqual({ signedIn: false, forgetting: false, replacing: false });
  expect(helpers.screen().finishing).toBe(true);
});

/// A device that asked for Mira's account at `asked` (Unix ms), and the app of
/// Ben, who can help. `shows`: the requests that the home shows Ben instead.
async function asksFor(asked: number, given: Given = {}, shows: (real: Shown) => Shown[] = (real) => [real]) {
  const all = mira();
  const { address, identity, seeds, made } = all;
  const kept: Made[] = [];
  await account([], {}, {}, {
    post: async () => Response.json({}),
    homeTime: async () => Math.floor(asked / 1000),
    loadRequest: async () => kept.at(-1) ?? null,
    saveRequest: async (r) => void kept.push(r as Made),
  }).helpers.handle({ do: "ask", name: "mira" });
  const { token, key, code } = kept[0];
  const id = createHash("sha256").update("moose.v1 helper-request").update(Buffer.from(token, "base64url")).digest("base64url");
  const friend = () =>
    account([], {}, given, {
      me: () => ({ seed: seeds[1], identity: public_key_of(seeds[1]), address: "ben@home.example" }),
      friends: () => [{ identity, address, name: "Mira", addedAt: 1 }],
      async post(_, path) {
        if (!path.endsWith("/look")) return Response.json({});
        const requests = shows({ id, key, asked: kept[0].asked });
        return Response.json({ found: { set: made.set, slot: 1, answer: made.slots[1].answer, requests } });
      },
    });
  return { ...all, code, key, friend };
}
interface Shown {
  id: string;
  key: string;
  asked: number;
}

test("whoever knows the code has nobody help their own device, nor does the home put another there", async () => {
  // Of somebody who overheard the code, or a friend who was told it: listed
  // first, and made at the same time.
  const theirs = { id: seedOf(0), key: public_key_of(seedOf(7)) };
  const both = await asksFor(Date.now(), {}, (real) => [{ ...real, ...theirs }, { ...real, key: theirs.key }, real]);
  const ben = both.friend();
  await ben.helpers.handle({ do: "yes", friend: both.identity, code: both.code, knows: null });
  expect((ben.entries()[0] as HelpingEntry).key).toBe(both.key);

  // The home shows that one alone, or changes one thing of the real one.
  for (const change of [theirs, { id: theirs.id }, { key: theirs.key }, { asked: Math.floor(Date.now() / 1000) - 60 }]) {
    const only = await asksFor(Date.now(), {}, (real) => [{ ...real, ...change }]);
    const { helpers, entries } = only.friend();
    await expect(helpers.handle({ do: "yes", friend: only.identity, code: only.code, knows: null }), JSON.stringify(change)).rejects.toThrow("No device asks with that code");
    expect(entries()).toEqual([]);
  }
  const real = await asksFor(Date.now());
  await expect(real.friend().helpers.handle({ do: "look", friend: real.identity, code: real.code.slice(0, -1) })).rejects.toThrow("6 groups of 4");
});

test("a home that shows a great many requests keeps the friend waiting for a bounded time, and that is said", async () => {
  const many = (n: number, later = -1) => (real: Shown) => [...Array.from({ length: n }, (_, i) => ({ ...real, id: seedOf(i % 250), key: seedOf(i % 249), asked: real.asked + later })), real];
  // The newest first.
  const flooded = await asksFor(Date.now(), {}, many(500));
  await flooded.friend().helpers.handle({ do: "look", friend: flooded.identity, code: flooded.code });
  const hidden = await asksFor(Date.now(), {}, many(500, 1));
  const began = performance.now();
  await expect(hidden.friend().helpers.handle({ do: "look", friend: hidden.identity, code: hidden.code })).rejects.toThrow("didn't look at all of them");
  console.log(`64 requests looked through in ${Math.round(performance.now() - began)} ms`);
});

test("a friend's device whose clock is wrong says so before anything is said", async () => {
  const { friend, identity, code } = await asksFor(Date.now());
  const clock = Date.now;
  try {
    for (const [off, said] of [
      [-10 * DAY, "still to come here"],
      [-11 * 60_000, "still to come here"],
      [25 * DAY, "This code is too old"],
    ] as const) {
      Date.now = () => clock() + off;
      const ben = friend();
      const answer = expect(ben.helpers.handle({ do: "yes", friend: identity, code, knows: null }));
      await answer.rejects.toThrow(said);
      await expect(ben.helpers.handle({ do: "look", friend: identity, code })).rejects.toThrow("set its clock and try again");
      expect(ben.entries()).toEqual([]);
    }
  } finally {
    Date.now = clock;
  }
});

test("nothing the home gets is made of the code's word, and what isn't from friends ends the request after a few times", async () => {
  const { address, identity, seeds, made } = mira();
  let kept: string | null = null;
  let given: object | null = null;
  const sent: [string, Record<string, unknown>][] = [];
  const device = () =>
    account([], {}, {}, {
      me: () => null,
      post: async (_, path, body) => (sent.push([path, body as Record<string, unknown>]), Response.json({ ended: false, yes: 3, needed: 3, ready_at: 1, given })),
      loadRequest: async () => (kept === null ? null : (JSON.parse(kept) as unknown)),
      saveRequest: async (request) => void (kept = request === null ? null : JSON.stringify(request)),
    }).helpers;
  await device().handle({ do: "ask", name: "mira" });
  const { tie, key } = JSON.parse(kept!) as Made;
  const share = (slot: number, by: string, whose = identity) => [slot, helper_pass(seeds[slot], whose, address, made.set, slot, made.slots[slot].share, by, key)];
  const gives = (...shares: unknown[]) => (given = { set: made.set, shares, boxes: made.boxes });
  const asks = () => device().handle({ do: "asking" });
  // Three who were told the code, of whom one knows Mira by another key.
  gives(share(0, tie), share(1, tie), share(2, tie, public_key_of(seedOf(8))));
  expect(await asks()).toMatchObject({ differ: true, bad: 0, failed: true, given: false, ended: false });
  const real = [share(0, tie), share(1, tie), share(2, tie)];
  const wrong = (slot: number, n: number) => share(slot, seedOf(50 + n));
  const five = [0, 1, 2, 3].map((slot) => wrong(slot, slot));
  five.push([4, wrong(3, 4)[1]]);
  const start = kept;
  // Five friends of whom each sends something wrong, one after the other, are
  // as many as there are. The same ones again aren't more.
  for (const parts of [[0], [0, 1], [0, 1, 2], [0, 1, 2, 3], [0, 1, 2, 3, 4], [0, 1, 2], [0, 1, 2, 3]]) {
    gives(...parts.map((slot) => five[slot]));
    expect(await asks(), `${parts}`).toMatchObject({ bad: parts.length, failed: true, given: false, ended: false });
  }
  gives(...real);
  expect(await asks()).toMatchObject({ given: true, ended: false });
  // A home that tries words of its own: alone, or beside a real part that it
  // was passed, which fits each time.
  for (const [beside, last] of [
    [0, 2],
    [1, 3],
    [2, 6],
  ]) {
    kept = start;
    for (let n = 1; n <= last; n++) {
      gives(...real.slice(0, beside), ...[0, 1, 2].slice(beside).map((slot) => wrong(slot, 10 * n + slot)));
      expect(await asks(), `${beside} ${n}`).toMatchObject({ differ: false, bad: 3 - beside, failed: true, given: false, ended: n === last, isFalse: n === last });
    }
    // The right ones come too late.
    gives(...real);
    expect(await asks()).toMatchObject({ given: false, ended: true });
  }
  // Tabs open at once count together, whichever is asked, and also where both
  // are told something at the same time.
  const words = (n: number) => [0, 1, 2].map((slot) => wrong(slot, 10 * n + slot));
  for (const atOnce of [false, true]) {
    kept = start;
    const tabs = [device(), device()];
    given = null;
    for (const tab of tabs) expect(await tab.handle({ do: "asking" })).toMatchObject({ ended: false });
    const told = [0, 1].map((n) => {
      gives(...words(n + 1));
      return given;
    });
    if (atOnce) {
      let n = 0;
      const both = tabs.map((tab) => tab.handle({ do: "asking" }));
      given = { toJSON: () => told[n++] };
      await Promise.all(both);
      expect(n).toBe(2);
    } else {
      for (const [n, tab] of tabs.entries()) {
        given = told[n];
        await tab.handle({ do: "asking" });
      }
    }
    given = null;
    for (const tab of tabs) expect(await tab.handle({ do: "asking" }), `at once: ${atOnce}`).toMatchObject({ isFalse: true, ended: true });
  }
  // One that stops it stops it for the other.
  kept = start;
  const [one, other] = [device(), device()];
  await other.handle({ do: "asking" });
  await one.handle({ do: "forget" });
  expect(await other.handle({ do: "asking" })).toBeNull();
  expect(kept).toBeNull();

  // The device's words, which are drawn before the code is made; none of it
  // changes whether a word was right.
  expect(new Set(sent.map(([path, body]) => `${path} ${Object.keys(body).sort().join(" ")}`))).toEqual(new Set(["/v1/helpers/ask asked key name token"]));
  expect(new Set(sent.map(([, body]) => JSON.stringify(body))).size).toBe(1);
  // And a friend's: one part is as long as any other.
  expect(new Set([0, 1, 2].map((slot) => (share(slot, seedOf(slot))[1] as string).length)).size).toBe(1);
});

test("what a friend wrote counts since they asked, also where it couldn't be read at first", async () => {
  const asked = Date.now() - 2 * DAY;
  const given: Given = { chat: null };
  const { address, identity, seeds, made, code, friend } = await asksFor(asked, given);
  const ben = friend();
  // Unread is said so, and isn't "they didn't write".
  const said = (await ben.helpers.handle({ do: "look", friend: identity, code })) as { wrote: boolean | null; at: number };
  expect(said.wrote).toBe(null);
  await ben.helpers.handle({ do: "yes", friend: identity, code, knows: null });
  const entry = () => ben.entries()[0] as HelpingEntry;
  expect(entry().answer).toBe(helper_answer(seeds[1], address, made.set, 1, made.slots[1].answer));
  expect(Math.abs(entry().since - asked)).toBeLessThan(1000);
  // What comes in late, from between the asking and the yes.
  ben.helpers.wrote(identity, Date.now() - DAY);
  await expect.poll(() => ben.helpers.screen().helping[0].doubt).toBe("wrote");
  // And what is looked for before the share goes.
  const now = Date.now;
  try {
    const again = friend();
    given.chat = false;
    await again.helpers.handle({ do: "yes", friend: identity, code, knows: null });
    Date.now = () => now() + OVER;
    await again.helpers.tend();
    expect(Math.abs(again.lookedSince.at(-1)! - asked)).toBeLessThan(1000);
  } finally {
    Date.now = now;
  }
  // Known then, and helped all the same: only what comes after counts.
  const knew = friend();
  const at = Date.now();
  await knew.helpers.handle({ do: "yes", friend: identity, code, knows: at });
  expect((knew.entries()[0] as HelpingEntry).since).toBe(at);
  // Too late to finish: said before anybody waits for it.
  const old = await asksFor(Date.now() - 23 * DAY - 60_000);
  await expect(old.friend().helpers.handle({ do: "yes", friend: old.identity, code: old.code, knows: null })).rejects.toThrow("This code is too old");
});

test("a request stands while the home doesn't answer, and is gone once the account is here", async () => {
  mira();
  let kept: string | null = null;
  let status = 503;
  let answers: (() => number) | null = null;
  const clock = Date.now;
  const device = (me = false) =>
    account([], {}, {}, {
      ...(me ? {} : { me: () => null }),
      post: async () => (status === 0 ? Promise.reject(new Error("no way there")) : Response.json({ ended: false, yes: 2, needed: 3, ready_at: 1, given: null }, { status: answers?.() ?? status })),
      refusal: async (response) => {
        if (!response.ok) throw new Error(`refused ${response.status}`);
      },
      homeTime: async () => Math.floor(clock() / 1000),
      loadRequest: async () => (kept === null ? null : (JSON.parse(kept) as unknown)),
      saveRequest: async (request) => void (kept = request === null ? null : JSON.stringify(request)),
    }).helpers;
  // One the home never took is none.
  await expect(device().handle({ do: "ask", name: "mira" })).rejects.toThrow("refused 503");
  expect(kept).toBeNull();
  status = 200;
  const { code } = (await device().handle({ do: "ask", name: "mira" })) as { code: string };
  for (const [now, trouble] of [
    [0, "no way there"],
    [429, "refused 429"],
    [200, null],
  ] as const) {
    status = now;
    expect(await device().handle({ do: "asking" })).toMatchObject({ code, trouble, ended: false, given: false });
    // Friends said yes to this code: no other is made in its place.
    expect(await device().handle({ do: "ask", name: "mira" })).toMatchObject({ code });
  }
  // Nor does the home stretch it: this device knows when the 30 days are over.
  const [now, before] = [Date.now, kept];
  try {
    Date.now = () => now() + 29 * DAY;
    expect(await device().handle({ do: "asking" })).toMatchObject({ ended: false });
    Date.now = () => now() + 31 * DAY;
    expect(await device().handle({ do: "asking" })).toMatchObject({ code, ended: true });
  } finally {
    Date.now = now;
    kept = before;
  }
  await device(true).read();
  expect(kept).toBeNull();
  // Two tabs ask at once: the home takes it from one, and the other gets no
  // answer. The code that is shown stays.
  let posts = 0;
  answers = () => (posts++ === 0 ? 200 : 503);
  const both = (await Promise.all([device(), device()].map((tab) => tab.handle({ do: "ask", name: "mira" })))) as { code: string }[];
  expect(posts).toBe(2);
  answers = null;
  expect(both[1].code).toBe(both[0].code);
  expect(await device().handle({ do: "asking" })).toMatchObject({ code: both[0].code, trouble: null });
  await device().handle({ do: "forget" });
  // Made while this device's clock was 40 days behind, which is set right
  // later: it isn't over then.
  try {
    Date.now = () => now() - 40 * DAY;
    const behind = device();
    await behind.handle({ do: "ask", name: "mira" });
    Date.now = now;
    expect(await behind.handle({ do: "asking" })).toMatchObject({ ended: false });
  } finally {
    Date.now = now;
  }
});

test("neither the home nor whoever asks makes a request younger than the yes", async () => {
  const now = Math.floor(Date.now() / 1000);
  // The home alone: the code doesn't fit any more.
  const moved = await asksFor(Date.now(), {}, (real) => [{ ...real, asked: now + 5 * 60 }]);
  await expect(moved.friend().helpers.handle({ do: "look", friend: moved.identity, code: moved.code })).rejects.toThrow("No device asks with that code");
  // With whoever holds the device, it does.
  const given: Given = {};
  const { friend, identity, code } = await asksFor(Date.now() + 9 * 60_000, given);
  const ben = friend();
  await ben.helpers.handle({ do: "look", friend: identity, code });
  expect(ben.lookedSince[0]).toBeLessThanOrEqual(Date.now());
  await ben.helpers.handle({ do: "yes", friend: identity, code, knows: null });
  const entry = ben.entries()[0] as HelpingEntry;
  expect(entry.since).toBeLessThanOrEqual(entry.yesAt);
  expect(entry.endsAt).toBeLessThanOrEqual(entry.yesAt + 30 * DAY);
  // "That isn't me" counts from the yes on.
  ben.helpers.wrote(identity, Date.now() + 1000);
  const clock = Date.now;
  try {
    Date.now = () => clock() + 2000;
    ben.helpers.wrote(identity, Date.now());
    await expect.poll(() => ben.helpers.screen().helping[0].doubt).toBe("wrote");
    given.chat = true;
    Date.now = () => clock() + OVER;
    await ben.helpers.tend();
    expect(ben.posted).toEqual([]);
  } finally {
    Date.now = clock;
  }
});

test("a yes taken back on the phone stays taken back, whatever a laptop that slept does", async () => {
  // The laptop has something left to do for it, and a clock that is ahead.
  for (const left of [{ confirmed: false }, { toldAt: 0 }]) {
    const laptop = account([yes(120_000, left)], {}, { answers: () => 200, elsewhere: (list) => list.map((e) => ({ ...e, removedAt: e.addedAt + 1 })) });
    await laptop.helpers.tend();
    expect([laptop.posted, laptop.written]).toEqual([[], []]);
    expect(laptop.helpers.screen().helping).toEqual([]);
  }
  // It wrote in the entry before it heard, and later than the phone did.
  const wrote = account([yes(OVER, { addedAt: 900, removedAt: 7 })], {}, { answers: () => 200 });
  expect(wrote.helpers.screen().helping).toEqual([]);
  await wrote.helpers.tend();
  expect(wrote.posted).toEqual([]);

  // Said again, it is another yes, and taking it back takes back both.
  const { friend, identity, code } = await asksFor(Date.now());
  const ben = friend();
  await ben.helpers.handle({ do: "yes", friend: identity, code, knows: null });
  await ben.helpers.handle({ do: "yes", friend: identity, code, knows: null });
  expect(ben.entries().map((e) => !!e.removedAt)).toEqual([true, false]);
  await ben.helpers.handle({ do: "no", friend: identity });
  expect(ben.helpers.screen().helping).toEqual([]);
});

test("a home that runs an older version for a while takes no yes back", async () => {
  const older = (status: number) => async () => new Response("Not here", { status });
  for (const status of [404, 405, 400, 401]) {
    const { helpers, entries } = account([yes(120_000, { confirmed: false })], {}, {}, { post: older(status) });
    await helpers.tend();
    expect(helpers.screen().helping, `${status}`).toHaveLength(1);
    expect(entries()[0]).toMatchObject({ confirmed: false });
    const due = account([yes(OVER)], {}, {}, { post: older(status) });
    await due.helpers.tend();
    expect(due.helpers.screen().helping, `${status}`).toHaveLength(1);
  }
  // Its own word does.
  const over = account([yes(OVER)], {}, { answers: () => 404 });
  await over.helpers.tend();
  expect(over.helpers.screen().helping).toEqual([]);
});

test("a device whose clock is wrong asks by the home's", async () => {
  mira();
  const sent: number[] = [];
  const at = Math.floor(Date.now() / 1000);
  const clock = Date.now;
  try {
    for (const off of [-40 * DAY, -5 * 60_000, 3 * DAY]) {
      Date.now = () => clock() + off;
      await account([], {}, {}, { homeTime: async () => at, post: async (_, __, body) => (sent.push((body as Made).asked), Response.json({})) }).helpers.handle({ do: "ask", name: "mira" });
    }
  } finally {
    Date.now = clock;
  }
  expect(sent).toEqual([at, at, at]);
});
