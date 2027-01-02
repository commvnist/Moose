// Checks that a converted module of the client engine doesn't name `Engine`.
// Such a module takes what it needs as arguments, so the compiler keeps it
// from the engine's private fields; this keeps it from taking the engine back
// in. Comments, strings, test files and test modules don't count.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SRC = fileURLToPath(new URL("../crates/client/src/", import.meta.url));
/// Modules of crates/client/src that have been converted. A name is added when
/// its module is.
const CONVERTED = ["requests", "presence", "call", "session", "history", "layout", "group_names", "names", "outbox", "line", "messages", "groups", "wake"];

const blank = (text) => text.replace(/[^\n]/g, " ");

/// Replaces Rust comments, strings and character literals with spaces, keeping
/// newlines and positions.
export function cleanRust(text) {
  let out = "";
  let i = 0;
  const n = text.length;
  while (i < n) {
    let end = i;
    const raw = /^(?:[bc])?r(#*)"/.exec(text.slice(i, i + 32));
    if (text.startsWith("//", i)) {
      const nl = text.indexOf("\n", i);
      end = nl < 0 ? n : nl;
    } else if (text.startsWith("/*", i)) {
      let depth = 0;
      while (end < n) {
        if (text.startsWith("/*", end)) { depth++; end += 2; }
        else if (text.startsWith("*/", end)) { depth--; end += 2; if (depth === 0) break; }
        else end++;
      }
    } else if (raw) {
      const mark = `"${raw[1]}`;
      const close = text.indexOf(mark, i + raw[0].length);
      end = close < 0 ? n : close + mark.length;
    } else if (text[i] === '"' || ((text[i] === "b" || text[i] === "c") && text[i + 1] === '"')) {
      end = i + (text[i] === '"' ? 1 : 2);
      while (end < n && text[end] !== '"') end += text[end] === "\\" ? 2 : 1;
      end = Math.min(end + 1, n);
    } else if (text[i] === "'") {
      // A character literal; a lifetime stays as it is.
      if (text[i + 1] === "\\") {
        let j = i + 3;
        while (j < n && text[j] !== "'" && text[j] !== "\n") j++;
        if (text[j] === "'") end = j + 1;
      } else if (text[i + 2] === "'") end = i + 3;
    }
    if (end > i) out += blank(text.slice(i, end));
    else out += text[end++];
    i = end;
  }
  return out;
}

/// Blanks inline `#[cfg(test)]` modules and `impl` blocks, `{ ... }` and all.
export function stripTestModules(cleaned) {
  const chars = cleaned.split("");
  const marker = /#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z_][A-Za-z0-9_]*|impl\b[^{;]*)\s*\{/g;
  for (let match; (match = marker.exec(cleaned)); ) {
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

/// What is wrong with the modules `converted` of the crate sources in `src`.
export function checkEngineBorders(src, converted) {
  const problems = [];
  for (const name of converted) {
    const files = existsSync(resolve(src, `${name}.rs`)) ? [`${name}.rs`] : [];
    if (existsSync(resolve(src, name))) {
      for (const file of readdirSync(resolve(src, name), { recursive: true })) {
        if (file.endsWith(".rs")) files.push(`${name}/${file.replaceAll("\\", "/")}`);
      }
    }
    if (!files.length) problems.push(`CONVERTED names ${name}, but there is no such module`);
    const cleaned = new Map(files.map((file) => [file, cleanRust(readFileSync(resolve(src, file), "utf8"))]));
    // `#[cfg(test)] mod x;` makes x.rs, x/mod.rs and what is under x/ tests.
    const tests = [];
    for (const [file, text] of cleaned) {
      const dir = file.replace(/(?:\/mod)?\.rs$/, "");
      for (const match of text.matchAll(/#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+([a-z_][a-z0-9_]*)\s*;/g)) {
        tests.push(`${dir}/${match[1]}`);
      }
    }
    for (const [file, text] of cleaned) {
      if (/(?:^|\/)tests(?:\.rs$|\/)/.test(file)) continue;
      if (tests.some((test) => file === `${test}.rs` || file.startsWith(`${test}/`))) continue;
      stripTestModules(text).split("\n").forEach((line, at) => {
        if (/\bEngine\b/.test(line)) problems.push(`${file}:${at + 1}: a converted module names Engine`);
      });
    }
  }
  return problems;
}

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const problems = checkEngineBorders(SRC, CONVERTED);
  if (problems.length) {
    console.error(`Client engine borders are crossed:\n${problems.map((p) => `  ${p}`).join("\n")}`);
    process.exit(1);
  }
  console.log(CONVERTED.length
    ? `Converted client modules don't name Engine (${CONVERTED.join(", ")}).`
    : "No client module is converted yet, so no engine border is checked.");
}
