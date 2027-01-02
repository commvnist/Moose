// @ts-check
// What is taken and refused of a release, by the file that moose-host and the
// Android app are tested with too (scripts/reader-cases.mjs writes it and says
// what is in it).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { hidesIn, isIn, knownAfter, readHistory } from "../src/releaseHistory.js";
import { isSigned, sumsOf } from "../src/webcheck.js";

const all = readFileSync(new URL("../../crates/host/src/release/kept/reader-cases.tsv", import.meta.url), "utf8")
  .split("\n")
  .slice(0, -1)
  .map((line) => line.split("\t").map((word) => word.replaceAll("\\n", "\n").replaceAll("\\r", "\r").replaceAll("\\t", "\t")));

/// Runs `said` with the words of each case of `kind`, the last of which is what is expected.
function cases(/** @type {string} */ kind, /** @type {(...words: string[]) => string | boolean} */ said) {
  test(`reader cases: ${kind}`, () => {
    const its = all.filter((words) => words[0] === kind);
    assert.ok(its.length > 0);
    for (const [, name, ...words] of its) {
      const got = said(...words);
      assert.equal(typeof got === "boolean" ? (got ? "yes" : "no") : got, words.at(-1), name);
    }
  });
}

cases("signed", (signers, message, first, second) =>
  isSigned(signers, Buffer.from(message), [first, second].filter((file) => file !== "-").map((file) => Buffer.from(file))));

cases("sums", (text) => sumsOf(text) !== null);

cases("log", (about, list, sums, before) => {
  const [number, ...hashes] = before.split(" ");
  const known = hashes.length ? { number: Number(number), hashes } : null;
  const history = readHistory(about, list, sums);
  if (!history) return "refused";
  const fork = hidesIn(history, known);
  if (fork) return `hides ${fork.number} ${fork.here} ${fork.there}`;
  const after = knownAfter(history, known);
  return `taken ${[after.number, ...after.hashes].join(" ")}`;
});

cases("has", (about, list, sums, version, its) => {
  const history = readHistory(about, list, sums);
  return !!history && isIn(history, version, its === "-" ? null : its);
});
