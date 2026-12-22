// What the app takes from the answer to "which release is the newest?".

import assert from "node:assert/strict";
import { test } from "node:test";
import { newerVersion } from "../src/update.js";

const tag = (/** @type {string} */ v) => `https://github.com/commvnist/Moose/releases/tag/${v}`;

test("only a newer version of Moose is told", () => {
  assert.equal(newerVersion(tag("v0.10.0"), "0.9.1"), "0.10.0");
  assert.equal(newerVersion(tag("v1.0.0"), "0.9.1"), "1.0.0");
  for (const same of ["v0.9.1", "v0.9.0", "v0.8.12"]) assert.equal(newerVersion(tag(same), "0.9.1"), null, same);
});

test("nothing but a version number is taken from the answer", () => {
  for (const answer of [
    "https://github.com/commvnist/Moose/releases",
    "https://github.com/other/Moose/releases/tag/v9.0.0",
    "https://github.com.evil.example/commvnist/Moose/releases/tag/v9.0.0",
    tag("v9.0.0/../../evil"),
    tag("v9.0.0 is out, get it at evil.example"),
    tag("v9.0.0\n"),
    tag("v9.0.0-rc.1"),
    "",
  ]) {
    assert.equal(newerVersion(answer, "0.9.1"), null, answer);
  }
});
