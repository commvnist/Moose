// The cases of mend-copies.txt: what becomes of the copies in `Mended`.

import { after, test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { dropOld, keptOf, mendDatabases, tellMended, toldOf } from "../src/mend.js";
import { linesOf, listOf, made, TABLE } from "./leveldb.js";

/** Every case, not one in nine: at night (MEND_ALL=1). */
const ALL = !!process.env.MEND_ALL || !!process.env.COPIES_ANEW;
const NAME = "https_chat.example_0.indexeddb.leveldb";
const homes = /** @type {string[]} */ ([]);
after(() => homes.forEach((home) => rmSync(home, { recursive: true, force: true })));

/** A profile with the database of these. */
function profile(/** @type {Buffer} */ log, /** @type {Buffer} */ list) {
  const home = mkdtempSync(path.join(tmpdir(), "moose-cases-"));
  homes.push(home);
  const folder = path.join(home, "IndexedDB", NAME);
  mkdirSync(folder, { recursive: true });
  const files = { CURRENT: "MANIFEST-000001\n", "MANIFEST-000001": list, "000005.ldb": TABLE, LOCK: "", "000007.log": log };
  for (const [file, bytes] of Object.entries(files)) writeFileSync(path.join(folder, file), bytes);
  return { home, folder };
}

const ORIGIN = "https://chat.example";
const DAY = 86_400_000;
const table = linesOf("mend-copies.txt");
/** What `kind` says of `name`. */
const told = (/** @type {string} */ kind, /** @type {string} */ name) => {
  const line = table.find(([first]) => first === `${kind} ${name}`);
  assert.ok(line, `${kind} ${name}`);
  return line[1];
};
const starts = (table.find(([first]) => first === "starts")?.[1] ?? "").split(" ").map(Number);

/** What comes of the copies where `event` meets `state`. */
async function copiesAfter(/** @type {string} */ state, /** @type {string} */ event, /** @type {string} */ when, /** @type {string} */ clock) {
  const { home, folder } = profile(Buffer.alloc(0), listOf([]));
  const at = path.join(home, "Mended");
  const file = path.join(folder, "000007.log");
  const [, off, knows] = told("clock", clock).match(/^(.*?) ?(server)?$/) ?? [];
  const wrong = new Map(off.split(" ").map((one) => /** @type {[number, number]} */ (one.split(":").map(Number))));
  // Later than all that is written here.
  const base = Date.now() + 60_000;
  let day = 0;
  let log = "";
  const now = (more = 0) => ({ now: base + (day + (wrong.get(day) ?? 0) + more) * DAY, say: () => {}, opened: async () => false });
  const time = () => tellMended(home, ORIGIN, "time", { ...now(), home: (7_000 + day) * DAY });
  const start = async (keeps = false) => {
    await mendDatabases(home, { ...now(), keeps });
    if (knows) await time();
  };
  const does = async (/** @type {string} */ steps) => {
    for (const step of steps.split(";").filter(Boolean)) {
      const [word, what, how] = step.trim().split(" ");
      if (word === "start") await start(what === "keep");
      else if (word === "log") {
        if (what !== "again") log = what;
        mkdirSync(folder, { recursive: true });
        writeFileSync(file, made(told("log", log)));
        await start(how === "keep");
      } else if (word === "list") writeFileSync(path.join(folder, "MANIFEST-000001"), made(told("list", what)));
      else if (word === "tell") await tellMended(home, ORIGIN, /** @type {Parameters<typeof tellMended>[2]} */ (what), { ...now(), ...(what === "gone" && { sign: "a" }), ...(what === "told" && (await toldOf(home, ORIGIN))) });
      else if (word === "time") await time();
      else if (word === "open") for (const more of [0, 40, 80]) await dropOld(home, now(more));
      else throw new Error(step);
    }
  };
  const comes = /** @type {string[]} */ ([]);
  let last = "";
  const look = async () => {
    const copies = existsSync(at) ? readdirSync(at).sort().map((name) => name.slice(NAME.length + 1) || "0") : [];
    const { back, out } = await toldOf(home, ORIGIN);
    const is = [copies.join(",") || "-", (await keptOf(home, ORIGIN))?.healthy && "healthy", back && "back", out && "out"].filter(Boolean).join(" ");
    if (is !== last) comes.push(`${day} ${(last = is)}`);
  };
  await does(told("state", state));
  if (when === "at once") await does(told("event", event));
  await look();
  for (day of starts) {
    await start();
    if (when === `day ${day}`) await does(told("event", event));
    await look();
  }
  return comes.join("; ");
}

test("each copy stays and goes at the same start", async () => {
  let many = 0;
  /** With COPIES_ANEW=1: what the module does now, to be read before it is kept. */
  const lines = /** @type {string[]} */ ([]);
  for (const [first, event, when, clock, comes] of table) {
    if (!first.startsWith("case ")) continue;
    many++;
    if (!ALL && many % 9) continue;
    const is = await copiesAfter(first.slice(5), event, when, clock);
    if (process.env.COPIES_ANEW) lines.push([first, event, when, clock, is].join(" | "));
    else assert.equal(is, comes, `${first}; ${event} ${when}; clock ${clock}`);
  }
  if (lines.length) {
    const file = new URL("mend-copies.txt", import.meta.url);
    writeFileSync(file, readFileSync(file, "utf8").replace(/^case [^]*/m, `${lines.join("\n")}\n`));
  }
  assert.ok(many > 300, `${many} cases`);
});
