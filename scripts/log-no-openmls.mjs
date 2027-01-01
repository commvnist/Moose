// Checks that moose-log's production tree (normal and build dependencies,
// not dev-dependencies) contains no OpenMLS, and that its production Rust
// source names none. The log must stay below mls-wire and e2ee.
import { spawnSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { stripTestModules } from "./table-writers.mjs";

const LOG_SRC = fileURLToPath(new URL("../crates/log/src/", import.meta.url));

function filesUnder(dir, base = "") {
  const files = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const rel = base ? `${base}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...filesUnder(`${dir}/${entry.name}`, rel));
    else if (entry.name.endsWith(".rs")) files.push(rel);
  }
  return files;
}

function readLogSources() {
  return filesUnder(LOG_SRC).map((file) => ({
    file,
    text: readFileSync(resolve(LOG_SRC, file), "utf8"),
  }));
}

/// Reports production dependencies of `moose-log` that reach OpenMLS or the
/// mls-wire crate, plus any production source mention of `openmls`.
export function checkLogOpenMls({ metadata, sourceFiles = [] }) {
  const problems = [];
  if (metadata) {
    const pkg = metadata.packages?.find((p) => p.name === "moose-log");
    const nodes = new Map((metadata.resolve?.nodes ?? []).map((n) => [n.id, n]));
    if (!pkg) problems.push("cargo metadata has no moose-log package");
    else {
      const packages = new Map((metadata.packages ?? []).map((p) => [p.id, p]));
      const visit = (id, chain, seen) => {
        const node = nodes.get(id);
        if (!node) return;
        for (const dep of node.deps ?? []) {
          const kinds = dep.dep_kinds ?? [{ kind: null }];
          // A dev-only edge is not in the production tree; if the same package
          // is also normal/build, its normal edge will still be visited.
          if (kinds.length > 0 && kinds.every((k) => k.kind === "dev")) continue;
          const name = packages.get(dep.pkg)?.name ?? dep.pkg;
          if (/^openmls/i.test(name) || name === "moose-mls-wire") {
            problems.push(`moose-log production tree reaches ${name} (${[...chain, name].join(" -> ")})`);
          }
          if (!seen.has(dep.pkg)) {
            seen.add(dep.pkg);
            visit(dep.pkg, [...chain, name], seen);
          }
        }
      };
      visit(pkg.id, ["moose-log"], new Set([pkg.id]));
    }
  }
  for (const { file, text } of sourceFiles) {
    const production = stripTestModules(text);
    if (/\bopenmls(?:_|::|\b)/i.test(production)) {
      problems.push(`${file} names OpenMLS in production source`);
    }
  }
  return problems;
}

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const result = spawnSync("cargo", ["metadata", "--locked", "--format-version", "1"], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
    stdio: ["ignore", "pipe", "inherit"],
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
  const problems = checkLogOpenMls({
    metadata: JSON.parse(result.stdout),
    sourceFiles: readLogSources(),
  });
  if (problems.length) {
    console.error(`moose-log's production tree must stay free of OpenMLS:\n${problems.map((p) => `  ${p}`).join("\n")}`);
    process.exit(1);
  }
  console.log("moose-log's production tree has no OpenMLS.");
}
