// Each name in localStorage and sessionStorage has one use (src/storageNames.ts):
// two uses under one name overwrote each other, and a page was loaded without end.

import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
import * as storageNames from "../src/shared/storageNames";

const NAMES: Record<string, string> = { ...storageNames };
const SRC = path.resolve(import.meta.dirname, "../src");
/// These take the name from whoever calls them, by `localSettings`.
const ITS_OWN = "localSettings.ts";
/// Goes through all there are, to clear them.
const CLEARS = "shared/leaving.ts";

/// What is wrong in `files`, by their names, and which file uses which name.
function look(files: Record<string, string>) {
  const wrong: string[] = [];
  const users = new Map<string, Set<string>>();
  for (const [file, text] of Object.entries(files)) {
    const code = text.replace(/^\s*\/\/.*$/gm, "");
    const imported = [...code.matchAll(/import \{([^}]*)\} from "(?:\.\.?\/)+(?:shared\/)?storageNames"/g)].flatMap(([, names]) => names.split(",").map((name) => name.trim()).filter(Boolean));
    for (const name of imported) users.set(name, (users.get(name) ?? new Set()).add(file));
    const uses = [
      ...code.matchAll(/\b(?:local|session)Storage\b(?!\.clear\(\))(?:\s*\.\s*(?:get|set|remove)Item\(\s*([^,)]*))?/g),
      ...code.matchAll(/(?<!function )\blocalSettings(?:<(?:[^()]|\(\))*?>)?\(\s*([^,)]*)/g),
    ];
    for (const [whole, name] of uses) {
      if (file === ITS_OWN && name === "key") continue;
      if (file === CLEARS && (name === "key" || whole === "localStorage")) continue;
      if (!name || !imported.includes(name) || !(name in NAMES)) wrong.push(`${file}: ${whole}`);
    }
    for (const [text] of code.matchAll(/["'`]moose\.(?!v1)[\w.-]*["'`]/g)) wrong.push(`${file}: ${text}`);
  }
  for (const [name, by] of users) if (by.size > 1) wrong.push(`${name}: ${[...by].join(", ")}`);
  for (const name of Object.keys(NAMES)) if (!users.has(name)) wrong.push(`${name}: nobody uses it`);
  return wrong;
}

const all = () =>
  Object.fromEntries(
    readdirSync(SRC, { recursive: true, encoding: "utf8" })
      .filter((file) => /\.tsx?$/.test(file) && !file.startsWith("wasm") && file !== "shared/storageNames.ts")
      .map((file) => [file.replaceAll("\\", "/"), readFileSync(path.join(SRC, file), "utf8")]),
  );

test("each name a page stores something under is in the one list, says one thing and has one user", () => {
  expect(new Set(Object.values(NAMES)).size).toBe(Object.keys(NAMES).length);
  const files = all();
  expect(Object.keys(files).length).toBeGreaterThan(100);
  expect(look(files)).toEqual([]);
});

test("a name from elsewhere, or a second user of one, is found", () => {
  const files = all();
  const found = (text: string) => look({ ...files, "new.ts": text });
  const from = (name: string) => `import { ${name} } from "./storageNames";\n`;
  expect(found(`const K = "moose.anew";\nsessionStorage.getItem(K);`)).toHaveLength(2);
  expect(found(`sessionStorage.setItem("x", "1");`)).toHaveLength(1);
  expect(found("localStorage.getItem(`${A}.now`);")).toHaveLength(1);
  expect(found(`const at = window.localStorage; at.x = 1;`)).toHaveLength(1);
  expect(found(`const s = localSettings<{ a: number }>("sounds", (is) => is);`)).toHaveLength(1);
  expect(found(`${from("ANEW")}sessionStorage.removeItem(ANEW);`)).toHaveLength(1);
});
