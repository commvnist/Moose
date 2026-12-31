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

test("client-module-order fails a bad fixture with an upward host/method call and duplicate Engine names", () => {
  const root = mkdtempSync(join(tmpdir(), "moose-client-order-"));
  try {
    const modules = ["session", "requests", "history", "groups", "names", "group_names", "outbox", "messages", "call", "presence", "divergence", "restore", "sign_in"];
    for (const module of modules) writeFileSync(join(root, `${module}.rs`), "// empty\n");
    writeFileSync(join(root, "lib.rs"), modules.map((m) => `mod ${m};`).join("\n") + "\n");
    writeFileSync(join(root, "session.rs"), "use super::restore::RestorePlan;\nimpl Engine { fn clash(&mut self) {} }\n");
    writeFileSync(join(root, "requests.rs"), "impl Engine { fn clash(&mut self) {} }\n");
    const script = fileURLToPath(new URL("./client-module-order.mjs", import.meta.url));
    const result = spawnSync(process.execPath, [script], {
      encoding: "utf8",
      env: { ...process.env, MOOSE_CLIENT_SRC: root },
    });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /session \(layer 0\) references restore/);
    assert.match(result.stderr, /Engine::clash is defined in requests, session/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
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

test("server-order fails a new upward call, a new App field and a file of no service", () => {
  const said = rejects("./server-order.mjs", "MOOSE_SERVER_SRC", {
    "lib.rs": "pub mod config;\npub mod delivery;\npub struct App { pub pool: u8, pub extra: u8 }\n",
    "operations/config.rs": "use crate::delivery::send;\nfn f(app: &App) { app.presence; }\n",
    "delivery.rs": "pub fn send() {}\n",
    "stray.rs": "\n",
  });
  assert.match(said, /App field count: pinned \d+, now 2/);
  assert.match(said, /upward call: new entry config -> delivery/);
  assert.match(said, /upward call: new entry config -> presence/);
  assert.match(said, /stray\.rs belongs to no service/);
});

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
