// The cases of mend-cases.txt, which the Android app is tested on too
// (android/native/app/src/test/.../MendTest.java): both come to the same.

import { after, test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { mendDatabases, toldOf } from "../src/mend.js";
import { linesOf, made, parted, TABLE } from "./leveldb.js";

const NAME = "https_chat.example_0.indexeddb.leveldb";
const homes = /** @type {string[]} */ ([]);
after(() => homes.forEach((home) => rmSync(home, { recursive: true, force: true })));

const cases = linesOf("mend-cases.txt");

/** The `n`th log of a database. */
const fileOf = (/** @type {number} */ n) => `${String(7 + n).padStart(6, "0")}.log`;

/** A profile with the database of these. */
function profile(/** @type {Buffer[]} */ logs, /** @type {Buffer} */ list) {
  const home = mkdtempSync(path.join(tmpdir(), "moose-cases-"));
  homes.push(home);
  const folder = path.join(home, "IndexedDB", NAME);
  mkdirSync(folder, { recursive: true });
  const files = { CURRENT: "MANIFEST-000001\n", "MANIFEST-000001": list, "000005.ldb": TABLE, LOCK: "", ...Object.fromEntries(logs.map((log, n) => [fileOf(n), log])) };
  for (const [file, bytes] of Object.entries(files)) writeFileSync(path.join(folder, file), bytes);
  return { home, folder };
}

test("there are cases", () => assert.ok(cases.length >= 32));

for (const [name, how, howList, digestSaid, comes, then, listThen] of cases)
  test(`as the Android app does: ${name}`, async () => {
    const [logs, list] = [parted(how).map((one) => made(one)), made(howList)];
    const digest = createHash("sha256").update(Buffer.concat(logs)).digest("hex").slice(0, 16);
    if (!process.env.CASES_ANEW) assert.equal(digest, digestSaid, "the same log");
    const { home, folder } = profile(logs, list);
    const came = (await mendDatabases(home, { say: () => {}, opened: async () => false })).get(NAME);
    assert.ok(came && "mended" in came);
    const { back } = await toldOf(home, "https://chat.example");
    const is = `${came.mended} ${came.whole ? "whole" : "left"}${back ? " back" : ""}`;
    const at = (/** @type {string} */ file) => readFileSync(path.join(folder, file));
    if (process.env.CASES_ANEW) return console.log(["CASE", name, digest, is, logs.map((_, n) => at(fileOf(n)).length).join(" // "), at("MANIFEST-000001").length].join(" | "));
    assert.equal(is, comes);
    const nowList = at("MANIFEST-000001");
    const left = parted(then);
    assert.equal(left.length, logs.length);
    for (const [n, log] of logs.entries()) assert.ok(at(fileOf(n)).equals(log.subarray(0, Number(left[n]))), `${fileOf(n)}: ${at(fileOf(n)).length} bytes`);
    assert.ok(nowList.equals(list.subarray(0, Number(listThen))));
    const copy = path.join(home, "Mended", NAME);
    assert.equal(existsSync(copy), came.mended > 0 || !came.whole);
    if (!existsSync(copy)) return;
    for (const [n, log] of logs.entries()) assert.ok(readFileSync(path.join(copy, NAME, fileOf(n))).equals(log), "what was cut or isn't understood is still there whole");
    assert.ok(readFileSync(path.join(copy, NAME, "MANIFEST-000001")).equals(list));
    assert.ok(existsSync(path.join(copy, NAME, "000005.ldb")) && !existsSync(path.join(copy, "part")));
  });
