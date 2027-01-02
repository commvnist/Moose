// Checks that in the operator's program (crates/host) only the module `machine`
// touches the machine: files, programs, the network, the environment, chance
// and the clock. So a test can put a made-up machine in its place and break
// every step. Also that one file alone starts programs, and that none is a shell.
// Comments don't count; tests outside of `machine` do.
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { cleanRust } from "./engine-borders.mjs";

const SRC = fileURLToPath(new URL("../crates/host/src/", import.meta.url));
/// Where `std::process::Command` may be: the file that starts programs, and the
/// tests of it.
const STARTS = ["machine/real/program.rs", "machine/real/tests.rs"];
const MODULES = "fs|process|net|env|os";

/// Every path a `use` names, its braces taken apart: `std::{io, fs::File}` is
/// `std::io` and `std::fs::File`.
function paths(use) {
  const open = use.indexOf("{");
  if (open < 0) return [use.trim()];
  const [front, inside] = [use.slice(0, open).trim(), use.slice(open + 1, use.lastIndexOf("}"))];
  const parts = [];
  let [depth, part] = [0, ""];
  for (const c of inside) {
    if (c === "{") depth++;
    if (c === "}") depth--;
    if (c === "," && depth === 0) { parts.push(part); part = ""; } else part += c;
  }
  return [...parts, part].filter((p) => p.trim()).flatMap((p) => paths(front + p.trim()));
}

/// What is wrong with these files of crates/host/src.
export function checkHostBorders(files) {
  const problems = [];
  for (const { file, text } of files) {
    const cleaned = cleanRust(text);
    const say = (at, what) => problems.push(`${file}:${cleaned.slice(0, at).split("\n").length}: ${what}`);
    // Strings are blank in `cleaned`, so a program's name is looked up in the text.
    for (const match of cleaned.matchAll(/\b(?:Program|Command)::new\(/g)) {
      const name = /^\s*"([^"]*)"/.exec(text.slice(match.index + match[0].length))?.[1] ?? "";
      if (/(?:^|\/)(?:ba|da|z|k|a)?sh$|(?:^|\/)(?:env|busybox)$/.test(name) && file !== "machine/real/tests.rs") {
        say(match.index, `starts ${name}: programs are started by a list of arguments, not through a shell`);
      }
    }
    if (!STARTS.includes(file) && /\bprocess::(?:Command\b|\{[^}]*\bCommand\b)/.test(cleaned)) {
      say(cleaned.search(/\bprocess::(?:Command\b|\{)/), `starts a program itself: only ${STARTS[0]} does`);
    }
    if (file.startsWith("machine/")) continue;
    const outside = (at, what) => say(at, `${what} outside of the module machine`);
    for (const match of cleaned.matchAll(/\buse\s+([^;]+);/g)) {
      for (const path of paths(match[1])) {
        const plain = path.replace(/^::/, "").replace(/\s+/g, " ");
        if (new RegExp(`^std::(?:${MODULES})\\b`).test(plain) || /^std( as|::self as|::\*)/.test(plain)) outside(match.index, plain);
      }
    }
    const rest = cleaned.replace(/\buse\s+[^;]+;/g, (use) => use.replace(/[^\n]/g, " "));
    for (const match of rest.matchAll(new RegExp(`\\bstd::(?:${MODULES})\\b`, "g"))) outside(match.index, match[0]);
    for (const match of cleaned.matchAll(/\b(?:SystemTime|rustix|signal_hook_registry|getrandom)\b/g)) outside(match.index, match[0]);
  }
  return problems;
}

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const names = readdirSync(SRC, { recursive: true }).map((name) => String(name).replaceAll("\\", "/"));
  const files = names.filter((name) => name.endsWith(".rs")).map((file) => ({ file, text: readFileSync(resolve(SRC, file), "utf8") }));
  const problems = checkHostBorders(files);
  if (problems.length) {
    console.error(`The borders of crates/host are crossed:\n${problems.map((p) => `  ${p}`).join("\n")}`);
    process.exit(1);
  }
  console.log(`In crates/host only machine touches the machine (${files.length} files).`);
}
