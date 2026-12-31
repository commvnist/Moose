// Checks that references between modules of the client engine point down the
// architecture design's module order, never up into a higher module.
//
// The order is the one in "Moose: a modular architecture", lowest first:
// session, requests, history, groups, names, outbox, messages, call, presence,
// divergence. `group_names` (shared-group naming helpers, used by `names` and
// `restore`) sits just above `names`; `restore` is the small pre-load
// coordinator used only by `lib.rs`, above all of them. Each module has its
// own layer, so cycles between modules fail as upward references do.
//
// The script scans the production Rust of each module, skipping inline and
// file test modules, and counts:
//   - `crate::module` paths, including nested `use crate::{...}` trees;
//   - `super::module` paths that climb to the crate root;
//   - calls to `Engine` methods owned by another module (through `self`,
//     `self.0` or a host's `engine` parameter), so a host cannot reach up
//     through an Engine method either.
//
// ALLOWED pins each existing upward pair to its exact number of references.
// Adding a reference to an allowed pair fails, and so does leaving a stale
// entry behind once references are removed: the list may only shrink. Add an
// entry only with a reason.
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SRC = process.env.MOOSE_CLIENT_SRC
  ? resolve(process.env.MOOSE_CLIENT_SRC)
  : fileURLToPath(new URL("../crates/client/src/", import.meta.url));

/// Modules from the bottom layer (0) upward, following the design order.
const LAYERS = [
  ["session"],
  ["requests"],
  ["history"],
  ["groups"],
  ["names"],
  ["group_names"],
  ["outbox"],
  ["messages"],
  ["call"],
  ["presence"],
  ["divergence"],
  ["restore"],
];

/// Existing upward references between modules, by `from -> to`, pinned to the
/// exact number of occurrences with the reason the seam exists.
const ALLOWED = new Map([
  ["groups -> divergence", { count: 13, reason: "GroupsHost/View expose divergence's Unsettled state and Engine seams until passed as a fact. One of them is not real: restoring calls the encryption Group's carry, which shares its name with an Engine method." }],
  ["groups -> presence", { count: 4, reason: "GroupsHost/View read presence's offline/status facts through Engine/host until they are Context facts" }],
  ["history -> groups", { count: 1, reason: "HistoryHost reads groups' opening state through Engine until it is passed as a fact" }],
  ["history -> names", { count: 6, reason: "history's reply handlers tell names what became of a submitted change, until that is a fact" }],
  ["history -> outbox", { count: 1, reason: "a refused renewal of send tokens is told to outbox, until that is a fact" }],
  ["history -> divergence", { count: 7, reason: "history's reply handlers hand a refused or accepted change to divergence, until that is a fact" }],
  ["history -> presence", { count: 6, reason: "HistoryHost reads presence's offline/status facts through Engine/host until they are Context facts" }],
  ["messages -> divergence", { count: 12, reason: "own_changes reuses taken_over's names/target helpers (known cycle), including host/view calls. A module's reply handlers call it too." }],
  ["names -> divergence", { count: 9, reason: "NamesHost reads divergence's giving-back/log-differs facts through Engine/host until they are Context facts" }],
  ["names -> presence", { count: 12, reason: "NamesHost reads presence's offline/status facts through Engine/host until they are Context facts" }],
  ["outbox -> divergence", { count: 6, reason: "OutboxHost reads divergence's log-differs fact through Engine/host until it is a Context fact. A module's reply handlers call it too." }],
  ["outbox -> messages", { count: 2, reason: "sealed sending reuses mentions' rules (known cycle with messages). A module's reply handlers call it too." }],
  ["outbox -> presence", { count: 3, reason: "OutboxHost reads presence's offline fact through Engine/host until it is a Context fact. A module's reply handlers call it too." }],
  ["requests -> divergence", { count: 8, reason: "unanswered calls taken_over::deleted_by to classify a lost deletion, and host read seams" }],
  ["requests -> history", { count: 6, reason: "RequestsHost reads/dispatches history's catch-up seam through Engine/host until effects are returned" }],
  ["requests -> names", { count: 4, reason: "RequestsHost asks names about renewed keys through Engine/host until facts/effects replace the seam" }],
  ["requests -> outbox", { count: 6, reason: "RequestsHost dispatches outbox's sealing/upload work through Engine/host until effects are returned" }],
  ["requests -> presence", { count: 2, reason: "RequestsHost dispatches statuses' due work through Engine/host until effects are returned" }],
  ["session -> divergence", { count: 22, reason: "SessionHost reads and dispatches divergence's split/failover facts through Engine/host until facts/effects land" }],
  ["session -> history", { count: 10, reason: "SessionHost dispatches history's catch-up work through Engine/host until effects are returned. A module's reply handlers call it too." }],
  ["session -> names", { count: 2, reason: "SessionHost dispatches names work through Engine/host until effects are returned" }],
  ["session -> outbox", { count: 2, reason: "SessionHost dispatches outbox work through Engine/host until effects are returned" }],
  ["session -> presence", { count: 2, reason: "SessionHost dispatches presence's statuses work through Engine/host until effects are returned" }],
  ["session -> requests", { count: 27, reason: "SessionHost queues and pumps requests through Engine/host until effects are returned. A module's reply handlers call it too." }],
]);

const LAYER_OF = new Map();
LAYERS.forEach((modules, rank) => {
  for (const module of modules) {
    if (LAYER_OF.has(module)) throw new Error(`module ${module} is listed in two layers`);
    LAYER_OF.set(module, rank);
  }
});

function productionModules() {
  const lib = readFileSync(resolve(SRC, "lib.rs"), "utf8");
  const modules = [];
  const declaration = /((?:^[ \t]*#\[[^\]]*\][ \t]*\r?\n)*)^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?mod[ \t]+([a-z_][a-z0-9_]*)[ \t]*;/gm;
  for (const match of lib.matchAll(declaration)) {
    if (!match[1].includes("cfg(test)")) modules.push(match[2]);
  }
  return modules;
}

function filesUnder(dir, base = "") {
  const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name));
  const files = [];
  for (const entry of entries) {
    const rel = base ? `${base}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...filesUnder(`${dir}/${entry.name}`, rel));
    else if (entry.name.endsWith(".rs")) files.push(rel);
  }
  return files;
}

const blank = (text) => text.replace(/[^\n]/g, " ");

/// Replaces Rust comments, strings and character literals with spaces while
/// keeping newlines and positions, so `crate::` in prose or data is ignored.
function cleanRust(text) {
  let out = "";
  let i = 0;
  const n = text.length;
  while (i < n) {
    if (text.startsWith("//", i)) {
      const nl = text.indexOf("\n", i);
      const end = nl < 0 ? n : nl;
      out += blank(text.slice(i, end));
      i = end;
      continue;
    }
    if (text.startsWith("/*", i)) {
      let depth = 0;
      let j = i;
      while (j < n) {
        if (text.startsWith("/*", j)) { depth++; j += 2; }
        else if (text.startsWith("*/", j)) { depth--; j += 2; if (depth === 0) break; }
        else j++;
      }
      out += blank(text.slice(i, j));
      i = j;
      continue;
    }
    const raw = /^(?:[bc])?r(#*)"/.exec(text.slice(i, i + 32));
    if (raw) {
      const endMark = `"${raw[1]}`;
      const start = i + raw[0].length;
      const close = text.indexOf(endMark, start);
      const stop = close < 0 ? n : close + endMark.length;
      out += blank(text.slice(i, stop));
      i = stop;
      continue;
    }
    if (text[i] === '"' || ((text[i] === "b" || text[i] === "c") && text[i + 1] === '"')) {
      let j = i + (text[i] === '"' ? 1 : 2);
      while (j < n) {
        if (text[j] === "\\") { j += 2; continue; }
        if (text[j] === '"') { j++; break; }
        j++;
      }
      out += blank(text.slice(i, Math.min(j, n)));
      i = Math.min(j, n);
      continue;
    }
    if (text[i] === "'") {
      let j = -1;
      if (text[i + 1] === "\\") {
        j = i + 2;
        while (j < n && text[j] !== "'" && text[j] !== "\n") j++;
        if (text[j] === "'") j++;
        else j = -1;
      } else if (text[i + 2] === "'") j = i + 3;
      if (j > 0) {
        out += blank(text.slice(i, j));
        i = j;
        continue;
      }
    }
    out += text[i];
    i++;
  }
  return out;
}

/// Blanks inline `#[cfg(test)]` modules and `impl` blocks, `{ ... }` and all.
function stripTestModules(cleaned) {
  const chars = [...cleaned];
  const marker = /#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z_][A-Za-z0-9_]*|impl\b[^{;]*)\s*\{/g;
  for (;;) {
    const match = marker.exec(cleaned);
    if (!match) break;
    let depth = 0;
    let end = match.index;
    for (; end < cleaned.length; end++) {
      if (cleaned[end] === "{") depth++;
      else if (cleaned[end] === "}" && --depth === 0) { end++; break; }
    }
    for (let i = match.index; i < end; i++) if (chars[i] !== "\n") chars[i] = " ";
    marker.lastIndex = end;
  }
  return chars.join("");
}

function matchingBrace(text, open) {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === "{") depth++;
    else if (text[i] === "}" && --depth === 0) return i;
  }
  return -1;
}

/// Adds the top-level module named first in a `use crate::{...}` tree part.
function addUseTree(part, add, index) {
  const trimmed = part.trim();
  if (!trimmed) return;
  const match = /^(?:pub(?:\([^)]*\))?\s+)?([a-z_][a-z0-9_]*)\s*(?:::|\{|$)/.exec(trimmed);
  if (!match) return;
  add(match[1], index);
}

function splitTopLevel(body) {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < body.length; i++) {
    const c = body[i];
    if (c === "{") depth++;
    else if (c === "}") depth--;
    else if (c === "," && depth === 0) {
      parts.push(body.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(body.slice(start));
  return parts;
}

const modules = productionModules();
const known = new Set(modules);
for (const module of modules) {
  if (!LAYER_OF.has(module)) {
    console.error(`Client module ${module} is not placed in LAYERS in scripts/client-module-order.mjs; add it to its layer.`);
    process.exit(1);
  }
}
for (const module of LAYER_OF.keys()) {
  if (!known.has(module)) {
    console.error(`LAYERS names client module ${module}, but crates/client/src/lib.rs no longer declares it.`);
    process.exit(1);
  }
}

const files = filesUnder(SRC);
/// Submodules declared with `#[cfg(test)] mod name;` are test-only files even
/// when their name is not `tests.rs`.
const testOnlyFiles = new Set();
for (const file of files) {
  const text = cleanRust(readFileSync(resolve(SRC, file), "utf8"));
  const parentDir = file === "lib.rs" ? "" : file.endsWith("/mod.rs") ? file.slice(0, -"/mod.rs".length)
    : file.endsWith(".rs") ? file.slice(0, -".rs".length) : file;
  for (const match of text.matchAll(/#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+([a-z_][a-z0-9_]*)\s*;/g)) {
    const base = parentDir ? `${parentDir}/` : "";
    for (const candidate of [`${base}${match[1]}.rs`, `${base}${match[1]}/mod.rs`]) {
      if (files.includes(candidate)) testOnlyFiles.add(candidate);
    }
  }
}
const isProductionFile = (file) => {
  const top = file.includes("/") ? file.slice(0, file.indexOf("/")) : file.replace(/\.rs$/, "");
  if (!known.has(top)) return false;
  if (testOnlyFiles.has(file)) return false;
  if (file === "tests.rs" || file.endsWith("/tests.rs") || file.includes("/tests/")) return false;
  return true;
};
const cleanedByFile = new Map();
for (const file of files) {
  if (!isProductionFile(file)) continue;
  cleanedByFile.set(file, stripTestModules(cleanRust(readFileSync(resolve(SRC, file), "utf8"))));
}

/// Method names an `impl Engine` block in each module defines, and those
/// lib.rs defines (those are the coordinator's own and never a layering
/// violation to call).
const methodOwner = new Map();
const libMethods = new Set();
function methodsIn(text) {
  const names = [];
  for (const match of text.matchAll(/impl(?:<[^>]*>)?\s+Engine\s*\{/g)) {
    const open = text.indexOf("{", match.index);
    const close = matchingBrace(text, open);
    if (close < 0) continue;
    const body = text.slice(open + 1, close);
    for (const fn of body.matchAll(/\bfn\s+([a-z_][a-z0-9_]*)\s*[(<]/g)) names.push(fn[1]);
  }
  return names;
}
/// Top-level functions that take the engine: methods in all but name, so the
/// ratchet counts them too. rustfmt keeps them, and only them, unindented.
function freeEngineFunctions(text) {
  return text.match(/^(?:pub(?:\([^)]*\))?\s+)?fn\s+[a-z_][a-z0-9_]*\s*(?:<[^>]*>)?\(\s*(?:mut\s+)?[a-z_]+\s*:\s*&\s*(?:'[a-z_]+\s+)?(?:mut\s+)?(?:crate::)?Engine\b/gm) ?? [];
}
const libText = stripTestModules(cleanRust(readFileSync(resolve(SRC, "lib.rs"), "utf8")));
for (const name of methodsIn(libText)) libMethods.add(name);
// Phase 1 ratchets: exact counts today; a rise or a stale entry fails.
const PINS = {
  "engineMethods": {
    "call/replies.rs": 2,
    "divergence/replies.rs": 2,
    "groups/replies.rs": 2,
    "history/replies.rs": 2,
    "messages/replies.rs": 2,
    "outbox/replies.rs": 2,
    "presence/replies.rs": 2,
    "session/replies.rs": 2,
    "call.rs": 20,
    "divergence.rs": 110,
    "groups.rs": 64,
    "history.rs": 45,
    "messages.rs": 16,
    "names.rs": 98,
    "outbox.rs": 46,
    "presence.rs": 25,
    "requests.rs": 75,
    "session.rs": 79,
    "lib.rs": 251
  },
  "hostMembers": {
    "call": {
      "members": 18,
      "swapBack": 0
    },
    "divergence": {
      "members": 83,
      "swapBack": 23
    },
    "groups": {
      "members": 83,
      "swapBack": 6
    },
    "history": {
      "members": 39,
      "swapBack": 6
    },
    "messages": {
      "members": 29,
      "swapBack": 0
    },
    "names": {
      "members": 72,
      "swapBack": 7
    },
    "outbox": {
      "members": 45,
      "swapBack": 0
    },
    "presence": {
      "members": 23,
      "swapBack": 0
    },
    "requests": {
      "members": 47,
      "swapBack": 11
    },
    "session": {
      "members": 59,
      "swapBack": 31
    },
    "group_names": {
      "members": 0,
      "swapBack": 0
    },
    "restore": {
      "members": 0,
      "swapBack": 0
    }
  }
};
const actualPins = { engineMethods: {}, hostMembers: {} };
for (const [file, cleaned] of cleanedByFile) {
  const count = methodsIn(cleaned).length + freeEngineFunctions(cleaned).length;
  if (count) actualPins.engineMethods[file] = count;
}
const inLib = methodsIn(libText).length + freeEngineFunctions(libText).length;
if (inLib) actualPins.engineMethods["lib.rs"] = inLib;
for (const [file, cleaned] of cleanedByFile) {
  if (!file.endsWith("/host.rs")) continue;
  const top = file.slice(0, file.indexOf("/"));
  const members = (cleaned.match(/\bfn\s+[a-z_][a-z0-9_]*\s*[(<]/g) ?? []).length;
  const swapBack = (cleaned.match(/\bwith_state\s*\(/g) ?? []).length;
  actualPins.hostMembers[top] = { members, swapBack };
}
for (const module of modules) {
  if (!actualPins.hostMembers[module]) actualPins.hostMembers[module] = { members: 0, swapBack: 0 };
}
if (process.argv.includes("--print-pins")) {
  console.log(JSON.stringify(actualPins, null, 2));
  process.exit(0);
}
const pinProblems = [];
if (!PINS.engineMethods) {
  pinProblems.push("client pins are missing");
} else {
  for (const [file, count] of Object.entries(actualPins.engineMethods)) {
    const want = PINS.engineMethods[file];
    if (want === undefined) pinProblems.push(`engine methods: new file ${file} (${count}); the count may not rise`);
    else if (count > want) pinProblems.push(`engine methods: ${file} rose from ${want} to ${count}`);
  }
  for (const [file, want] of Object.entries(PINS.engineMethods)) {
    const count = actualPins.engineMethods[file] ?? 0;
    if (count < want) pinProblems.push(`engine methods: stale entry ${file} (pinned ${want}, now ${count}); shrink the pin`);
  }
  for (const [module, actual] of Object.entries(actualPins.hostMembers)) {
    const want = PINS.hostMembers[module];
    if (!want) { pinProblems.push(`host members: new module ${module}`); continue; }
    for (const key of ["members", "swapBack"]) {
      if (actual[key] > want[key]) pinProblems.push(`host members: ${module}.${key} rose from ${want[key]} to ${actual[key]}`);
      else if (actual[key] < want[key]) pinProblems.push(`host members: stale entry ${module}.${key} (pinned ${want[key]}, now ${actual[key]}); shrink the pin`);
    }
  }
  for (const module of Object.keys(PINS.hostMembers)) {
    if (!actualPins.hostMembers[module]) pinProblems.push(`host members: stale module ${module}`);
  }
}
for (const [file, cleaned] of cleanedByFile) {
  const top = file.includes("/") ? file.slice(0, file.indexOf("/")) : file.replace(/\.rs$/, "");
  for (const name of methodsIn(cleaned)) {
    if (!methodOwner.has(name)) methodOwner.set(name, new Set());
    methodOwner.get(name).add(top);
  }
}
/// Engine method names defined in more than one module are ambiguous: a
/// receiver call cannot be assigned to one owner, so fail rather than skip.
const duplicateMethods = [];
for (const [name, owners] of methodOwner) {
  if (owners.size > 1) duplicateMethods.push(`  Engine::${name} is defined in ${[...owners].sort().join(", ")}`);
}

/// Code inside `impl Engine` blocks, where `self.method()` reaches Engine.
function enginesOf(text) {
  const chunks = [];
  for (const match of text.matchAll(/impl(?:<[^>]*>)?\s+Engine\s*\{/g)) {
    const open = text.indexOf("{", match.index);
    const close = matchingBrace(text, open);
    if (close >= 0) chunks.push(text.slice(open + 1, close));
  }
  return chunks.join("\n");
}

const references = [];
for (const [file, cleaned] of cleanedByFile) {
  const top = file.includes("/") ? file.slice(0, file.indexOf("/")) : file.replace(/\.rs$/, "");
  const add = (target, index, via) => {
    if (!known.has(target) || target === top) return;
    const line = cleaned.slice(0, index).split("\n").length;
    references.push({ from: top, to: target, file, line, via });
  };
  // Direct `crate::module` paths.
  for (const match of cleaned.matchAll(/\bcrate::([a-z_][a-z0-9_]*)/g)) add(match[1], match.index, "crate");
  // Module paths inside `use crate::{...}` trees, including nested braces.
  for (const match of cleaned.matchAll(/\buse\s+crate::\{/g)) {
    const open = cleaned.indexOf("{", match.index);
    const close = matchingBrace(cleaned, open);
    if (close < 0) continue;
    for (const part of splitTopLevel(cleaned.slice(open + 1, close))) addUseTree(part, (target, at) => add(target, match.index + at + (open - match.index), "use"), 0);
  }
  // `super::...` paths that climb out of this file's top-level module.
  const depth = file.replace(/\.rs$/, "").split("/").length;
  for (const match of cleaned.matchAll(/((?:super::)+)([a-z_][a-z0-9_]*)/g)) {
    const climbs = match[1].length / "super::".length;
    if (climbs >= depth) add(match[2], match.index, "super");
  }
  // Any receiver's method call can reach an Engine method owned by another
  // module (hosts, helpers, wrappers, or a local binding to Engine). Do not
  // guess receivers: every `.name(` is checked against the owner map, and a
  // name with more than one owner fails below instead of being skipped.
  for (const match of cleaned.matchAll(/\.\s*([a-z_][a-z0-9_]*)\s*\(/g)) {
    const name = match[1];
    if (libMethods.has(name)) continue;
    const owners = methodOwner.get(name);
    if (!owners || owners.size !== 1) continue;
    const owner = [...owners][0];
    if (owner !== top) add(owner, match.index, `Engine::${name}`);
  }
}

const actual = new Map();
const violations = [];
for (const ref of references) {
  const fromLayer = LAYER_OF.get(ref.from);
  const toLayer = LAYER_OF.get(ref.to);
  if (toLayer <= fromLayer) continue;
  const key = `${ref.from} -> ${ref.to}`;
  actual.set(key, (actual.get(key) ?? 0) + 1);
  const allowed = ALLOWED.get(key);
  if (!allowed) {
    violations.push(`${ref.file}:${ref.line}: ${ref.from} (layer ${fromLayer}) references ${ref.to} (layer ${toLayer}: ${LAYERS[toLayer].join(", ")}) via ${ref.via}`);
  }
}
const stale = [];
for (const [key, entry] of ALLOWED) {
  const count = actual.get(key) ?? 0;
  if (count < entry.count) {
    stale.push(`  ${key}: allowed ${entry.count}, found ${count}; shrink the pinned count or remove the entry`);
  } else if (count > entry.count) {
    violations.push(`${key}: allowed ${entry.count} upward reference(s), found ${count}; a new reference to an allowed pair is still an upward reference`);
  }
}

if (violations.length || stale.length || duplicateMethods.length || pinProblems.length) {
  if (pinProblems.length) {
    console.error(`Client ratchets rose or went stale:\n${pinProblems.map((p) => `  ${p}`).join("\n")}`);
  }
  if (duplicateMethods.length) {
    console.error(`Engine methods defined in more than one module are ambiguous; rename or move one:\n${duplicateMethods.join("\n")}`);
  }
  if (violations.length) {
    console.error(`Client module references point above their layer:\n${violations.map((v) => `  ${v}`).join("\n")}`);
    console.error("Move the shared piece to the lower module, pass it through the module's host/view, or add a deliberate ALLOWED entry with its reason and pinned count.");
  }
  if (stale.length) console.error(`Stale ALLOWED entries (the list may only shrink):\n${stale.join("\n")}`);
  process.exit(1);
}
const allowed = [...actual.entries()].map(([key, n]) => `${key} (${n})`).join(", ");
console.log(`Client references follow module order (${modules.length} modules, ${actual.size} allowed upward pair(s)${allowed ? `: ${allowed}` : ""}).`);
