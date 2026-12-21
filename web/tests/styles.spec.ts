// The app's stylesheet as written, before the build.

import { test, expect } from "@playwright/test";
import { readFileSync } from "node:fs";
import { watchConsole } from "./console";

watchConsole();

// The build closes a block left open at the end of the file without a
// word, so every rule after an unclosed @media would apply only under
// that media query (as profiles and settings once did, only on touch
// screens).
test("every block in the stylesheet is closed before the next rule starts", () => {
  const css = readFileSync(new URL("../src/styles.css", import.meta.url), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/[^\n]/g, " "))
    .replace(/"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'/g, '""');
  // A rule starting at the left edge is a top-level one: no block may be
  // open there.
  const openAt: number[] = [];
  let depth = 0;
  css.split("\n").forEach((line, i) => {
    if (depth > 0 && /^[^\s}]/.test(line)) openAt.push(i + 1);
    for (const ch of line) depth += ch === "{" ? 1 : ch === "}" ? -1 : 0;
    expect(depth, `a "}" with no block to close, at line ${i + 1}`).toBeGreaterThanOrEqual(0);
  });
  expect(openAt, "lines at the left edge while a block is open").toEqual([]);
  expect(depth, "blocks left open at the end").toBe(0);
});
