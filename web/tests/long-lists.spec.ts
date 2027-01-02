// Lists of thousands: the groups of a member list and the runs they are drawn
// in, after any change the same as if they were made anew.

import { expect, test } from "@playwright/test";
import { Grouped, Named, type Listed } from "../src/memberGroups";
import type { Member, Role } from "../src/shared/protocol";
import { LONGEST, newStood, put, putIn, runAt, runsOf, type RunOf } from "../src/ui/runs";
import { shownName } from "../src/shared/names";
import { chance } from "./nasty";

const who = (n: number) => n.toString(16).padStart(64, "0");
const role = (id: number, hoist: boolean): Role => ({ id, name: `role ${id}`, color: 0, permissions: 0, everyone: false, hoist, mentionable: false }) as Role;
const ROLES = [role(1, true), role(2, false), role(3, true)];
// Few names, so that many share one.
const member = (n: number, next: () => number): Member =>
  ({ id: who(n), name: `Name ${Math.floor(next() * 40)}`, nickname: "", address: "", owner: n === 3, online: next() < 0.4, roles: ROLES.filter(() => next() < 0.1).map((r) => r.id) }) as unknown as Member;
const here = (m: Member) => m.online;

/// What a list says of its members, by hand.
function plainly({ members, roles, viewers }: Listed): Record<string, string[]> {
  const out: Record<string, Member[]> = {};
  for (const m of members) {
    if (viewers && !viewers.includes(m.id)) continue;
    const top = roles.find((r) => r.hoist && m.roles.includes(r.id));
    (out[!m.online ? "offline" : top ? `r${top.id}` : "online"] ??= []).push(m);
  }
  return Object.fromEntries(Object.entries(out).map(([key, list]) => [key, list.sort((a, b) => Number(b.owner) - Number(a.owner) || shownName(a).localeCompare(shownName(b))).map(shownName)]));
}

/// Whether the runs follow one another, each with a key of its own, and hold
/// so many rows.
function sound<T>(runs: RunOf<T>[], count: number): boolean {
  let from = 0;
  const each = runs.every((r, i) => {
    const right = r.from === from && r.items.length > 0 && runAt(runs, from) === i && runAt(runs, from + r.items.length - 1) === i;
    from += r.items.length;
    return right;
  });
  return each && from === count && new Set(runs.map((r) => r.key)).size === runs.length;
}

test("after any change the member list says the same as one made anew", () => {
  const seed = 7;
  const next = chance(seed);
  for (let round = 0; round < 12; round++) {
    let members = Array.from({ length: 30 + Math.floor(next() * 400) }, (_, i) => member(i, next));
    const viewers = round % 3 === 2 ? members.filter(() => next() < 0.7).map((m) => m.id) : null;
    const grouped = new Grouped();
    for (let step = 0; step < 120; step++) {
      const how = next();
      if (how < 0.05) members = members.filter(() => next() > 0.02);
      else if (how < 0.1) members = [...members, member(1000 + round * 1000 + step, next)];
      else
        for (let i = 0; i <= next() * 3; i++) {
          const at = Math.floor(next() * members.length);
          const change = next() < 0.7 ? { online: !members[at].online } : next() < 0.5 ? { nickname: `Name ${Math.floor(next() * 40)}` } : { roles: [1 + Math.floor(next() * 3)] };
          members = members.with(at, { ...members[at], ...change });
        }
      const listed: Listed = { members, roles: ROLES, viewers, here };
      const groups = grouped.of(listed);
      const said = Object.fromEntries(groups.map((g) => [g.key, g.runs.flatMap((r) => r.items.map(shownName))]));
      expect(said, `seed ${seed}, round ${round}, step ${step}`).toEqual(plainly(listed));
      const now = new Set(members);
      expect(groups.every((g) => sound(g.runs, g.count) && g.runs.every((r) => r.items.every((m) => now.has(m))))).toBe(true);
    }
  }
});

test("somebody who comes online moves nobody else to another run, and leaves the other runs as they are", () => {
  const next = chance(3);
  const members = Array.from({ length: 5000 }, (_, i) => ({ ...member(i, next), roles: [] }));
  const grouped = new Grouped();
  const runs = (list: Member[]) => grouped.of({ members: list, roles: ROLES, viewers: null, here }).flatMap((g) => g.runs.map((r) => ({ ...r, of: g.key })));
  const before = runs(members);
  const at = members.findIndex((m) => !m.online);
  const after = runs(members.with(at, { ...members[at], online: true }));
  const stood = new Map(before.flatMap((r) => r.items.map((m) => [m.id, r.key] as const)));
  expect(after.flatMap((r) => r.items.filter((m) => m.id !== members[at].id && stood.get(m.id) !== r.key))).toEqual([]);
  const same = new Set(before.map((r) => r.items));
  expect(after.filter((r) => !same.has(r.items)).length).toBeLessThanOrEqual(2);
});

test("thousands who come online one by one leave no run long", () => {
  const next = chance(5);
  let members = Array.from({ length: 3000 }, (_, i) => ({ ...member(i, next), roles: [], online: false }));
  const grouped = new Grouped();
  let longest = 0;
  for (let i = 0; i < members.length; i++) {
    members = members.with(i, { ...members[i], online: true });
    const online = grouped.of({ members, roles: ROLES, viewers: null, here }).find((g) => g.key === "online")!;
    longest = Math.max(longest, ...online.runs.map((r) => r.items.length));
  }
  expect(longest).toBeLessThanOrEqual(LONGEST);
});

test("a change asks as little after thousands of others as at first", () => {
  const next = chance(9);
  let looked = 0;
  // Each time a member is looked at by name counts, whoever looks.
  const counted = (n: number, online: boolean): Member => {
    const m = { ...member(n, next), online, roles: [] };
    const name = `Name ${n % 40}`;
    return Object.defineProperty(m, "name", { enumerable: true, get: () => (looked++, name) });
  };
  let members = Array.from({ length: 4000 }, (_, i) => counted(i, false));
  const grouped = new Grouped();
  const named = new Named();
  const given = named.of(members);
  grouped.of({ members, roles: ROLES, viewers: null, here });
  let kept = true;
  const costs = Array.from({ length: 4000 }, (_, i) => {
    members = members.with(i, counted(i, true));
    looked = 0;
    kept &&= named.of(members) === given;
    const runs = grouped.of({ members, roles: ROLES, viewers: null, here }).length;
    return looked + runs;
  });
  expect(kept).toBe(true);
  // Finding a place among thousands takes a few looks more than among none.
  expect(Math.max(...costs)).toBeLessThan(120);
});

test("a row put in and taken out leaves runs that hold together", () => {
  const next = chance(11);
  const idOf = (n: number) => who(n);
  const stood = newStood();
  let items = Array.from({ length: 200 }, (_, i) => i);
  let runs = runsOf(items, idOf, stood);
  for (let i = 0; i < 2000; i++) {
    const at = Math.floor(next() * (items.length + 1));
    if (next() < 0.55 && at < items.length) {
      items = items.toSpliced(at, 1);
      runs = put(runs, at);
    } else {
      const n = next() < 0.5 ? 1000 + i : (Array.from({ length: 200 }, (_, k) => k).find((k) => !items.includes(k)) ?? 1000 + i);
      items = items.toSpliced(at, 0, n);
      runs = putIn(runs, at, n, idOf, stood);
    }
    const held = runs.flatMap((r) => r.items);
    expect(sound(runs, items.length) && held.every((n, k) => n === items[k]), `step ${i}`).toBe(true);
  }
});
