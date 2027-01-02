// Self-tests for the boundary scripts: each check is fed a deliberately bad
// fixture and must reject it.
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { checkTableWriters, stripTestModules } from "./table-writers.mjs";
import { checkEngineBorders } from "./engine-borders.mjs";
import { checkHostBorders } from "./host-borders.mjs";
import { checkClientState, savedStatePins } from "./client-state.mjs";
import { checkLogOpenMls } from "./log-no-openmls.mjs";

test("table-writers ignores test modules, not other test-only items, and sees lower-case SQL", () => {
  const fixture = '#[cfg(test)] use crate::Foo;\nconst Q: &str = "insert into messages (id) values ($1)";\n#[cfg(test)] mod tests { const T: &str = "delete from spaces;"; }';
  const production = stripTestModules(fixture);
  assert.match(production, /insert into messages/);
  assert.doesNotMatch(production, /delete from spaces/);
  const result = checkTableWriters({
    owners: { messages: "delivery", spaces: "community" },
    shared: { messages: { owner: "delivery", others: { community: "test" } } },
    historicalSql: new Set(),
    dynamicTables: { "account/old.rs": ["messages"] },
    rustFiles: [
      { file: "delivery/x.rs", text: 'const Q: &str = "insert into messages (id) values ($1)";' },
      { file: "community/x.rs", text: 'const Q: &str = "insert into messages (id) values ($1)";\nconst S: &str = "update spaces set name = $1";' },
      { file: "account/injected.rs", text: fixture },
    ],
    sqlFiles: [{ file: "migrations/9999_test.sql", text: "update spaces set name = 'x';" }],
  });
  assert.ok(result.problems.some((p) => p.includes("messages has an unexpected writer account")), result.problems.join("\n"));
  assert.ok(result.problems.some((p) => p.includes("migrations writes spaces")), result.problems.join("\n"));
  assert.ok(result.problems.some((p) => p.includes("messages") && p.includes("unexpected writer account")), result.problems.join("\n"));
  assert.ok(result.problems.some((p) => p.includes("DYNAMIC_TABLES names account/old.rs")), result.problems.join("\n"));
});

test("lifetimes before a test module do not move what is taken out", () => {
  const lifetimes = "fn f<'a, 'b>(x: &'a str, y: &'b str) -> &'static str { \"\" }\n".repeat(8);
  const production = 'const Q: &str = "delete from spaces";\n';
  const fixture = `${lifetimes}${production}#[cfg(test)]\nmod tests { const T: &str = "delete from messages"; }\nfn after() {}\n`;
  const stripped = stripTestModules(fixture);
  assert.equal(stripped.length, fixture.length);
  assert.ok(stripped.startsWith(lifetimes + production), stripped);
  assert.doesNotMatch(stripped, /delete from messages|mod tests|[{}] *\n *fn after/);
  assert.match(stripped, /fn after\(\) \{\}/);
});

test("table-writers is case-insensitive and accepts SQL only when shaped like SQL", () => {
  const result = checkTableWriters({
    owners: { messages: "delivery" },
    shared: {},
    historicalSql: new Set(),
    dynamicTables: {},
    rustFiles: [{
      file: "account/injected.rs",
      text: 'const a: &str = "UPDATE messages SET body = $1 WHERE id = $2";\nconst b: &str = "Update the app and try again.";',
    }],
    sqlFiles: [],
  });
  assert.ok(result.problems.some((p) => p.includes("messages is owned by delivery, but only account writes it")), result.problems.join("\n"));
  assert.equal(result.problems.length, 1, result.problems.join("\n"));
});

test("client-state pins imported message shapes and enum values", () => {
  const client = `message State {
    Signed doc = 1;
    Kind kind = 2;
    map<string, Signed> more = 3 [deprecated = true];
  }`;
  const imported = `message Signed { bytes body = 1; }
  enum Kind { KIND_A = 0; KIND_B = 1; }`;
  const pins = savedStatePins(client, [imported]);
  const pinned = Object.fromEntries([...pins.messages].map(([name, fields]) => [name, fields.map((f) => [f.number, f.signature])]));
  const pinnedImported = Object.fromEntries([...pins.imported].map(([name, fields]) => [name, fields.map((f) => [f.number, f.signature])]));
  const pinnedEnums = Object.fromEntries(pins.enums);
  const check = (other) => checkClientState({ clientProto: client, otherProtos: [other], pinned, pinnedImported, pinnedEnums }).changes;
  assert.deepEqual(check(imported), []);
  const added = check("message Signed { bytes body = 1; string injected = 2; } enum Kind { KIND_A = 0; KIND_B = 1; }");
  assert.ok(added.some((c) => c.includes("added field 2")), added.join("\n"));
  const changedEnum = check("message Signed { bytes body = 1; } enum Kind { KIND_A = 0; KIND_B = 2; }");
  assert.ok(changedEnum.some((c) => c.includes("enum Kind: changed KIND_B")), changedEnum.join("\n"));
});

test("engine-borders fails a converted module that names Engine, outside comments and tests", () => {
  const root = mkdtempSync(join(tmpdir(), "moose-borders-"));
  try {
    const files = {
      // Good: `Engine` only in comments, a string, test modules and test files.
      "good.rs": "//! Engine\n/* Engine */\nfn f<'a>(x: &'a str) { \"Engine\"; }\nfn g(e: EngineError) {}\n#[cfg(test)]\nmod tests { fn t(e: &Engine) {} }\n#[cfg(test)]\nmod rig;\nmod tests;\n",
      "good/rig.rs": "use crate::Engine;\n",
      "good/rig/more.rs": "use crate::Engine;\n",
      "good/tests.rs": "use crate::Engine;\n",
      "bad.rs": "mod host;\n",
      "bad/host.rs": "// fine\nstruct Host<'a>(&'a mut Engine);\n",
    };
    for (const [name, text] of Object.entries(files)) {
      mkdirSync(dirname(join(root, name)), { recursive: true });
      writeFileSync(join(root, name), text);
    }
    assert.deepEqual(checkEngineBorders(root, ["good"]), []);
    assert.deepEqual(checkEngineBorders(root, ["good", "bad"]), ["bad/host.rs:2: a converted module names Engine"]);
    assert.deepEqual(checkEngineBorders(root, ["gone"]), ["CONVERTED names gone, but there is no such module"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("host-borders fails what touches the machine outside of `machine`, and a shell anywhere", () => {
  const bad = (file, text) => checkHostBorders([{ file, text }]);
  assert.deepEqual(bad("machine/real/files.rs", "use std::{fs::File, io};\nuse rustix::fs::OFlags;\n"), []);
  assert.deepEqual(bad("state/mod.rs", 'use std::{\n  collections::BTreeMap,\n  path::Path,\n};\n// std::fs\nconst A: &str = "std::process";\nfn f(process: u8) {}\n'), []);
  for (const text of [
    "use std::fs;", "fn f() { std::fs::read(p) }", "use std::process::Command;", "use std::{io, process::{Child, Command}};",
    "use std::{\n  io,\n  fs,\n};", "use std::time::{Duration, SystemTime};", "fn f() { std::env::var(name) }",
    "use std::os::unix::fs::MetadataExt;", "use std::net::TcpStream;", "use rustix::io;", "getrandom::getrandom(&mut x);",
    "use std as s;", "use std::{self as s};", "use ::std::fs;",
  ]) assert.equal(bad("backup.rs", `\n${text}\n`).length > 0, true, text);
  assert.match(bad("backup.rs", "\nuse std::fs;\n")[0], /^backup\.rs:2: /);
  // A program is started in one file alone, and never a shell.
  assert.equal(bad("machine/real/docker.rs", 'fn f() { std::process::Command::new("docker"); }').length, 1);
  assert.equal(bad("machine/real/docker.rs", 'fn f() { Program::new("sh", ["-c", x]); }').length, 1);
  assert.equal(bad("machine/real/docker.rs", 'fn f() { Program::new("/bin/bash", []); }').length, 1);
  assert.deepEqual(bad("machine/real/docker.rs", 'fn f() { Program::new("docker", []); }'), []);
});

/// Runs a check on a tree of `files`, and gives what it printed as wrong.
function rejects(script, variable, files) {
  const root = mkdtempSync(join(tmpdir(), "moose-check-"));
  try {
    for (const [name, text] of Object.entries(files)) {
      mkdirSync(dirname(join(root, name)), { recursive: true });
      writeFileSync(join(root, name), text);
    }
    const path = fileURLToPath(new URL(script, import.meta.url));
    const result = spawnSync(process.execPath, [path], { encoding: "utf8", env: { ...process.env, [variable]: root } });
    assert.notEqual(result.status, 0);
    return result.stderr;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("imports fails every use of what was taken from platform, and a worker service importing the router", () => {
  const said = rejects("../web/scripts/imports.mjs", "MOOSE_WEB_SRC", {
    "App.ts": 'import { platform } from "./platform/index";\nconst { inApp } = platform;\nconst phone = platform.inPhoneApp;\nexport const a = [inApp, inApp, phone];\n',
    "platform/index.ts": "export const platform = { inApp: false, inPhoneApp: false };\n",
    "worker.ts": "export const router = 1;\n",
    "worker/files.ts": 'import { router } from "../worker";\nexport const f = router;\n',
  });
  assert.match(said, /platform field reads: new entry App\.ts \(5\)/);
  assert.match(said, /worker services must not import the router/);
});

test("imports fails a feature imported by what the worker's features stand on", () => {
  const said = rejects("../web/scripts/imports.mjs", "MOOSE_WEB_SRC", {
    "worker.ts": "export const router = 1;\n",
    "worker/files.ts": "export type F = string;\n",
    "worker/state.ts": 'import type { F } from "./files";\nexport const s: F = "";\n',
  });
  assert.match(said, /state, conn and hub import no feature/);
});

test("log-no-openmls rejects an OpenMLS production dependency or source use, ignoring dev-only", () => {
  const metadata = (kind) => ({
    packages: [{ name: "moose-log", id: "log" }, { name: "openmls", id: "mls" }],
    resolve: { nodes: [{ id: "log", deps: [{ pkg: "mls", dep_kinds: [{ kind }] }] }, { id: "mls", deps: [] }] },
  });
  assert.ok(checkLogOpenMls({ metadata: metadata(null) }).some((p) => p.includes("reaches openmls")));
  assert.deepEqual(checkLogOpenMls({ metadata: metadata("dev") }), []);
  assert.ok(checkLogOpenMls({ metadata: undefined, sourceFiles: [{ file: "src/lib.rs", text: "use openmls::prelude::*;" }] })
    .some((p) => p.includes("names OpenMLS in production source")));
});
