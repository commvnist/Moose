// Two sources that name different keys for one person: what is told, when, and
// to whom. Whether the keys themselves are one person's is the engine's to say
// (crates/core identity/held.rs); a small stand-in says it here.

import { expect, test } from "@playwright/test";
import { type Claim, type Compared, type HeldKey, KeyChecks, type KeyDoubt, type Pin } from "../src/keyChecks";

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const held = (key: string, recovery = "R"): HeldKey => ({ key, recovery, changes: [] });

/// Statements are "old>new:recovery" here.
function compare(a: HeldKey, b: HeldKey, statements: string[], none: string[]): Compared {
  const walk = (from: HeldKey, to: HeldKey) => {
    let key = from.key;
    for (let i = 0; i < 8 && key !== to.key; i++) {
      const next = statements.find((s) => s.startsWith(`${key}>`) && s.endsWith(`:${from.recovery}`));
      if (!next) return none.includes(key) || statements.some((s) => s.startsWith(`${key}>`)) ? null : key;
      key = next.split(">")[1].split(":")[0];
    }
    return true;
  };
  if (a.key === b.key && a.recovery === b.recovery) return { is: "same" };
  const [on, back] = [walk(a, b), walk(b, a)];
  if (on === true) return { is: "moved" };
  if (back === true && a.recovery === b.recovery) return { is: "same" };
  const keys = [on, back].filter((k): k is string => typeof k === "string");
  return keys.length > 0 ? { is: "unsettled", keys } : { is: "differs" };
}

/// A device: its friends, what the homes answer, and what it keeps.
function device(pins: Pin[] = [{ identity: "K", address: "ada@a.example", name: "Ada", held: held("K") }]) {
  const at = {
    now: 1_000_000_000_000,
    pins,
    kept: [] as KeyDoubt[],
    statements: new Map<string, string>(),
    answers: new Map<string, HeldKey>([["ada@a.example", held("K")]]),
    down: false,
    asked: 0,
    open: () => at.kept.filter((d) => d.shown && !d.done),
  };
  const checks = new KeyChecks({
    now: () => at.now,
    compare,
    async statement(_domain, key) {
      at.asked++;
      if (at.down) throw new Error("down");
      return at.statements.get(key) ?? null;
    },
    async answer(address) {
      const answer = at.answers.get(address);
      if (at.down || !answer) throw new Error("down");
      return { held: answer };
    },
    pins: () => at.pins,
    learnt: (identity, known) => (at.pins = at.pins.map((p) => (p.identity === identity ? { ...p, held: known } : p))),
    doubts: () => at.kept,
    keep: (doubts) => (at.kept = doubts),
  });
  return { at, checks };
}

const claim = (key: string, more: Partial<Claim> = {}): Claim => ({
  ...{ member: `m-${key}`, address: "ada@a.example", name: "Ada", held: held(key, `R-${key}`), place: "book", root: "book", placeName: "Book club" },
  ...more,
});

test("another key than a friend's is told of once, and an honest change never", async () => {
  const { at, checks } = device();
  await checks.look("ada@a.example", held("K"), { kind: "home" });
  at.statements.set("K", "K>K2:R");
  await checks.look("ada@a.example", held("K2"), { kind: "home" });
  await checks.claims([claim("K2", { held: held("K2") })]);
  expect(at.kept).toEqual([]);

  // One their own recovery key signed is no word of the friend's.
  at.statements.set("K", "K>X:R-X");
  await checks.claims([claim("X")]);
  expect(at.open()).toMatchObject([{ address: "ada@a.example", held: held("K"), from: { kind: "place", placeName: "Book club" } }]);
  checks.done("ada@a.example");
  await checks.claims([claim("X")]);
  expect(at.open()).toEqual([]);
});

test("a home's answer counts only when it is read again past the cache", async () => {
  const { at, checks } = device();
  at.statements.set("K", "K>K2:R");
  at.pins = [{ identity: "K2", address: "ada@a.example", name: "Ada", held: held("K2") }];
  // The one before the change, kept by the browser, whose statement is lost.
  at.statements.clear();
  at.answers.set("ada@a.example", held("K2"));
  await checks.look("ada@a.example", held("K"), { kind: "home" });
  expect(at.kept).toEqual([]);
  at.answers.set("ada@a.example", held("X", "R-X"));
  await checks.look("ada@a.example", held("X", "R-X"), { kind: "home" });
  expect(at.open()).toHaveLength(1);
});

test("a home that gives no answer is told of after three days, by a try made then", async () => {
  const { at, checks } = device();
  at.down = true;
  await checks.claims([claim("X")]);
  expect(at.open()).toEqual([]);
  at.now += DAY;
  await checks.claims([claim("X")]);
  expect(at.open()).toEqual([]);
  // Four days without a look, and then the home answers: honest after all.
  at.now += 4 * DAY;
  at.down = false;
  at.statements.set("K", "K>X:R");
  await checks.claims([claim("X", { held: held("X") })]);
  expect(at.open()).toEqual([]);

  const other = device();
  other.at.down = true;
  await other.checks.claims([claim("X")]);
  other.at.now += 3 * DAY;
  expect(other.at.open()).toEqual([]);
  await other.checks.claims([claim("X")]);
  expect(other.at.open()).toHaveLength(1);
});

test("a friend from before learns the recovery key from an answer that names their key, and is in no doubt until then", async () => {
  const { at, checks } = device([{ identity: "K", address: "ada@a.example", name: "Ada" }]);
  at.answers.set("ada@a.example", held("K2"));
  await checks.claims([claim("X")]);
  expect(at.kept).toEqual([]);
  at.now += 2 * HOUR;
  at.answers.set("ada@a.example", held("K"));
  await checks.claims([claim("X")]);
  expect(at.pins[0].held).toEqual(held("K"));
  expect(at.open()).toHaveLength(1);
});

test("one notice stands for an address, and one member causes three at most", async () => {
  const people = [0, 1, 2, 3, 4].map((n) => ({ identity: `K${n}`, address: `p${n}@a.example`, name: `P${n}`, held: held(`K${n}`) }));
  const { at, checks } = device(people);
  await checks.claims(["X", "Y", "Z"].map((key) => claim(key, { address: "p0@a.example" })));
  expect(at.open()).toHaveLength(1);
  // The same member takes on one friend's address after another.
  at.kept = [];
  await checks.claims(people.map((p, n) => claim(`X${n}`, { address: p.address, member: "m" })));
  expect(at.open()).toHaveLength(3);
  // Answered, the same one changing keys again asks nothing new.
  checks.done("p0@a.example");
  await checks.claims([claim("X9", { address: "p0@a.example", member: "m" })]);
  expect(at.open().map((d) => d.address)).not.toContain("p0@a.example");
});

test("friends are told, again until it is on its way, and false claims don't use up a real one's", async () => {
  const people = Array.from({ length: 9 }, (_, n) => ({ identity: `K${n}`, address: `p${n}@a.example`, name: `P${n}`, held: held(`K${n}`) }));
  const { checks } = device(people);
  // The flood: members of one place, each claiming three.
  await checks.claims([0, 1, 2].map((n) => claim(`X${n}`, { address: `p${n}@a.example`, member: "flood" })));
  await checks.claims([claim("Y", { address: "p8@a.example", member: "real" })]);
  const told: string[] = [];
  let online = false;
  const pass = () =>
    checks.tell(
      () => ["f1", "f2", "f3"],
      (friend, { address }) => online && !!told.push(`${friend} ${address}`),
    );
  pass();
  expect(told).toEqual([]);
  online = true;
  pass();
  expect(told.filter((t) => !t.endsWith("p8@a.example"))).toHaveLength(5);
  expect(told.filter((t) => t.endsWith("p8@a.example"))).toHaveLength(3);
  pass();
  expect(told).toHaveLength(8);
});

test("a friend's word is looked at here, changes nothing, and is asked about once", async () => {
  const { at, checks } = device([]);
  const ben = { identity: "BEN", name: "Ben" };
  // The change he hasn't heard of.
  at.statements.set("K", "K>K2:R");
  expect(await checks.told(ben, held("K"), claim("K2", { held: held("K2") }))).toBe(true);
  expect(at.kept).toEqual([]);
  at.down = true;
  expect(await checks.told(ben, held("Q"), claim("X"))).toBe(false);
  at.down = false;
  expect(await checks.told(ben, held("Q"), claim("X"))).toBe(true);
  expect(at.open()).toMatchObject([{ from: { kind: "friend", friendName: "Ben" } }]);
  checks.done("ada@a.example");
  expect(await checks.told(ben, held("Q2"), claim("X"))).toBe(true);
  expect(at.open()).toEqual([]);
  expect(at.pins).toEqual([]);
});

test("adding someone stops where a place shows another key, and going on is asked once", async () => {
  const { at, checks } = device([]);
  expect(await checks.against("ada@a.example", held("K"), [claim("K", { held: held("K") })])).toBeNull();
  const against = (await checks.against("ada@a.example", held("K"), [claim("X")]))!;
  expect(against).toMatchObject({ sure: true, shows: "someone called Ada in Book club shows" });
  checks.goneOn({ address: "ada@a.example", name: "Ada", held: held("K") }, against);
  at.pins = [{ identity: "K", address: "ada@a.example", name: "Ada", held: held("K") }];
  await checks.claims([claim("X")]);
  expect(at.open()).toEqual([]);
  at.down = true;
  expect(await checks.against("ada@a.example", held("K"), [claim("Z")])).toMatchObject({ sure: false });
});

test("a friend is followed to a new key only where their recovery key signed for it", async () => {
  const { at, checks } = device();
  const pin = { ...at.pins[0], held: held("K") };
  at.statements.set("K", "K>K2:R");
  expect(await checks.followable(pin, held("K2"))).toBe(true);
  at.statements.set("K", "K>X:R-X");
  expect(await checks.followable(pin, held("X", "R-X"))).toBe(false);
  expect(at.open()).toHaveLength(1);
});
