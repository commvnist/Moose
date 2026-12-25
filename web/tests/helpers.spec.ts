// What the app says of the friends who can give an account back, and when it
// passes on what this account has for one: with a home that says what the test
// has it say.

import { expect, test } from "@playwright/test";
import { Helpers, HELP_WAIT_MS, type ChosenEntry, type HelperEntry, type HelpersHost, type HelperTrouble, type HelpingEntry } from "../src/helpers";
import type { FriendEntry } from "../src/store";

const NAMES = ["Ann", "Ben", "Cho", "Dan"];
const friend = (name: string): FriendEntry => ({ identity: name.toLowerCase(), address: `${name.toLowerCase()}@x.example`, name, addedAt: 1 });
const set = (names: string[]): ChosenEntry => ({ id: "set", addedAt: 2, set: "S", friends: names.map(friend) });

function account(list: HelperEntry[], held: object, given: { trouble?: Record<string, HelperTrouble>; owns?: boolean; gone?: string[] } = {}) {
  const posted: string[] = [];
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
      return new Response("{}", { status: 403 });
    },
    order: () => "",
    unsaved: () => null,
    friends: () => NAMES.filter((n) => !given.gone?.includes(n)).map(friend),
    trouble: (f) => given.trouble?.[f.name] ?? null,
    ownServer: () => given.owns ?? false,
    wroteSince: async () => false,
    write: async () => true,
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
  return { helpers: new Helpers(host), posted, entries: () => list };
}
const slots = (n: number) => Array.from({ length: n }, (_, slot) => [slot, null]);

test("two of three are too few once the server's community has another owner", async () => {
  const held = { set: "S", needed: 2, slots: slots(3) };
  for (const owns of [true, false]) {
    const { helpers } = account([set(NAMES.slice(0, 3))], held, { owns });
    await helpers.read();
    expect(helpers.screen()).toMatchObject({ lapsed: !owns, ended: false });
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
  const own = account([], {}, { owns: true });
  await expect(own.helpers.handle({ do: "choose", friends: ["ann", "ben", "cho"], recovery: "", alone: true })).rejects.toThrow("Enter your recovery key.");
});

test("a share is asked for only 7 days after this account's own yes, and not once the friend wrote", async () => {
  const yes = (ago: number): HelpingEntry => ({
    id: "for:ann",
    addedAt: 5,
    address: "ann@x.example",
    name: "Ann",
    set: "S",
    slot: 0,
    request: "R",
    key: "K",
    answer: "A",
    yesAt: Date.now() - ago,
    wroteAt: 0,
    sure: false,
  });
  const early = account([yes(HELP_WAIT_MS - 60_000)], {});
  await early.helpers.tend();
  expect(early.posted).toEqual([]);
  const due = account([yes(HELP_WAIT_MS + 60_000)], {});
  await due.helpers.tend();
  expect(due.posted).toEqual(["/v1/helpers/share"]);

  const wrote = account([yes(HELP_WAIT_MS + 60_000)], {});
  // Older than the yes: nothing new.
  wrote.helpers.wrote("ann", Date.now() - HELP_WAIT_MS - 120_000);
  expect(wrote.helpers.screen().helping[0].wrote).toBe(false);
  wrote.helpers.wrote("ann", Date.now());
  await expect.poll(() => wrote.helpers.screen().helping[0].wrote).toBe(true);
  await wrote.helpers.tend();
  expect(wrote.posted).toEqual([]);
  await wrote.helpers.handle({ do: "sure", friend: "ann" });
  expect(wrote.posted).toEqual(["/v1/helpers/share"]);
});
