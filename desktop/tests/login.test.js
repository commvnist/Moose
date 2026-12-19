// Opening at login on Linux: a path the entry quotes wrongly runs the
// wrong program, or none, at login.

import { test } from "node:test";
import assert from "node:assert/strict";
import { autostartEntry } from "../src/login.js";

const exec = (/** @type {string} */ program) => autostartEntry(program)?.match(/^Exec=(.*)$/m)?.[1];

test("the app's path is quoted so the session runs exactly that program", () => {
  assert.equal(exec("/opt/ComVOIP/comvoip"), '"/opt/ComVOIP/comvoip" --hidden');
  assert.equal(exec("/home/a/My Apps/ComVOIP.AppImage"), '"/home/a/My Apps/ComVOIP.AppImage" --hidden');
  // `"` `$` and `\` are escaped, then `\` doubled; `%` is doubled.
  assert.equal(exec('/home/a/x"$y\\z%u/ComVOIP'), '"/home/a/x\\\\"\\\\$y\\\\\\\\z%%u/ComVOIP" --hidden');
});

test("a path an entry can't hold gives no entry", () => {
  for (const program of ["", "/opt/a\nExec=/bin/evil", "/opt/a\rb"]) {
    assert.equal(autostartEntry(program), null, JSON.stringify(program));
  }
});
