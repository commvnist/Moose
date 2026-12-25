// What the app says of the friends who can give an account back, and when it
// passes on what this account has for one: with a home that says what the test
// has it say.

import { expect, test } from "@playwright/test";
import { Helpers, HELP_WAIT_MS, type ChosenEntry, type HelperEntry, type HelpersHost, type HelperTrouble, type HelpingEntry } from "../src/helpers";
import type { FriendEntry } from "../src/store";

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
  unsettled?: boolean;
}
function account(list: HelperEntry[], held: object, given: Given = {}) {
  const posted: string[] = [];
  const written: string[] = [];
  const host: HelpersHost = {
    me: () => ({ seed: "", identity: "me", address: "me@home.example" }),
    list: () => list,
    async mark(id, on, fields) {
      const before = list.find((e) => e.id === id);
      const entry = { ...before, ...fields, id, ...(on ? { addedAt: (before?.addedAt ?? 0) + 10 } : { removedAt: (before?.addedAt ?? 0) + 1 }) } as HelperEntry;
      list = [...list.filter((e) => e !== before), entry];
    },
    account: async () => Response.json({ set: null, needed: 0, slots: [], drops_at: null, gives_at: null, ...held }),
    refusal: async () => {},
    async post(_, path) {
      posted.push(path);
      const status = given.answers ? given.answers(path) : 403;
      if (status === null) throw new Error("no answer");
      return new Response("{}", { status });
    },
    order: () => "",
    unsaved: () => null,
    friends: () => NAMES.filter((n) => !given.gone?.includes(n)).map(friend),
    trouble: (f) => given.trouble?.[f.name] ?? null,
    ownServer: () => (given.owns === undefined ? false : given.owns),
    async settled() {
      if (given.elsewhere) list = given.elsewhere(list);
      return !given.unsettled;
    },
    wroteSince: async () => (given.chat === undefined ? false : given.chat),
    async write(_, __, key) {
      if (given.writes === false) return false;
      written.push(key);
      return true;
    },
    notices: () => [],
    loadRequest: async () => null,
    saveRequest: async () => {},
    nameHere: (typed) => typed,
    signIn: async () => {},
    replaceKeys: async () => null,
    finishing: () => false,
    push: () => {},
    problem: (message) => new Error(message),
  };
  return { helpers: new Helpers(host), posted, written, entries: () => list };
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
  id: "for:ann",
  addedAt: 5,
  address: "ann@x.example",
  name: "Ann",
  set: "S",
  slot: 0,
  request: "R",
  key: "K",
  tie: "T",
  answer: "A",
  yesAt: Date.now() - ago,
  confirmed: true,
  note: "N",
  toldAt: Date.now() - ago,
  wroteAt: 0,
  sureAt: 0,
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
  await wrote.helpers.handle({ do: "sure", friend: "ann" });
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
  const unsettled = account([yes(OVER)], {}, { unsettled: true });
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
    await helpers.handle({ do: "sure", friend: "ann" });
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
  const { helpers, posted, written, entries } = account([yes(1000, { confirmed: false, toldAt: 0 })], {}, given);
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
