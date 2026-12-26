#!/usr/bin/env node
// Runs the Rust tests, each in a process of its own and many at once: most of
// a server test's time is spent waiting, so far more fit beside each other
// than there are processors. `cargo test` runs one test program after another.
//
//   node scripts/rust-tests.mjs [--jobs n] [--repeat n] [--at-most s] [words...]
//
// With words, only tests whose name (program::test) holds one of them; with
// --at-most, only those that took no longer than that the last time. Builds
// first, and runs only what that build named, so never an older program. Needs
// what `cargo test` needs (scripts/test-db.sh). Prints the failures and one
// line at the end; the rest is in target/rust-tests/. Ends with 0 when every
// test listed ran and passed, 1 when one failed, 2 when the machine did (no
// build, a full disk, no database), which says nothing about the code.

import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
process.chdir(root);
const out = join(root, "target/rust-tests");
const TIMES = join(root, "target/rust-tests-times.json");
/// How long one test may take before it counts as hung.
const LONGEST_MS = 300_000;
/// What a test says when its surroundings failed it.
const MACHINE = /No space left on device|connect to the test database server|too many clients already|Too many open files|Cannot allocate memory/;

let jobs = Math.max(4, availableParallelism() * 2);
let repeat = 1;
let atMost = Infinity;
const cargo = ["test", "--workspace", "--locked", "--no-run", "--message-format=json-render-diagnostics"];
const words = [];
for (let args = process.argv.slice(2); args.length > 0; ) {
  const arg = args.shift();
  if (arg === "--jobs") jobs = Number(args.shift());
  else if (arg === "--repeat") repeat = Number(args.shift());
  else if (arg === "--at-most") atMost = Number(args.shift()) * 1_000;
  else if (arg.startsWith("-")) stop(`unknown option ${arg}`);
  else words.push(arg);
}
if (!(jobs >= 1 && repeat >= 1)) stop("--jobs and --repeat take a number from 1");

function stop(why) {
  console.log(`rust-tests: could not run: ${why}`);
  process.exit(2);
}

const began = Date.now();
const built = spawnSync("cargo", cargo, { stdio: ["ignore", "pipe", "inherit"], maxBuffer: 1 << 28 });
if (built.status !== 0) {
  console.log("rust-tests: the build failed");
  process.exit(built.status === null ? 2 : 1);
}
const programs = built.stdout
  .toString()
  .split("\n")
  .filter((line) => line.startsWith("{"))
  .map((line) => JSON.parse(line))
  .filter((m) => m.reason === "compiler-artifact" && m.executable && m.profile.test)
  .map((m) => ({ name: m.target.name, file: m.executable, home: dirname(m.manifest_path), waits: m.target.kind.includes("test") }));
if (programs.length === 0) stop("cargo named no test program");
const buildMs = Date.now() - began;

const names = (program, ...more) => {
  const said = spawnSync(program.file, ["--list", "--format", "terse", ...more], { cwd: program.home, maxBuffer: 1 << 28 });
  if (said.status !== 0) stop(`${program.name} doesn't list its tests`);
  return said.stdout.toString().split("\n").filter((l) => l.endsWith(": test")).map((l) => l.slice(0, -": test".length));
};
let times = {};
try {
  times = JSON.parse(readFileSync(TIMES, "utf8"));
} catch {
  // None yet: they are only for the order.
}
let ignored = 0;
let long = 0;
const tests = [];
for (const program of programs) {
  const left = new Set(names(program, "--ignored"));
  for (const test of names(program)) {
    const name = `${program.name}::${test}`;
    if (words.length > 0 && !words.some((w) => name.includes(w))) continue;
    if (left.has(test)) ignored++;
    else if ((times[name] ?? 0) > atMost) long++;
    else for (let i = 0; i < repeat; i++) tests.push({ name, test, program });
  }
}
if (tests.length === 0) stop(`no test is named ${words.join(" or ")}`);
// The longest first, or one of them would be left for the end.
tests.sort((a, b) => (times[b.name] ?? 5_000) - (times[a.name] ?? 5_000));

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

// A test names its databases after its process (crates/server/tests/common);
// once that has ended they are dropped, many in one call. Left alone, a
// thousand of them would fill the memory they are kept in.
const over = [];
let dropping = null;
let psql = process.env.MOOSE_TEST_DATABASE_URL ? 1 : 0;
function drop() {
  if (!psql || dropping || over.length === 0) return;
  const pids = over.splice(0).join("|");
  const find = `SELECT format('DROP DATABASE IF EXISTS %I WITH (FORCE)', datname) FROM pg_database WHERE datname ~ '^moose_test_(${pids})_' \\gexec\n`;
  dropping = spawn("psql", ["-qAt", process.env.MOOSE_TEST_DATABASE_URL], { stdio: ["pipe", "ignore", "ignore"] });
  dropping.on("error", () => { psql = 0; dropping = null; });
  dropping.on("close", () => { dropping = null; });
  dropping.stdin.on("error", () => {});
  dropping.stdin.end(find);
}
const sweeping = setInterval(drop, 1_000);

const failed = [];
let passed = 0;
function runOne({ name, test, program }, done) {
  const at = Date.now();
  const child = spawn(program.file, ["--exact", test, "--nocapture"], {
    cwd: program.home,
    env: { ...process.env, CARGO_MANIFEST_DIR: program.home, RUST_BACKTRACE: process.env.RUST_BACKTRACE ?? "0" },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let said = "";
  const hear = (part) => { said = (said + part).slice(-200_000); };
  child.stdout.on("data", hear);
  child.stderr.on("data", hear);
  let hung = false;
  const limit = setTimeout(() => { hung = true; child.kill("SIGKILL"); }, LONGEST_MS);
  child.on("error", (e) => hear(String(e)));
  child.on("close", (code) => {
    clearTimeout(limit);
    over.push(child.pid);
    const ms = Date.now() - at;
    if (code === 0 && said.includes("test result: ok. 1 passed")) {
      passed++;
      times[name] = ms;
    } else {
      const log = join(out, `${name.replace(/[^\w.-]+/g, "_")}.log`);
      writeFileSync(log, said);
      failed.push({ name, ms, log, hung, machine: MACHINE.test(said), said });
    }
    done();
  });
}
/// Runs `some`, `most` at once.
const all = (some, most) =>
  new Promise((resolve) => {
    let running = 0;
    let next = 0;
    const fill = () => {
      if (next === some.length && running === 0) return resolve();
      while (running < most && next < some.length) {
        running++;
        runOne(some[next++], () => { running--; fill(); });
      }
    };
    fill();
  });
// Tests inside the crates compute more than they wait: too many of them at
// once would take the processors from tests that measure time.
await Promise.all([
  all(tests.filter((t) => t.program.waits), jobs),
  all(tests.filter((t) => !t.program.waits), Math.max(2, Math.floor(availableParallelism() / 4))),
]);
clearInterval(sweeping);
writeFileSync(TIMES, JSON.stringify(times));

for (const f of failed.slice(0, 20)) {
  const lines = f.said.split("\n").filter((l) => l.trim() && !/^(running \d|test |failures:|error: test failed|note: run with)/.test(l));
  console.log(`FAILED ${f.name} (${(f.ms / 1000).toFixed(1)} s${f.hung ? ", hung" : ""}${f.machine ? ", the machine's fault" : ""})`);
  const from = Math.max(0, lines.findIndex((l) => l.includes("panicked at")));
  for (const line of lines.slice(from, from + 8)) console.log(`    ${line.slice(0, 300)}`);
  console.log(`    all of it: ${f.log}\n    again: node scripts/rust-tests.mjs ${f.name}`);
}
if (failed.length > 20) console.log(`and ${failed.length - 20} more, in ${out}`);
const ran = passed + failed.length;
console.log(
  `rust-tests: ${passed} passed, ${failed.length} failed, ${ignored} left out as their code says${long > 0 ? `, ${long} as too long` : ""}, of ${tests.length}; ` +
    `built in ${Math.round(buildMs / 1000)} s, ran in ${Math.round((Date.now() - began - buildMs) / 1000)} s, ${jobs} at once`,
);
if (ran !== tests.length) stop(`${ran} of ${tests.length} tests ran`);
process.exit(failed.length === 0 ? 0 : failed.every((f) => f.machine) ? 2 : 1);
