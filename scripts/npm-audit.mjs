// Asks npm which packages the lockfiles of the folders named pin have known
// vulnerabilities, and fails on any that isn't accepted below. Asking sends
// npm the packages' names and versions.
//
//   node scripts/npm-audit.mjs web desktop android
//   node scripts/npm-audit.mjs --read <npm audit --json, saved> <folder>

import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

/// Vulnerabilities whose packages can't be moved yet, by the advisories'
/// names (GHSA-…), where what is wrong isn't reached by the use made of the
/// package. They hold only where it comes in through `via` alone, and until a
/// day, to be looked at again.
const ACCEPTED = [
  {
    folder: "desktop",
    via: "electron-builder",
    until: "2027-03-31",
    why: "tar packs the app, and unpacks Electron and the tools that build it, only while an installer is built",
    ids: `25mm-r35j-6hgm mhqm-9wj8-w7r4 jmj2-9c5q-vw73 hqgx-p3r3-2cfg gvrf-jx37-rjv5 6wwr-g865-f46r
      4pf9-5fpx-xmr6 3wwj-8j6r-q339 98v3-7xjr-fg83 wpwg-r92p-fjjh rgjp-p5j7-w36x qv2w-fc3h-pm27
      p96f-8xj2-g85p mpg7-vg3p-wc3m ffhw-4r4q-5cwv 7c32-79xj-j3jp 72fp-85cc-g945 xm6h-2993-3ch9
      9hmx-4f52-v64x 5qxq-cgm8-6j7r 343g-5v7x-x325 9239-v992-p74f hjrx-998g-jwmr 9pfw-68pj-348w
      2h56-6pjq-xv8m 5vw7-xqq4-x9hg 5mp5-f8vr-fwgg qm2x-gh7j-rqqf 8282-h5g3-523j 844h-fxvq-x544
      p4w4-63wp-74wq fv35-hr65-fh5c q375-c72j-q2hj`,
  },
  {
    folder: "desktop",
    via: "electron-builder",
    until: "2027-03-31",
    why: "minimatch, semver and plist read the project's and the build tools' own patterns, versions and property lists, only while an installer is built",
    ids: "g3hv-75wg-m249 c859-jr93-m5j4 rfgr-cjwv-66j6 rwwr-mcmf-whxp",
  },
  {
    folder: "android",
    via: "@capacitor/cli",
    until: "2027-03-31",
    why: "plist reads the property lists of an iOS project, which there is none of, and only while the app is built",
    ids: "rwwr-mcmf-whxp",
  },
  {
    folder: "android",
    via: "@capacitor/cli",
    until: "2027-03-31",
    why: "glob, minimatch and tar read and pack the app build tools' own files, only while the app is built",
    ids: "69rp-mmxg-f33g ph72-6qx5-m2gq w4g8-mp59-hhc3 p9q2-3w37-w9wr x3pc-7mcg-p4r2 q375-c72j-q2hj",
  },
].map((a) => ({ ...a, ids: a.ids.split(/\s+/).map((id) => `https://github.com/advisories/GHSA-${id}`) }));

/// The packages of the project's own list through which those at `paths` of
/// its lockfile come in. Read from the lockfile, since npm's answer leaves
/// out who needs a package that it holds could be moved.
function roots(folder, paths) {
  const { packages } = JSON.parse(readFileSync(new URL(`../${folder}/package-lock.json`, import.meta.url), "utf8"));
  /// Where the package at `from` finds `name`: beside it or further up.
  const find = (from, name) => {
    for (let at = from; ; at = at.slice(0, Math.max(0, at.lastIndexOf("/node_modules/")))) {
      const path = `${at && `${at}/`}node_modules/${name}`;
      if (packages[path]) return path;
      if (!at) return null;
    }
  };
  const needs = (p) => Object.keys({ ...p.dependencies, ...p.devDependencies, ...p.optionalDependencies, ...p.peerDependencies });
  const edges = Object.entries(packages).flatMap(([from, p]) => needs(p).map((name) => ({ from, name, to: find(from, name) })));
  const found = new Set();
  const reached = new Set(paths);
  for (const path of reached) {
    for (const { from, name } of edges.filter((e) => e.to === path)) {
      if (from) reached.add(from);
      else found.add(name);
    }
  }
  return [...found];
}

/// The vulnerabilities in `found` (npm's answer, `npm audit --json`) that
/// aren't accepted. Packages that only depend on a vulnerable one are left
/// out: npm lists them too.
function open(folder, found) {
  if (!found.vulnerabilities) throw new Error(`npm gave no answer for ${folder}: ${JSON.stringify(found.error ?? found)}`);
  const today = new Date().toISOString().slice(0, 10);
  return Object.values(found.vulnerabilities).flatMap(({ name, via, nodes }) => {
    const faults = via.filter((v) => typeof v === "object");
    if (faults.length === 0) return [];
    const from = roots(folder, nodes);
    return faults.flatMap((f) => {
      const accepted = ACCEPTED.find(
        (a) => a.folder === folder && a.ids.includes(f.url) && today <= a.until && from.length > 0 && from.every((r) => r === a.via),
      );
      if (!accepted) return [`${folder}: ${name} ${f.range} (${f.severity}, by ${from.join(", ") || "?"}): ${f.title} ${f.url}`];
      console.log(`${folder}: ${name} ${f.url.split("/").pop()} accepted until ${accepted.until}: ${accepted.why}`);
      return [];
    });
  });
}

function ask(folder) {
  const cwd = fileURLToPath(new URL(`../${folder}`, import.meta.url));
  const { stdout, stderr } = spawnSync("npm audit --json --package-lock-only", { cwd, shell: true, encoding: "utf8", maxBuffer: 1 << 26 });
  try {
    return JSON.parse(stdout);
  } catch {
    throw new Error(`npm audit gave no answer in ${folder}: ${stderr || stdout}`);
  }
}

const args = process.argv.slice(2);
const bad = args[0] === "--read" ? open(args[2], JSON.parse(readFileSync(args[1], "utf8"))) : args.flatMap((folder) => open(folder, ask(folder)));
for (const line of bad) console.error(line);
if (bad.length > 0) process.exit(1);
console.log("npm knows of no other vulnerable package");
