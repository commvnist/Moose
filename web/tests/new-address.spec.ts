// What goes with an account whose server moves to another address: the keys in
// its vault, and the lists that name the server.

import { expect, test } from "@playwright/test";
import { carriedWith, inheriting, placeFrom, type Carried } from "../src/shared/carried";
import { listAt, vaultAt } from "../src/shared/rehost";

const keys = (...epochs: number[]) => Object.fromEntries(epochs.map((e) => [String(e), `key ${e}`]));

test("the keys for a new address are those of all the account's devices, and only of the same place", () => {
  const phone = placeFrom("root", JSON.stringify({ 1: [{ epoch: 3, key: "key 3", vouched_by: [], unchecked: false }], 2: [] }), `["names"]`);
  expect(phone).toEqual({ root: "root", names: ["names"], keys: { 1: keys(3) } });
  const first = carriedWith(null, { "": phone })!;
  expect(carriedWith(first, { "": phone })).toBeNull();

  const laptop = { root: "root", names: ["older", "names"], keys: { 1: { ...keys(2), 3: "another" }, 4: keys(1) } };
  const both = carriedWith(first, { "": laptop, 7: laptop })!;
  expect(both.places[""]).toEqual({ root: "root", names: ["names", "older"], keys: { 1: keys(2, 3), 4: keys(1) } });
  expect(carriedWith(both, { "": phone })).toBeNull();

  expect(JSON.parse(inheriting(both, "", "root").inherit!)).toEqual(both.places[""].keys);
  expect(inheriting(both, "", "founded anew")).toEqual({});
  expect(inheriting(both, "8", "root")).toEqual({});
  expect(inheriting(null, "", "root")).toEqual({});
  expect(carriedWith(both, { "": { ...phone, root: "founded anew" } })!.places[""]).toEqual({ ...phone, root: "founded anew" });
});

test("where the keys for a new address are too many, the newest go along", () => {
  const all = Array.from({ length: 300 }, (_, i) => i + 1);
  const own: Carried["places"] = { "": { root: "root", names: ["names"], keys: { 1: keys(...all), 2: keys(5) } } };
  const held = carriedWith(null, own, 1500)!;
  expect(JSON.stringify(held).length).toBeLessThanOrEqual(1500);
  const left = Object.keys(held.places[""].keys[1]).map(Number);
  expect(left.length).toBeGreaterThan(20);
  expect(Math.min(...left)).toBe(301 - left.length);
  expect(held.places[""].keys[2]).toEqual(keys(5));
  expect(carriedWith(held, own, 1500)).toBeNull();
});

test("the account's lists name its server as it is called now", () => {
  const at = (item: string, list: unknown[], host = "new.example") => JSON.parse(listAt(item, JSON.stringify(list), host));
  expect(at("servers", [{ server: "old.example", addedAt: 1 }])).toEqual([{ server: "new.example", addedAt: 1 }]);
  expect(at("conversations", [{ conversation: "old.example:8443/7", host: "old.example:8443", addedAt: 1 }])).toEqual([{ conversation: "new.example/7", host: "new.example", addedAt: 1 }]);
  expect(at("friends", [{ identity: "a", dm: "old.example/7" }, { identity: "b" }])).toEqual([{ identity: "a", dm: "new.example/7" }, { identity: "b" }]);
  expect(at("places", [{ place: "old.example#1", addedAt: 1 }, { place: "old.example/7", addedAt: 1 }])).toEqual([{ place: "new.example#1", addedAt: 1 }, { place: "new.example/7", addedAt: 1 }]);
  // One that left and came back under another name: what was said last.
  const twice = [{ server: "old.example", addedAt: 1, removedAt: 5 }, { vault: { n: 3 } }, { server: "new.example", addedAt: 9 }];
  expect(at("servers", twice)).toEqual([{ server: "new.example", addedAt: 9 }, { vault: { n: 3 } }]);

  // What is right already, or isn't a list of these, stays as it is written.
  const right = `[ {"server": "new.example"} ]`;
  expect(listAt("servers", right, "new.example")).toBe(right);
  expect(listAt("blocked", `[{"server":"old.example"}]`, "new.example")).toBe(`[{"server":"old.example"}]`);
  const vault = { unopened: ["x"], items: [{ item: "servers", text: "not a list", pieces: [] }, { item: "friends", text: null, pieces: [] }] };
  expect(vaultAt(vault, "new.example")).toEqual(vault);
});
