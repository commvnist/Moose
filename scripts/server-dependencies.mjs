// Check for client state in the server's resolved production dependency graph.
import { spawnSync } from "node:child_process";

const tree = spawnSync("cargo", [
  "tree", "--locked", "-p", "moose-server", "--all-features", "--target", "all",
  "--edges", "normal,build", "--prefix", "depth", "--format", " {p}", "--color", "never",
], { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
if (tree.error) throw tree.error;
if (tree.status !== 0) process.exit(tree.status ?? 1);

const forbidden = new Set(["moose-client", "moose-e2ee", "moose-core"]);
const path = [];
let failed = false;
for (const line of tree.stdout.trim().split(/\r?\n/)) {
  const entry = /^(\d+) ([\w-]+) v/.exec(line);
  if (!entry) throw new Error(`Unexpected cargo tree entry: ${line}`);
  const [, depth, name] = entry;
  path.length = Number(depth);
  path.push(name);
  if (forbidden.has(name)) {
    console.error(`Server production dependency crosses the client boundary: ${path.join(" -> ")}`);
    failed = true;
  }
}
if (failed) process.exit(1);
console.log("Server production dependencies stay within the server and shared crates.");
