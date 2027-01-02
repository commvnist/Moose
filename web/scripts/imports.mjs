// Checks the web app's import graph: no layer inversions and no new runtime
// import cycles. Part of `npm run check`.
//
// Layers (from the outside in):
//   worker  worker.ts, worker/ services, *Worker.ts, *.worker.ts and
//           noiseWorklet.ts: run in a worker or worklet, away from the page.
//           They may import shared, core and worker modules, never the page's
//           glue or UI.
//   ui      .tsx files and src/ui, src/icons, src/calls and src/log. They may
//           import anything, but may only import worker modules for their
//           types (a worker belongs behind `new Worker(new URL(...))`).
//   page    client.ts and session.ts: the page's bridge to the worker and the
//           signed-in page state. Like UI, they may import shared, core and UI.
//   core    every other .ts file: page logic and browser helpers. They may
//           import shared and core modules, never UI or page modules (the
//           exceptions below are pre-existing and pinned so no new ones are
//           added), and may launch a worker with `new Worker(new URL(...))`
//           without importing it.
//   shared  src/shared: pure code both the worker and the page import. It
//           imports only shared modules (and may launch a worker by URL),
//           never the worker, ui, page or core layers on either side.
//
// Cycles are checked over runtime edges only (value imports, dynamic
// imports and worker launches). Type-only imports are erased at build time;
// they still have to respect the layers. The cycles in LEGACY_CYCLES are
// today's, pinned as whole strongly connected components: cutting one or
// moving a file out of one is progress and should replace its entry here; a
// new file in one or a new cycle fails until it is broken or listed here.
// Step 10 of the modularization plan cuts these page cycles.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const SRC = process.env.MOOSE_WEB_SRC
  ? resolve(process.env.MOOSE_WEB_SRC) + "/"
  : fileURLToPath(new URL("../src/", import.meta.url));

/// Files that run off the page's thread.
const WORKER = /^(?:worker|[a-z][A-Za-z0-9]*Worker|[A-Za-z0-9_-]+\.worker|noiseWorklet)\.ts$/;
const UI_DIRS = ["ui/", "icons/", "calls/", "log/"];
const PAGE = new Set(["client.ts", "session.ts"]);

/// Existing imports of a higher layer. Each is a known seam with a reason;
/// adding one is a deliberate change to the module graph.
const LAYER_EXCEPTIONS = new Map([
  // The page's action/client type and the session singleton, used by small
  // helpers before a Platform port takes them (step 10).
  ["activity.ts -> client.ts", "type-only Client parameter"],
  ["appBadge.ts -> client.ts", "type-only Client parameter"],
  ["call.ts -> client.ts", "type-only Client parameter"],
  ["offline.ts -> client.ts", "type-only Client parameter"],
  ["arrive.ts -> session.ts", "reads the page's session singleton"],
  ["drafts.ts -> session.ts", "reads the page's session singleton"],
  ["emoji.ts -> session.ts", "reads the page's session singleton"],
  ["restart.ts -> session.ts", "reads the page's session singleton"],
  ["slice.ts -> session.ts", "reads the page's session singleton"],
  ["steps.ts -> session.ts", "reads the page's session singleton"],
  // Notices and UI navigation/helpers used from core logic.
  ["arrive.ts -> ui/Notice.tsx", "quietly reports a failed request"],
  ["call.ts -> ui/Notice.tsx", "quietly reports a failed request"],
  ["steps.ts -> ui/Notice.tsx", "quietly reports a failed request"],
  ["steps.ts -> Keyboard.tsx", "channel navigation step"],
  ["steps.ts -> ui/back.ts", "back-navigation history step"],
  ["folding.ts -> log/rows.ts", "keeps folded rows equal across refresh"],
  ["memberGroups.ts -> ui/runs.ts", "builds member run rows"],
  ["memberGroups.ts -> unnamed.tsx", "names members for run rows"],
]);

/// Today's runtime import cycles, each the exact set of files in one strongly
/// connected component. Keep sorted. These are page imports to cut in step 10;
/// cut one down rather than adding to it.
const LEGACY_CYCLES = [];

function layerOf(file) {
  const base = file.slice(file.lastIndexOf("/") + 1);
  if (file.startsWith("worker/")) return "worker";
  if (WORKER.test(base)) return "worker";
  if (file.startsWith("shared/")) return "shared";
  if (file.endsWith(".tsx") || UI_DIRS.some((dir) => file.startsWith(dir))) return "ui";
  if (PAGE.has(file)) return "page";
  return "core";
}

/// A small TypeScript lexer: enough to find import/export declarations,
/// dynamic imports and `new Worker(new URL(...))` without mistaking comments,
/// strings, templates or regexes for code.
function lex(text) {
  const tokens = [];
  let i = 0;
  let line = 1;
  let prev = null;
  const keywordsBeforeRegex = new Set([
    "return", "throw", "case", "delete", "void", "typeof", "instanceof", "in", "of", "new", "do",
    "else", "yield", "await",
  ]);
  const regexAllowed = () => !prev
    || (prev.type === "id" && keywordsBeforeRegex.has(prev.value))
    || (prev.type === "punct" && !")]}".includes(prev.value));
  const push = (token) => {
    tokens.push(token);
    prev = token;
  };
  const skipString = (quote) => {
    const start = i;
    const startLine = line;
    i++;
    let value = "";
    while (i < text.length) {
      const c = text[i];
      if (c === "\\") {
        const next = text[i + 1];
        // A backslash-newline continues a JS string, but never a JSX
        // attribute or text quote; handle it only when a closing quote is
        // found on the continued line.
        if (next === "\n") line++;
        value += next === "n" ? "\n" : next === "t" ? "\t" : next ?? "";
        i += 2;
        continue;
      }
      if (c === quote) { i++; return { value, start }; }
      // A JS/TS string cannot contain a raw newline. JSX text can contain a
      // lone apostrophe ("Don't"), so stop trying to read it as a string
      // rather than swallowing the rest of the file and its imports.
      if (c === "\n") { i = start; line = startLine; return null; }
      value += c;
      i++;
    }
    i = start;
    line = startLine;
    return null;
  };
  const skipTemplate = () => {
    i++;
    while (i < text.length) {
      const c = text[i];
      if (c === "\\") { if (text[i + 1] === "\n") line++; i += 2; continue; }
      if (c === "`") { i++; return; }
      if (c === "\n") line++;
      i++;
    }
  };
  const skipRegex = () => {
    i++;
    let inClass = false;
    while (i < text.length) {
      const c = text[i];
      if (c === "\\") { i += 2; continue; }
      if (c === "\n") { line++; return false; }
      if (c === "[") inClass = true;
      else if (c === "]") inClass = false;
      else if (c === "/" && !inClass) {
        i++;
        while (i < text.length && /[a-z]/i.test(text[i])) i++;
        return true;
      }
      i++;
    }
    return false;
  };
  while (i < text.length) {
    const c = text[i];
    if (c === "\n") { line++; i++; continue; }
    if (/\s/.test(c)) { i++; continue; }
    if (text.startsWith("//", i)) {
      const nl = text.indexOf("\n", i);
      i = nl < 0 ? text.length : nl;
      continue;
    }
    if (text.startsWith("/*", i)) {
      const end = text.indexOf("*/", i + 2);
      const stop = end < 0 ? text.length : end + 2;
      line += (text.slice(i, stop).match(/\n/g) ?? []).length;
      i = stop;
      continue;
    }
    if (c === '"' || c === "'") {
      const at = i;
      const str = skipString(c);
      if (!str) {
        push({ type: "punct", value: c, line, at });
        i++;
        continue;
      }
      push({ type: "str", value: str.value, line, at });
      continue;
    }
    if (c === "`") {
      const at = i;
      skipTemplate();
      push({ type: "tpl", value: "", line, at });
      continue;
    }
    if (c === "/" && regexAllowed() && skipRegex()) {
      push({ type: "regex", value: "", line, at: i });
      continue;
    }
    if (/[A-Za-z_$]/.test(c)) {
      const at = i;
      i++;
      while (i < text.length && /[\w$]/.test(text[i])) i++;
      push({ type: "id", value: text.slice(at, i), line, at });
      continue;
    }
    if (/[0-9]/.test(c)) {
      const at = i;
      i++;
      while (i < text.length && /[\w.]/.test(text[i])) i++;
      push({ type: "num", value: text.slice(at, i), line, at });
      continue;
    }
    if (c === "/" && text[i + 1] === "=") {
      push({ type: "punct", value: "/=", line, at: i });
      i += 2;
      continue;
    }
    push({ type: "punct", value: c, line, at: i });
    i++;
  }
  return tokens;
}

/// Splits the inside of `{ ... }` at top-level commas.
function braceParts(tokens, open, close) {
  const parts = [];
  let current = [];
  let depth = 0;
  for (let i = open + 1; i < close; i++) {
    const tok = tokens[i];
    if (tok.type === "punct" && "{[(".includes(tok.value)) depth++;
    if (tok.type === "punct" && "}])".includes(tok.value)) depth--;
    if (tok.type === "punct" && tok.value === "," && depth === 0) {
      if (current.length) parts.push(current);
      current = [];
    } else current.push(tok);
  }
  if (current.length) parts.push(current);
  return parts;
}

/// Whether named import/export specifiers are all `type` specifiers.
function allTypeSpecifiers(parts) {
  return parts.length > 0 && parts.every((part) => part[0]?.type === "id" && part[0].value === "type"
    && !(part[1]?.type === "id" && part[1].value === "as" && part.length === 2));
}

function matching(tokens, open, left, right) {
  let depth = 0;
  for (let i = open; i < tokens.length; i++) {
    const tok = tokens[i];
    if (tok.type !== "punct") continue;
    if (tok.value === left) depth++;
    else if (tok.value === right && --depth === 0) return i;
  }
  return -1;
}

function scanImports(text) {
  const tokens = lex(text);
  const found = [];
  const add = (spec, kind, line, spawn = false) => {
    if (spec) found.push({ spec, kind, line, spawn });
  };
  for (let i = 0; i < tokens.length; i++) {
    const tok = tokens[i];
    if (tok.type !== "id") continue;
    if (tok.value === "import") {
      const next = tokens[i + 1];
      if (!next) continue;
      if (next.type === "punct" && next.value === "(") {
        const arg = tokens[i + 2];
        if (arg?.type === "str") {
          const typeOnly = tokens[i - 1]?.type === "id" && tokens[i - 1].value === "typeof";
          add(arg.value, typeOnly ? "type" : "runtime", tok.line);
        }
        continue;
      }
      if (next.type === "punct" && (next.value === "." || next.value === ":")) continue;
      // Find the module specifier and whether the declaration imports only types.
      let typeOnly = next.type === "id" && next.value === "type";
      let brace = -1;
      if (!typeOnly) {
        for (let j = i + 1; j < Math.min(tokens.length, i + 400); j++) {
          const t = tokens[j];
          if (t.type === "str") {
            add(t.value, typeOnly ? "type" : "runtime", tok.line);
            break;
          }
          if (t.type === "punct" && t.value === ";") break;
          if (t.type === "punct" && t.value === "{" && brace < 0) {
            brace = j;
            const close = matching(tokens, j, "{", "}");
            if (close > j && allTypeSpecifiers(braceParts(tokens, j, close))) typeOnly = true;
            j = close > j ? close : j;
          }
        }
      } else {
        for (let j = i + 2; j < Math.min(tokens.length, i + 400); j++) {
          const t = tokens[j];
          if (t.type === "str") { add(t.value, "type", tok.line); break; }
          if (t.type === "punct" && t.value === ";") break;
          if (t.type === "punct" && t.value === "{" && brace < 0) {
            const close = matching(tokens, j, "{", "}");
            if (close > j) j = close;
          }
        }
      }
      continue;
    }
    if (tok.value === "export") {
      let j = i + 1;
      let typeOnly = false;
      if (tokens[j]?.type === "id" && tokens[j].value === "type") { typeOnly = true; j++; }
      const lead = tokens[j];
      if (!lead || lead.type !== "punct" || !["{", "*"].includes(lead.value)) continue;
      if (lead.value === "{") {
        const close = matching(tokens, j, "{", "}");
        if (close < 0) continue;
        if (!typeOnly && allTypeSpecifiers(braceParts(tokens, j, close))) typeOnly = true;
        if (tokens[close + 1]?.type === "id" && tokens[close + 1].value === "from"
          && tokens[close + 2]?.type === "str") {
          add(tokens[close + 2].value, typeOnly ? "type" : "runtime", tok.line);
        }
      } else if (lead.value === "*") {
        // export * from "..." or export * as name from "..."
        let k = j + 1;
        if (tokens[k]?.type === "id" && tokens[k].value === "as") k += 2;
        if (tokens[k]?.type === "id" && tokens[k].value === "from" && tokens[k + 1]?.type === "str") {
          add(tokens[k + 1].value, typeOnly ? "type" : "runtime", tok.line);
        }
      }
      continue;
    }
    if (tok.value === "new") {
      const [worker, open, construct, url, urlOpen, spec] = tokens.slice(i + 1, i + 7);
      if (worker?.type === "id" && worker.value === "Worker"
        && open?.type === "punct" && open.value === "("
        && construct?.type === "id" && construct.value === "new"
        && url?.type === "id" && url.value === "URL"
        && urlOpen?.type === "punct" && urlOpen.value === "("
        && spec?.type === "str") {
        add(spec.value, "runtime", tok.line, true);
      }
    }
  }
  // JSX text can still contain two apostrophes on one line ("Don't can't")
  // that look like a string to the lexer. Scan the raw text for the two
  // runtime forms the layer check cares about and add any the token scan
  // missed (deduplicated by line, kind and specifier).
  const seen = new Set(found.map((f) => `${f.line}:${f.kind}:${f.spec}:${f.spawn}`));
  const rawDynamic = /\bimport\s*\(\s*["']([^"']+)["']\s*\)/g;
  for (const match of text.matchAll(rawDynamic)) {
    const at = text.slice(0, match.index).split("\n").length;
    const typeOnly = /\btypeof\s*$/.test(text.slice(Math.max(0, match.index - 16), match.index));
    const key = `${at}:${typeOnly ? "type" : "runtime"}:${match[1]}:false`;
    if (!seen.has(key)) { seen.add(key); found.push({ spec: match[1], kind: typeOnly ? "type" : "runtime", line: at, spawn: false }); }
  }
  const rawWorker = /new\s+Worker\s*\(\s*new\s+URL\s*\(\s*["']([^"']+)["']/g;
  for (const match of text.matchAll(rawWorker)) {
    const at = text.slice(0, match.index).split("\n").length;
    if (found.some((f) => f.spawn && f.spec === match[1])) continue;
    found.push({ spec: match[1], kind: "runtime", line: at, spawn: true });
  }
  return found;
}

const files = readdirSync(SRC, { recursive: true })
  .filter((f) => /\.tsx?$/.test(f))
  .map((f) => f.split(sep).join("/"))
  .sort();
const fileSet = new Set(files);
const edges = [];
const unresolved = [];
const importsByFile = new Map();
const rawImportsByFile = new Map();
const textByFile = new Map();

function resolveLocal(from, spec) {
  if (!spec.startsWith(".") && !spec.startsWith("/")) return null;
  const clean = spec.split(/[?#]/)[0];
  const query = spec.slice(clean.length);
  // Vite asset queries and stylesheets are not TS modules.
  if (query || /\.(?:css|wasm|txt|md|json|svg|png|jpe?g|gif|webp|woff2?)$/i.test(clean)) return null;
  if (clean.startsWith("/")) return null;
  const base = resolve(SRC, dirname(from), clean);
  const tries = [base, `${base}.ts`, `${base}.tsx`, resolve(base, "index.ts"), resolve(base, "index.tsx")];
  for (const candidate of tries) {
    if (existsSync(candidate) && /\.tsx?$/.test(candidate)) {
      const rel = relative(SRC, candidate).split(sep).join("/");
      if (fileSet.has(rel)) return rel;
    }
  }
  // The WASM bindings are generated into src/wasm by the build.
  if (/^(?:\.\.\/)*(?:wasm\/|\.\/wasm\/)/.test(spec) || spec.includes("/wasm/")) return null;
  return false;
}

for (const file of files) {
  const text = readFileSync(resolve(SRC, file), "utf8");
  textByFile.set(file, text);
  const rawImports = scanImports(text);
  rawImportsByFile.set(file, rawImports);
  const list = [];
  for (const imp of rawImports) {
    const target = resolveLocal(file, imp.spec);
    if (target === false) {
      unresolved.push(`${file}:${imp.line} imports "${imp.spec}", which does not resolve`);
      continue;
    }
    if (!target) continue;
    const edge = { from: file, to: target, kind: imp.kind, spawn: imp.spawn, line: imp.line };
    edges.push(edge);
    list.push(edge);
  }
  importsByFile.set(file, list);
}

const violations = [];
const usedExceptions = new Set();
for (const edge of edges) {
  if (edge.spawn) {
    if (layerOf(edge.to) !== "worker") {
      violations.push(`${edge.from}:${edge.line} launches ${edge.to} as a worker, but it is not named as a worker entry`);
    }
    continue;
  }
  const from = layerOf(edge.from);
  const to = layerOf(edge.to);
  const exceptionKey = `${edge.from} -> ${edge.to}`;
  const exception = LAYER_EXCEPTIONS.get(exceptionKey);
  if (exception) usedExceptions.add(exceptionKey);
  if (from === "worker" && (to === "ui" || to === "page")) {
    violations.push(`${edge.from}:${edge.line} (worker) imports ${edge.to} (${to})`);
  } else if (from === "shared" && to !== "shared") {
    violations.push(`${edge.from}:${edge.line} (shared) imports ${edge.to} (${to})`);
  } else if (from === "core" && (to === "ui" || to === "page" || to === "worker") && !exception) {
    violations.push(`${edge.from}:${edge.line} (core) imports ${edge.to} (${to})`);
  } else if ((from === "ui" || from === "page") && to === "worker" && edge.kind === "runtime") {
    violations.push(`${edge.from}:${edge.line} (${from}) imports worker ${edge.to} at runtime; import its types only or launch it`);
  }
}

// Tarjan's strongly connected components over runtime edges.
const nodes = files;
const adjacency = new Map(nodes.map((file) => [file, []]));
for (const edge of edges) {
  if (edge.kind === "runtime") adjacency.get(edge.from).push(edge.to);
}
for (const list of adjacency.values()) list.sort();
let nextIndex = 0;
const index = new Map();
const low = new Map();
const stack = [];
const onStack = new Set();
const components = [];
function connect(v) {
  index.set(v, nextIndex);
  low.set(v, nextIndex);
  nextIndex++;
  stack.push(v);
  onStack.add(v);
  for (const w of adjacency.get(v)) {
    if (!index.has(w)) {
      connect(w);
      low.set(v, Math.min(low.get(v), low.get(w)));
    } else if (onStack.has(w)) {
      low.set(v, Math.min(low.get(v), index.get(w)));
    }
  }
  if (low.get(v) === index.get(v)) {
    const component = [];
    for (;;) {
      const w = stack.pop();
      onStack.delete(w);
      component.push(w);
      if (w === v) break;
    }
    if (component.length > 1 || adjacency.get(v).includes(v)) components.push(component.sort());
  }
}
for (const node of nodes) if (!index.has(node)) connect(node);

const legacy = new Set(LEGACY_CYCLES.map((cycle) => [...cycle].sort().join("\n")));
const newCycles = components.filter((component) => !legacy.has(component.join("\n")));
const staleExceptions = [...LAYER_EXCEPTIONS.keys()].filter((key) => !usedExceptions.has(key));
const componentKeys = new Set(components.map((component) => component.join("\n")));
const staleCycles = LEGACY_CYCLES.map((cycle) => [...cycle].sort()).filter((cycle) => !componentKeys.has(cycle.join("\n")));

// A short concrete path through a new cycle, to make the failure actionable.
function cyclePath(component) {
  const inComponent = new Set(component);
  const seen = new Map();
  let found = null;
  function visit(node, path) {
    if (found) return;
    if (seen.has(node)) {
      const start = path.indexOf(node);
      if (path.length - start > 1) found = path.slice(start).concat(node);
      return;
    }
    seen.set(node, true);
    path.push(node);
    for (const next of adjacency.get(node) ?? []) {
      if (!inComponent.has(next)) continue;
      visit(next, path);
      if (found) return;
    }
    path.pop();
  }
  visit(component[0], []);
  return found ?? component.slice(0, 2).concat(component[0]);
}


// Ratchets: upper limits. A rise or a new entry fails; a count below its pin,
// or a pinned entry that is gone, passes.
const PINS = {
  "worker": {
    "lines": 17214,
    "let": 102,
    "var": 0,
    "Map": 26,
    "Set": 23,
    "asUnknownAs": 2
  },
  "platformGlobals": {},
  "vitePackaged": {
    "offline.ts": 3,
    "shared/disk.ts": 1,
    "shared/ways.ts": 1
  },
  "bridgeImports": {
    "App.tsx -> appServers.ts": 1,
    "App.tsx -> system.ts": 1,
    "MachineNotices.tsx -> log/opened.ts": 1,
    "Setup.tsx -> log/opened.ts": 1,
    "call.ts -> offline.ts": 1,
    "calls/live.ts -> phoneCall.ts": 1,
    "client.ts -> offline.ts": 1,
    "client.ts -> system.ts": 1,
    "conversation/Conversation.tsx -> log/opened.ts": 1,
    "desktop.ts -> appServers.ts": 1,
    "deviceLock.tsx -> system.ts": 1,
    "entry/Damaged.tsx -> system.ts": 1,
    "entry/SignedOut.tsx -> appServers.ts": 1,
    "entry/Unlock.tsx -> system.ts": 1,
    "fetched.ts -> offline.ts": 1,
    "log/Files.tsx -> log/opened.ts": 1,
    "log/MessageRow.tsx -> log/opened.ts": 1,
    "log/Viewer.tsx -> log/opened.ts": 1,
    "main.tsx -> offline.ts": 1,
    "notify.tsx -> phonePush.ts": 1,
    "passkey.ts -> phonePasskey.ts": 1,
    "phonePush.ts -> shared/disk.ts": 1,
    "shared/moveTries.ts -> shared/disk.ts": 1,
    "shared/store/connection.ts -> shared/disk.ts": 1,
    "shared/store/history.ts -> shared/disk.ts": 1,
    "shared/store/account.ts -> shared/disk.ts": 1,
    "shared/store/account.ts -> shared/ways.ts": 1,
    "shared/ways.ts -> shared/disk.ts": 1,
    "shell/AddServer.tsx -> appServers.ts": 1,
    "shell/MoveNotices.tsx -> appServers.ts": 1,
    "shell/ServerRail.tsx -> appServers.ts": 1,
    "system.ts -> shared/disk.ts": 1,
    "typedName.ts -> shared/disk.ts": 1,
    "worker.ts -> shared/disk.ts": 1,
    "worker.ts -> shared/ways.ts": 1,
    "worker/files.ts -> shared/ways.ts": 1,
    "worker/openSignUp.ts -> shared/ways.ts": 1,
    "worker/placing.ts -> shared/ways.ts": 1,
    "worker/probe.ts -> shared/ways.ts": 1,
    "worker/profiles.ts -> shared/ways.ts": 1,
    "worker/state.ts -> shared/ways.ts": 1,
    "worker/storage.ts -> shared/disk.ts": 1,
    "worker/transport.ts -> shared/ways.ts": 1
  },
  "platformReads": {
    "App.tsx": 12,
    "HelpFromFriends.tsx": 1,
    "HomeScreen.tsx": 1,
    "Passkeys.tsx": 1,
    "PlaceMenu.tsx": 1,
    "Privacy.tsx": 2,
    "Settings.tsx": 2,
    "Setup.tsx": 1,
    "WayIn.tsx": 1,
    "client.ts": 4,
    "deviceLock.tsx": 2,
    "devices.tsx": 2,
    "entry/Damaged.tsx": 2,
    "entry/Onboarding.tsx": 3,
    "keep.ts": 2,
    "noPasskeys.ts": 1,
    "notify.tsx": 1,
    "passkey.ts": 1,
    "system.ts": 2,
    "typedName.ts": 3,
    "ui/Scanner.tsx": 3
  },
  "uiImports": {
    "ui/Avatar.tsx -> session.ts": 1,
    "ui/MoveTo.tsx -> client.ts": 1,
    "ui/Notice.tsx -> shared/protocol.ts": 1,
    "ui/Scanner.tsx -> platform/index.ts": 1,
    "ui/Scanner.tsx -> wasm": 1,
    "ui/listsHere.ts -> shared/protocol.ts": 1,
    "ui/listsHere.ts -> session.ts": 1,
    "ui/webhookLinks.ts -> client.ts": 1,
    "ui/webhookLinks.ts -> shared/protocol.ts": 1
  }
};

const WORKER_FILE = "worker.ts";
/// What the worker's features stand on: these import no feature, which is every
/// other module in worker/.
const WORKER_BASE = new Set(["worker/state.ts", "worker/conn.ts", "worker/hub.ts"]);
const PLATFORM_READ_FIELDS = new Set(["name", "inApp", "inPhoneApp", "packaged"]);
const BRIDGE_MODULES = new Set([
  "appServers.ts", "desktop.ts", "finger.ts", "phoneCall.ts", "phoneMove.ts",
  "phonePasskey.ts", "phonePush.ts", "system.ts", "log/opened.ts", "offline.ts",
  "shared/disk.ts", "shared/ways.ts",
]);

function workerCounts(text) {
  const tokens = lex(text);
  const lines = text.split("\n").length - (text.endsWith("\n") ? 1 : 0);
  const counts = { lines, let: 0, var: 0, Map: 0, Set: 0, asUnknownAs: (text.match(/\bas\s+unknown\s+as\b/g) ?? []).length };
  let depth = 0;
  for (let i = 0; i < tokens.length; i++) {
    const tok = tokens[i];
    if (tok.type === "punct" && tok.value === "{") { depth++; continue; }
    if (tok.type === "punct" && tok.value === "}") { depth = Math.max(0, depth - 1); continue; }
    if (depth === 0 && tok.type === "id" && ["let", "var", "Map", "Set"].includes(tok.value)) {
      counts[tok.value]++;
    }
  }
  return counts;
}

function platformCounts(file, text) {
  if (file.startsWith("platform/")) return null;
  const tokens = lex(text);
  const globals = [];
  const vite = [];
  const reads = [];
  for (let i = 0; i < tokens.length; i++) {
    const tok = tokens[i];
    if (tok.type === "id" && /^moose[A-Z]/.test(tok.value)) globals.push(tok.value);
    if (tok.type === "id" && tok.value === "VITE_MOOSE_PACKAGED") vite.push(tok.value);
    if (tok.type === "id" && tok.value === "platform") {
      let j = i + 1;
      if (tokens[j]?.type === "punct" && tokens[j].value === "?") j++;
      if (tokens[j]?.type === "punct" && tokens[j].value === "."
        && tokens[j + 1]?.type === "id" && PLATFORM_READ_FIELDS.has(tokens[j + 1].value)) {
        reads.push(tokens[j + 1].value);
      }
    }
    if (tok.type === "punct" && tok.value === "=" && tokens[i + 1]?.type === "id"
      && tokens[i + 1].value === "platform" && tokens[i - 1]?.type === "punct" && tokens[i - 1].value === "}") {
      let depth = 0;
      let open = -1;
      for (let j = i - 1; j >= 0; j--) {
        if (tokens[j].type === "punct" && tokens[j].value === "}") depth++;
        if (tokens[j].type === "punct" && tokens[j].value === "{" && --depth === 0) { open = j; break; }
      }
      if (open >= 0) {
        for (let j = open + 1; j < i - 1; j++) {
          if (tokens[j].type === "id" && PLATFORM_READ_FIELDS.has(tokens[j].value)) reads.push(tokens[j].value);
        }
      }
    }
  }
  // What was taken from `platform` under a name of its own asks it again at
  // every use: `const { inApp } = platform` and `const x = platform.inApp`.
  const names = new Map();
  for (let i = 0; i < tokens.length; i++) {
    if (tokens[i].value !== "platform" || tokens[i - 1]?.value !== "=") continue;
    if (tokens[i + 1]?.value === "." && PLATFORM_READ_FIELDS.has(tokens[i + 2]?.value) && tokens[i - 2]?.type === "id") {
      names.set(tokens[i - 2].value, i - 2);
    }
    if (tokens[i - 2]?.value !== "}") continue;
    for (let j = i - 3; j >= 0 && tokens[j].value !== "{"; j--) {
      if (PLATFORM_READ_FIELDS.has(tokens[j].value) && tokens[j - 1]?.value !== ":") {
        const renamed = tokens[j + 1]?.value === ":";
        names.set(tokens[renamed ? j + 2 : j].value, renamed ? j + 2 : j);
      }
    }
  }
  for (let i = 0; i < tokens.length; i++) {
    const tok = tokens[i];
    if (tok.type !== "id" || !names.has(tok.value) || names.get(tok.value) === i) continue;
    // Not a member of something else, nor the key of an object.
    if (tokens[i - 1]?.value === "." && tokens[i - 2]?.value !== ".") continue;
    if (tokens[i + 1]?.value === ":" && ["{", ","].includes(tokens[i - 1]?.value)) continue;
    reads.push(tok.value);
  }
  return { globals, vite, reads };
}

function uiImportTarget(file, imp) {
  const target = resolveLocal(file, imp.spec);
  if (target === false) return null;
  if (target === "client.ts" || target === "session.ts") return target;
  if (target === "shared/protocol.ts" || (target && target.startsWith("shared/protocol/"))) return target;
  if (target && target.startsWith("platform/")) return target;
  if (target && target.startsWith("wasm/")) return target;
  if (/(?:^|\/)wasm\//.test(imp.spec) || imp.spec.includes("/wasm/")) return "wasm";
  return null;
}

const actualPins = {
  worker: workerCounts(textByFile.get(WORKER_FILE)),
  platformGlobals: {},
  vitePackaged: {},
  bridgeImports: {},
  platformReads: {},
  uiImports: {},
};
for (const file of files) {
  const platform = platformCounts(file, textByFile.get(file));
  if (platform) {
    if (platform.globals.length) actualPins.platformGlobals[file] = platform.globals.length;
    if (platform.vite.length) actualPins.vitePackaged[file] = platform.vite.length;
    if (platform.reads.length) actualPins.platformReads[file] = platform.reads.length;
  }
}
for (const edge of edges) {
  if (!edge.from.startsWith("platform/") && BRIDGE_MODULES.has(edge.to)) {
    const key = `${edge.from} -> ${edge.to}`;
    actualPins.bridgeImports[key] = (actualPins.bridgeImports[key] ?? 0) + 1;
  }
  if (edge.from.startsWith("worker/") && edge.to === "worker.ts") {
    violations.push(`${edge.from}:${edge.line} imports worker.ts; worker services must not import the router`);
  }
  if (WORKER_BASE.has(edge.from) && edge.to.startsWith("worker/") && !WORKER_BASE.has(edge.to)) {
    violations.push(`${edge.from}:${edge.line} imports ${edge.to}; state, conn and hub import no feature`);
  }
}
for (const file of files) {
  if (!file.startsWith("ui/")) continue;
  for (const imp of rawImportsByFile.get(file)) {
    const target = uiImportTarget(file, imp);
    if (!target) continue;
    const key = `${file} -> ${target}`;
    actualPins.uiImports[key] = (actualPins.uiImports[key] ?? 0) + 1;
  }
}
if (process.argv.includes("--print-pins")) {
  console.log(JSON.stringify(actualPins, null, 2));
  process.exit(0);
}

const pinProblems = [];
function pinMap(label, actual, expected) {
  for (const [key, count] of Object.entries(actual)) {
    const want = expected[key];
    if (want === undefined) pinProblems.push(`${label}: new entry ${key} (${count}); the count may not rise`);
    else if (count > want) pinProblems.push(`${label}: ${key} rose from ${want} to ${count}`);
  }
}
if (!PINS.worker) {
  pinProblems.push("worker.ts pins are missing");
} else {
  for (const key of ["lines", "let", "var", "Map", "Set", "asUnknownAs"]) {
    if (actualPins.worker[key] > PINS.worker[key]) {
      pinProblems.push(`worker.ts ${key}: rose from ${PINS.worker[key]} to ${actualPins.worker[key]}`);
    }
  }
  pinMap("platform moose* globals", actualPins.platformGlobals, PINS.platformGlobals ?? {});
  pinMap("VITE_MOOSE_PACKAGED", actualPins.vitePackaged, PINS.vitePackaged ?? {});
  pinMap("platform bridge imports", actualPins.bridgeImports, PINS.bridgeImports ?? {});
  pinMap("platform field reads", actualPins.platformReads, PINS.platformReads ?? {});
  pinMap("ui imports", actualPins.uiImports, PINS.uiImports ?? {});
}
const failed = violations.length > 0 || unresolved.length > 0 || newCycles.length > 0
  || staleExceptions.length > 0 || staleCycles.length > 0 || pinProblems.length > 0;
if (failed) {
  const lines = [];
  if (unresolved.length) {
    lines.push("Unresolved relative imports:");
    for (const line of unresolved) lines.push(`  ${line}`);
  }
  if (pinProblems.length) {
    lines.push("Ratchets rose:");
    for (const line of pinProblems) lines.push(`  ${line}`);
  }
  if (staleExceptions.length) {
    lines.push("Stale LAYER_EXCEPTIONS entries (the edge or violation is gone; remove them):");
    for (const key of staleExceptions) lines.push(`  ${key}: ${LAYER_EXCEPTIONS.get(key)}`);
  }
  if (staleCycles.length) {
    lines.push("Stale LEGACY_CYCLES entries (the cycle is gone; remove them):");
    for (const cycle of staleCycles) lines.push(`  ${cycle.join(" -> ")}`);
  }
  if (violations.length) {
    lines.push("Import layering violations (workers may not import UI/page; shared may only import shared; core may not import UI/page/worker; UI/page may not import a worker at runtime):");
    for (const line of violations) lines.push(`  ${line}`);
    lines.push("Move shared code down, pass it through the module's host, or add a deliberate LAYER_EXCEPTIONS entry with its reason.");
  }
  if (newCycles.length) {
    lines.push("New runtime import cycles:");
    for (const component of newCycles) {
      lines.push(`  ${cyclePath(component).join(" -> ")}`);
      lines.push(`    (${component.length} files in this component)`);
    }
    lines.push("Break the cycle (or, only for existing work, pin the exact component in LEGACY_CYCLES with its reason).");
  }
  console.error(lines.join("\n"));
  process.exit(1);
}
console.log(`Web imports respect their layers and only the ${components.length} known runtime cycle(s) remain (${files.length} files).`);
