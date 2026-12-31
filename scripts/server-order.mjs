// Checks that server service references follow the design order, lowest first:
// config, accounts, directory, community, delivery, media, calls, notify,
// presence, reports, federation, health. Shared adapters (db, bus, told,
// error) sit below; edge/router files above.
//
// It resolves `crate::` paths (including grouped `use crate::{...}` trees and
// the aliases re-exported by lib.rs), grouped module paths, and calls through
// `App` fields, and pins today's exact upward calls and `App` field count.
// A rise or a stale entry fails.
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { stripTestModules } from "./table-writers.mjs";

const SRC = process.env.MOOSE_SERVER_SRC
  ? resolve(process.env.MOOSE_SERVER_SRC)
  : fileURLToPath(new URL("../crates/server/src/", import.meta.url));

const ORDER = ["config", "accounts", "directory", "community", "delivery", "media", "calls", "notify", "presence", "reports", "federation", "health"];
const RANK = new Map(ORDER.map((service, index) => [service, index]));
RANK.set("shared", -1);
RANK.set("edge", ORDER.length);
RANK.set("root", -1);

const APP_FIELD_OWNER = {
  accounts: "accounts", places: "accounts", doors: "accounts", helper_inbox: "accounts", in_use: "accounts",
  inbox: "directory", elsewhere: "directory", newcomers: "directory",
  community: "community", spaces: "community",
  delivery: "delivery", assembling: "delivery", assembling_by: "delivery", tokens: "delivery",
  webhook_posts: "delivery", webhook_misses: "delivery",
  media: "media", missing_files: "media",
  calls: "calls", ticket_limits: "calls", probe_limits: "calls",
  push: "notify", lines: "notify", missed: "notify",
  presence: "presence", statuses: "presence",
  reports: "reports",
  server: "federation", peers: "federation", network: "federation", homes: "federation",
  relay_waits: "federation", move_checks: "federation", relay_joins: "federation",
  relay_room: "federation", relay_streams: "federation", peer_ip_limits: "federation",
  peer_limits: "federation", relay_ip_limits: "federation", relay_limits: "federation",
  copies: "federation", copying: "federation", pulls: "federation", waited: "federation", gathered: "federation",
  sign_ins: "edge", signing_in: "edge", sockets: "edge", allowances: "edge", large_replies: "edge",
  open_replies: "edge", large_by_member: "edge",
  unable: "health",
  config: "shared", pool: "shared", events: "shared", bus: "shared", stopping: "shared", swept: "shared",
};

const PINS = {
  "appFields": 59,
  "upward": {
    "accounts -> community": 29,
    "accounts -> edge": 10,
    "accounts -> directory": 14,
    "accounts -> health": 3,
    "accounts -> federation": 11,
    "accounts -> notify": 7,
    "accounts -> delivery": 1,
    "accounts -> presence": 1,
    "accounts -> calls": 2,
    "accounts -> media": 1,
    "shared -> edge": 2,
    "shared -> health": 8,
    "shared -> delivery": 2,
    "shared -> notify": 4,
    "shared -> presence": 14,
    "shared -> community": 4,
    "calls -> health": 4,
    "calls -> federation": 11,
    "calls -> edge": 7,
    "community -> federation": 16,
    "community -> delivery": 2,
    "community -> edge": 1,
    "community -> presence": 4,
    "community -> media": 1,
    "community -> health": 1,
    "shared -> config": 1,
    "shared -> accounts": 1,
    "delivery -> health": 5,
    "delivery -> media": 12,
    "delivery -> federation": 6,
    "delivery -> edge": 8,
    "delivery -> reports": 1,
    "delivery -> calls": 2,
    "delivery -> notify": 1,
    "directory -> health": 3,
    "directory -> community": 5,
    "directory -> edge": 3,
    "directory -> notify": 2,
    "federation -> edge": 25,
    "federation -> health": 7,
    "media -> edge": 4,
    "media -> health": 4,
    "notify -> edge": 5,
    "notify -> health": 2,
    "notify -> federation": 5,
    "health -> edge": 3,
    "presence -> federation": 2,
    "reports -> health": 1
  }
};

function blank(text) {
  return text.replace(/[^\n]/g, " ");
}

/// Replaces comments, strings and raw strings with spaces, keeping newlines.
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

function matchingBrace(text, open) {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === "{") depth++;
    else if (text[i] === "}" && --depth === 0) return i;
  }
  return -1;
}

function filesUnder(dir, base = "") {
  const files = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const rel = base ? `${base}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...filesUnder(resolve(dir, entry.name), rel));
    else if (entry.name.endsWith(".rs")) files.push(rel);
  }
  return files;
}

function serviceOfFile(file) {
  if (file === "operations/config.rs") return "config";
  if (file.startsWith("operations/")) return "health";
  const first = file.split("/")[0].replace(/\.rs$/, "");
  if (first === "account") return "accounts";
  if (first === "directory") return "directory";
  if (first === "community") return "community";
  if (first === "delivery" || first === "renewal") return "delivery";
  if (first === "media") return "media";
  if (first === "calls") return "calls";
  if (first === "notify") return "notify";
  if (first === "presence") return "presence";
  if (first === "reports") return "reports";
  if (first === "federation") return "federation";
  if (["bus.rs", "db.rs", "error.rs", "told.rs", "turns.rs"].includes(file) || first === "db") return "shared";
  if (["gateway.rs", "front.rs", "web.rs", "json.rs", "metered.rs", "hearing.rs", "requests.rs", "android.rs", "open_files.rs"].includes(file)) return "edge";
  if (["lib.rs", "main.rs", "fuzzing.rs"].includes(file)) return "root";
  return null;
}

function splitTopLevel(body) {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < body.length; i++) {
    const c = body[i];
    if (c === "{") depth++;
    else if (c === "}") depth--;
    else if (c === "," && depth === 0) { parts.push(body.slice(start, i)); start = i + 1; }
  }
  parts.push(body.slice(start));
  return parts;
}

function check() {
  const files = filesUnder(SRC).sort();
  const fileTexts = new Map();
  for (const file of files) {
    const text = readFileSync(resolve(SRC, file), "utf8");
    if (["lib.rs", "main.rs", "fuzzing.rs"].includes(file) || file.endsWith("tests.rs") || file.includes("/tests/")) continue;
    fileTexts.set(file, stripTestModules(cleanRust(text)));
  }
  const libText = cleanRust(readFileSync(resolve(SRC, "lib.rs"), "utf8"));

  // Root-module form and lib.rs re-export aliases -> owning service.
  const aliases = new Map();
  for (const match of libText.matchAll(/pub\s+mod\s+([a-z_][a-z0-9_]*)\s*;/g)) {
    const service = serviceOfFile(`${match[1]}.rs`) ?? serviceOfFile(`${match[1]}/mod.rs`);
    if (service) aliases.set(match[1], service);
  }
  for (const match of libText.matchAll(/pub\s+use\s+([a-z_][a-z0-9_]*)::(?:\{([^}]*)\}|([a-z_][a-z0-9_]*))\s*;/g)) {
    const source = match[1];
    const sourceService = serviceOfFile(`${source}.rs`) ?? serviceOfFile(`${source}/mod.rs`);
    if (!sourceService) continue;
    const names = (match[2] ?? match[3]).split(",").map((s) => s.trim().split(/\s+as\s+/)[0].trim()).filter(Boolean);
    for (const name of names) {
      if (source === "operations" && name === "config") aliases.set(name, "config");
      else if (source === "operations") aliases.set(name, "health");
      else aliases.set(name, sourceService);
    }
  }

  const serviceFor = (segments) => {
    for (let n = segments.length; n >= 1; n--) {
      const base = segments.slice(0, n).join("/");
      for (const candidate of [`${base}.rs`, `${base}/mod.rs`]) {
        if (files.includes(candidate)) {
          const service = serviceOfFile(candidate);
          if (service) return service;
        }
      }
    }
    const first = segments[0];
    if (aliases.has(first)) return aliases.get(first);
    return serviceOfFile(`${first}.rs`) ?? serviceOfFile(`${first}/mod.rs`);
  };

  // App fields and their service owners.
  const appStart = /pub\s+struct\s+App\s*\{/.exec(libText);
  const appFields = [];
  if (appStart) {
    const open = libText.indexOf("{", appStart.index);
    const close = matchingBrace(libText, open);
    const body = libText.slice(open + 1, close);
    for (const match of body.matchAll(/(?:pub(?:\([^)]*\))?\s+)?([a-z_][a-z0-9_]*)\s*:(?!:)/g)) appFields.push(match[1]);
  }
  const actual = { appFields: appFields.length, upward: {} };
  const addUp = (from, to, file, line, via) => {
    if (!to || from === to || RANK.get(to) <= RANK.get(from)) return;
    const key = `${from} -> ${to}`;
    actual.upward[key] = (actual.upward[key] ?? 0) + 1;
    return { from, to, file, line, via, key };
  };

  const references = [];
  const unplaced = [];
  for (const [file, text] of fileTexts) {
    const from = serviceOfFile(file);
    if (!from) {
      unplaced.push(`${file} belongs to no service: place it in serviceOfFile`);
      continue;
    }
    const addRef = (segments, index, via) => {
      const to = serviceFor(segments);
      if (!to) return;
      const line = text.slice(0, index).split("\n").length;
      const ref = addUp(from, to, file, line, via);
      if (ref) references.push(ref);
    };
    for (const match of text.matchAll(/\bcrate::([a-z_][a-z0-9_]*(?:::[a-z_][a-z0-9_]*)?)/g)) {
      addRef(match[1].split("::"), match.index, "crate");
    }
    for (const match of text.matchAll(/\buse\s+crate::\{/g)) {
      const open = text.indexOf("{", match.index);
      const close = matchingBrace(text, open);
      if (close < 0) continue;
      for (const part of splitTopLevel(text.slice(open + 1, close))) {
        const m = /^(?:pub(?:\([^)]*\))?\s+)?([a-z_][a-z0-9_]*)\s*(?:::|\{|$)/.exec(part.trim());
        if (!m) continue;
        const field = /^([a-z_][a-z0-9_]*)\s*=\s*App\s*\{/.exec(part.trim());
        if (field) continue;
        addRef([m[1]], match.index, "use");
      }
    }
    for (const match of text.matchAll(/\b(?:self\.)?(?:app|state)\.\s*([a-z_][a-z0-9_]*)\b/g)) {
      const field = match[1];
      const to = APP_FIELD_OWNER[field];
      if (!to) continue;
      const line = text.slice(0, match.index).split("\n").length;
      const ref = addUp(from, to, file, line, `App::${field}`);
      if (ref) references.push(ref);
    }
  }

  if (process.argv.includes("--print-pins")) {
    console.log(JSON.stringify(actual, null, 2));
    process.exit(0);
  }

  const problems = [...unplaced];
  if (!PINS.appFields) problems.push("server pins are missing");
  else {
    if (actual.appFields !== PINS.appFields) {
      problems.push(`App field count: pinned ${PINS.appFields}, now ${actual.appFields}`);
    }
    for (const [key, count] of Object.entries(actual.upward)) {
      const want = PINS.upward?.[key];
      if (want === undefined) problems.push(`upward call: new entry ${key} (${count}); the count may not rise`);
      else if (count > want) problems.push(`upward call: ${key} rose from ${want} to ${count}`);
    }
    for (const [key, want] of Object.entries(PINS.upward ?? {})) {
      const count = actual.upward[key] ?? 0;
      if (count < want) problems.push(`upward call: stale entry ${key} (pinned ${want}, now ${count}); shrink the pin`);
    }
  }
  return { actual, problems, references };
}

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const { problems, references } = check();
  if (process.argv.includes("--print-pins")) process.exit(0);
  if (problems.length) {
    console.error(`Server service references break the order (${ORDER.join(" -> ")}):\n${problems.map((p) => `  ${p}`).join("\n")}`);
    for (const ref of references.slice(0, 3)) {
      console.error(`  e.g. ${ref.file}:${ref.line}: ${ref.from} -> ${ref.to} via ${ref.via}`);
    }
    process.exit(1);
  }
  const { actual } = check();
  console.log(`Server services follow their order (${actual.appFields} App fields, ${Object.keys(actual.upward).length} pinned upward pair(s)).`);
}
