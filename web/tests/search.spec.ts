// How message search folds and matches words.

import { test, expect } from "@playwright/test";
import { matches, terms, words } from "../src/shared/search";
import { watchConsole } from "./console";

watchConsole();

const cases: { text: string; query: string; found: boolean; why: string }[] = [
  { text: "Crêpes at Anna's on Friday", query: "CREPE", found: true, why: "case and accents fold, and a word's start matches" },
  { text: "Crêpes at Anna's on Friday", query: "crepes friday", found: true, why: "every word is found" },
  { text: "Crêpes at Anna's on Friday", query: "crepes monday", found: false, why: "a word missing fails the search" },
  { text: "the crepe pan is broken", query: "repe", found: false, why: "only the start of a word matches" },
  { text: "ﬁne print", query: "fine", found: true, why: "compatibility forms fold (the fi ligature)" },
];

for (const c of cases) {
  test(`"${c.query}" ${c.found ? "finds" : "doesn't find"} "${c.text}": ${c.why}`, () => {
    expect(matches(terms(c.query), words(c.text))).toBe(c.found);
  });
}

test("a search with no words matches nothing to search for", () => {
  expect(terms(" ... !? ")).toEqual([]);
});
