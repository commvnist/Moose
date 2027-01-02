// Whose profiles are asked for together.

import { expect, test } from "@playwright/test";
import { profileBatches } from "../src/shared/profileBatches";

const people = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => `p${from + i}`);

test("one profile is asked for among others, and only members' are", () => {
  const members = people(0, 30);
  const [batch, ...more] = profileBatches(["p3", "stranger"], members);
  expect(more).toEqual([]);
  expect(batch).toContain("p3");
  expect(batch).not.toContain("stranger");
  expect(new Set(batch).size).toBe(8);
  // The one wanted has no place of its own among them.
  const places = new Set(Array.from({ length: 200 }, () => profileBatches(["p3"], members)[0]!.indexOf("p3")));
  expect(places.size).toBe(8);
});

test("nobody is asked for where nobody is wanted, and in a small community all are", () => {
  expect(profileBatches([], people(0, 9))).toEqual([]);
  expect(profileBatches(["stranger"], people(0, 9))).toEqual([]);
  expect(profileBatches(["p1"], people(0, 3))[0]!.sort()).toEqual(["p0", "p1", "p2"]);
});

test("many are asked for in parts the server takes, each once", () => {
  const batches = profileBatches(people(0, 101), people(0, 200));
  expect(batches.map((b) => b.length)).toEqual([50, 50, 8]);
  const wanted = batches.flat().filter((id) => Number(id.slice(1)) < 101);
  expect(new Set(wanted).size).toBe(101);
});
