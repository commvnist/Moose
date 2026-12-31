// Checks that `crate::` references between modules of the client engine point
// down the module order (or sideways within one layer), never up into a
// higher layer.
//
// The layers follow the extraction plan's dependency order: the outbox and
// small shared pieces at the bottom, then groups/messages/requests, then the
// log/identity/call pieces, and at the top the modules that coordinate server
// restoration, sessions, presence and divergence. A module may name modules in
// its own layer or below; a reference upward is a layering violation. The
// ALLOWED pairs below are existing sibling/host references between extracted
// modules (mostly types and pure helpers exposed through host files) kept
// until their interfaces are separated. Add one only with a reason; a new
// module must be placed in LAYERS. Tests (inline #[cfg(test)] mod tests and
// test-only submodules) are ignored: they may reach into any module.
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("../crates/client/src/", import.meta.url));

/// Modules from the bottom layer (0) upward. A reference may only go to the
/// same or a lower layer.
const LAYERS = [
  ["group_names", "leaving", "outbox", "telling"],
  ["groups", "messages", "requests"],
  ["behind", "call", "called", "history", "lost"],
  ["divergence", "presence", "restore", "session"],
];

/// Existing upward `crate::` references between sibling modules, by
/// `from -> to` and the reason it has not moved down or through a host.
const ALLOWED = new Map([
  ["groups -> divergence", "GroupsHost exposes divergence's Unsettled state through the host seam"],
  ["messages -> divergence", "own_changes reuses taken_over's names/target helpers (known cycle)"],
  ["outbox -> messages", "sealed sending reuses mentions' rules (known cycle with messages)"],
  ["requests -> divergence", "unanswered calls taken_over::deleted_by to classify a lost deletion"],
]);

const LAYER_OF = new Map();
LAYERS.forEach((modules, rank) => {
  for (const module of modules) {
    if (LAYER_OF.has(module)) throw new Error(`module ${module} is listed in two layers`);
    LAYER_OF.set(module, rank);
  }
});

function productionModules() {
  const lib = readFileSync(new URL("lib.rs", new URL("../crates/client/src/", import.meta.url)), "utf8");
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

/// Blanks inline `#[cfg(test)] mod ... { ... }` blocks.
function stripTestModules(cleaned) {
  const chars = [...cleaned];
  const marker = /#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z_][A-Za-z0-9_]*\s*\{/g;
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

const files = filesUnder(ROOT);
const references = [];
for (const file of files) {
  const top = file.includes("/") ? file.slice(0, file.indexOf("/")) : file.replace(/\.rs$/, "");
  if (!known.has(top)) continue;
  // Test-only submodules live beside their module as tests.rs.
  if (file === "tests.rs" || file.endsWith("/tests.rs") || file.includes("/tests/")) continue;
  const cleaned = stripTestModules(cleanRust(readFileSync(new URL(file, new URL("../crates/client/src/", import.meta.url)), "utf8")));
  const add = (target, index) => {
    if (!known.has(target) || target === top) return;
    const line = cleaned.slice(0, index).split("\n").length;
    references.push({ from: top, to: target, file, line });
  };
  // Direct `crate::module` paths.
  for (const match of cleaned.matchAll(/\bcrate::([a-z_][a-z0-9_]*)/g)) add(match[1], match.index);
  // Module paths inside `use crate::{...}` groups, e.g. `requests::unanswered::Asked`.
  for (const match of cleaned.matchAll(/\bcrate::\{/g)) {
    let depth = 0;
    let end = match.index + match[0].length - 1;
    for (; end < cleaned.length; end++) {
      if (cleaned[end] === "{") depth++;
      else if (cleaned[end] === "}" && --depth === 0) break;
    }
    const body = cleaned.slice(match.index + match[0].length, end);
    for (const nested of body.matchAll(/(?:^|,)\s*([a-z_][a-z0-9_]*)\s*::/g)) {
      add(nested[1], match.index);
    }
  }
}

const upward = new Map();
const violations = [];
for (const ref of references) {
  const fromLayer = LAYER_OF.get(ref.from);
  const toLayer = LAYER_OF.get(ref.to);
  if (toLayer <= fromLayer) continue;
  const key = `${ref.from} -> ${ref.to}`;
  upward.set(key, (upward.get(key) ?? 0) + 1);
  if (!ALLOWED.has(key)) {
    violations.push(`${ref.file}:${ref.line}: ${ref.from} (layer ${fromLayer}) references crate::${ref.to} (layer ${toLayer}: ${LAYERS[toLayer].join(", ")})`);
  }
}

if (violations.length) {
  console.error(`Client crate:: references point above their module layer:\n${violations.map((v) => `  ${v}`).join("\n")}`);
  console.error("Move the shared piece to the lower module, pass it through the module's host/view, or add a deliberate ALLOWED entry with its reason.");
  process.exit(1);
}
console.log(`Client crate:: references follow module order (${modules.length} modules, ${upward.size} allowed sibling reference(s)).`);
