// Compares two builds of the apps, file by file, and says of each whether it is
// the same. Ends with 1 if anything differs or couldn't be compared.
//
//   node scripts/same-apps.mjs <folder> <folder>
//
// Each folder holds what scripts/release-apps.sh makes. Windows' installer and
// both Linux files are compared whole. An Android app is compared without its
// signature, which only whoever has the key can make: that block is taken
// out, and everything before and after it has to be the same byte for byte.
import { existsSync, readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

export const APPS = ["moose-android.apk", "moose-linux-x64.AppImage", "moose-linux-amd64.deb", "moose-windows-x64.exe"];
const TOOLS = "moose-apps.tools";

/// What an Android app's signing block may hold: the signatures of Android's
/// schemes 2, 3 and 3.1, and zeros that fill it up.
const SIGNATURES = [0x7109871a, 0xf05368c0, 0x1b93ad61];
const FILLING = 0x42726577;

/// An Android app as it is without its signing block, and what else than
/// signatures was in that. https://source.android.com/docs/security/features/apksigning/v2
export function unsigned(apk) {
  const end = apk.lastIndexOf(Buffer.from([0x50, 0x4b, 5, 6]));
  if (end < 0 || end + 22 > apk.length || end + 22 + apk.readUInt16LE(end + 20) !== apk.length) throw new Error("it isn't a whole zip file");
  const directory = apk.readUInt32LE(end + 16);
  if (directory < 32 || apk.toString("latin1", directory - 16, directory) !== "APK Sig Block 42") throw new Error("it has no signature");
  const size = Number(apk.readBigUInt64LE(directory - 24));
  const start = directory - size - 8;
  if (start < 0 || Number(apk.readBigUInt64LE(start)) !== size) throw new Error("its signing block is damaged");
  const others = [];
  let at = start + 8;
  while (at < directory - 24) {
    const length = Number(apk.readBigUInt64LE(at));
    if (length < 4 || at + 8 + length > directory - 24) throw new Error("its signing block is damaged");
    const id = apk.readUInt32LE(at + 8);
    const filled = id === FILLING && apk.subarray(at + 12, at + 8 + length).every((byte) => byte === 0);
    if (!SIGNATURES.includes(id) && !filled) others.push(`0x${id.toString(16)}`);
    at += 8 + length;
  }
  const bytes = Buffer.concat([apk.subarray(0, start), apk.subarray(directory)]);
  bytes.writeUInt32LE(start, end - (directory - start) + 16);
  return { bytes, others };
}

/// The files of a zip, by name: when, how and where each is kept, and its sum.
function entries(zip) {
  const end = zip.lastIndexOf(Buffer.from([0x50, 0x4b, 5, 6]));
  const found = new Map();
  let at = zip.readUInt32LE(end + 16);
  for (let left = zip.readUInt16LE(end + 10); left > 0; left--) {
    const [name, extra, comment] = [28, 30, 32].map((field) => zip.readUInt16LE(at + field));
    found.set(zip.toString("utf8", at + 46, at + 46 + name), zip.toString("hex", at + 4, at + 42));
    at += 46 + name + extra + comment;
  }
  return found;
}

/// Where two files part, in words.
function parting(one, other) {
  let first = 0;
  while (first < one.length && first < other.length && one[first] === other[first]) first++;
  const sum = (bytes) => createHash("sha256").update(bytes).digest("hex");
  return `${one.length} and ${other.length} bytes, other ones from byte ${first} on, SHA-256 ${sum(one)} and ${sum(other)}`;
}

/// Compares one app of both folders: whether it is the same, and the words for it.
export function compare(name, one, other) {
  if (!name.endsWith(".apk")) {
    return one.equals(other) ? { same: true, said: "the same bytes." } : { same: false, said: `DIFFERS: ${parting(one, other)}.` };
  }
  let apps;
  try {
    apps = [unsigned(one), unsigned(other)];
  } catch (error) {
    return { same: false, said: `NOT COMPARED: ${error.message}.` };
  }
  const others = [...new Set(apps.flatMap((app) => app.others))];
  if (others.length > 0) return { same: false, said: `NOT COMPARED WHOLE: beside the signature it holds what this can't read (${others.join(", ")}).` };
  const [a, b] = apps.map((app) => app.bytes);
  if (a.equals(b)) return { same: true, said: "the same bytes without the signature, which only the key's holder can make." };
  const [files, more] = [entries(a), entries(b)];
  const differ = [...new Set([...files.keys(), ...more.keys()])].filter((file) => files.get(file) !== more.get(file));
  return { same: false, said: `DIFFERS: ${parting(a, b)}.${differ.map((file) => `\n  ${file}`).join("")}` };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [one, other] = process.argv.slice(2);
  if (!one || !other) {
    console.error("usage: node scripts/same-apps.mjs <folder> <folder>");
    process.exit(2);
  }
  const tools = [one, other].map((folder) => (existsSync(join(folder, TOOLS)) ? readFileSync(join(folder, TOOLS), "utf8").trim().split("\n") : []));
  const only = (at) => tools[at].filter((line) => !tools[1 - at].includes(line)).join(", ") || "nothing else";
  if (tools[0].join() !== tools[1].join()) console.log(`Built with other tools, which may make other bytes. ${one}: ${only(0)}. ${other}: ${only(1)}.`);
  let all = true;
  for (const name of APPS) {
    const missing = [one, other].filter((folder) => !existsSync(join(folder, name)));
    const { same, said } = missing.length > 0 ? { same: false, said: `NOT COMPARED: it isn't in ${missing.join(" or ")}.` } : compare(name, readFileSync(join(one, name)), readFileSync(join(other, name)));
    console.log(`${name}: ${said}`);
    all &&= same;
  }
  console.log(all ? "All four apps are the same." : "Not all apps are the same.");
  process.exit(all ? 0 : 1);
}
