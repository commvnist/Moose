// Finds requests to the worker whose failure nobody would hear of. What a
// person asked for goes through `orSay` where nothing beside it tells how it
// went, what the app does by itself through `quietly` (both in
// src/ui/Notice.tsx); anything else handles the failure on the spot. Part of
// `npm run check`.
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const SRC = fileURLToPath(new URL("../src/", import.meta.url));
/// A statement, or an arrow's `void`, that begins with a request.
const ASKED = /(?:(?<=[;{}]\s*(?:\/\/[^\n]*\s*)*)|\bvoid\s+)\b(?:this\.)?client\s*\.request\b[^(]*/g;

/// Where the bracket that opens at `at` closes, and how many commas stand
/// directly in it.
function closing(text, at) {
  let commas = 0;
  let quote = null;
  for (let i = at, depth = 0; i < text.length; i++) {
    const c = text[i];
    if (quote) {
      if (c === "\\") i++;
      else if (c === quote) quote = null;
    } else if (c === '"' || c === "`") quote = c;
    else if ("([{".includes(c)) depth++;
    else if (")]}".includes(c)) {
      if (--depth === 0) return { end: i + 1, commas: /,\s*$/.test(text.slice(at, i)) ? commas - 1 : commas };
    } else if (c === "," && depth === 1) commas++;
  }
  return { end: text.length, commas };
}

/// Whether what follows the call at `at` hears of a failure.
function heard(text, at) {
  let { end } = closing(text, at);
  for (;;) {
    const next = /^\s*(?:\/\/[^\n]*\n\s*)*\.(\w+)(?:<[^>]*>)?\(/.exec(text.slice(end, end + 400));
    if (!next) return false;
    const call = closing(text, end + next[0].length - 1);
    if (next[1] === "catch" || (next[1] === "then" && call.commas === 1)) return true;
    end = call.end;
  }
}

const wrong = [];
for (const file of readdirSync(SRC, { recursive: true }).filter((f) => /\.tsx?$/.test(f))) {
  const text = readFileSync(SRC + file, "utf8");
  for (const { 0: found, index } of text.matchAll(ASKED)) {
    if (!heard(text, index + found.length)) wrong.push(`src/${file}:${text.slice(0, index + found.length).split("\n").length}`);
  }
}
if (wrong.length > 0) {
  console.error(`Nobody hears when these requests fail; use orSay or quietly (src/ui/Notice.tsx):\n${wrong.map((w) => `  ${w}`).join("\n")}`);
  process.exit(1);
}
