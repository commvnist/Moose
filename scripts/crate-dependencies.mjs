// Check the normal and build dependency directions between Moose's crates:
// proto -> crypto -> identity -> (mls-wire, log) -> e2ee -> core, with the
// server using only the shared crates below e2ee. The operator's program
// (host) uses none of them, and none uses it.
import { spawnSync } from "node:child_process";

const metadata = spawnSync("cargo", [
  "metadata", "--locked", "--format-version", "1", "--no-deps",
], { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
if (metadata.error) throw metadata.error;
if (metadata.status !== 0) process.exit(metadata.status ?? 1);

const allowed = {
  "moose-proto": [],
  "moose-crypto": ["moose-proto"],
  "moose-identity": ["moose-proto", "moose-crypto"],
  "moose-log": ["moose-proto", "moose-crypto", "moose-identity"],
  "moose-mls-wire": ["moose-proto", "moose-crypto", "moose-identity"],
  "moose-e2ee": ["moose-proto", "moose-crypto", "moose-identity", "moose-log", "moose-mls-wire"],
  "moose-core": [
    "moose-proto", "moose-crypto", "moose-identity", "moose-log", "moose-mls-wire", "moose-e2ee",
  ],
  "moose-client": ["moose-proto", "moose-core", "moose-e2ee"],
  "moose-server": ["moose-proto", "moose-crypto", "moose-identity", "moose-log", "moose-mls-wire"],
  "moose-wasm": ["moose-proto", "moose-core", "moose-e2ee", "moose-client"],
  "moose-bot": ["moose-proto", "moose-core", "moose-client"],
  "moose-host": [],
};

const packages = JSON.parse(metadata.stdout).packages;
let failed = false;
for (const pkg of packages) {
  if (pkg.name.startsWith("moose-") && !Object.hasOwn(allowed, pkg.name)) {
    console.error(`${pkg.name} is a new Moose crate missing from the allowed dependency map; add it with its permitted lower-layer dependencies`);
    failed = true;
    continue;
  }
  const allowedFor = allowed[pkg.name];
  if (!allowedFor) continue;
  for (const dep of pkg.dependencies) {
    if (dep.kind === "dev" || !dep.name.startsWith("moose-")) continue;
    if (!allowedFor.includes(dep.name)) {
      console.error(
        `${pkg.name} may not depend on ${dep.name}: allowed ${allowedFor.join(", ") || "none"}`,
      );
      failed = true;
    }
  }
}
if (failed) process.exit(1);
console.log("Moose crate dependencies follow the shared layer order.");
