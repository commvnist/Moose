// Writes crates/host/src/release/kept/reader-cases.tsv: releases that the three
// programs which check them have to take or refuse alike. moose-host
// (crates/host/src/release/history.rs), the desktop app
// (desktop/tests/releaseHistory.test.js) and the Android app (ReleaseHistoryTest.java)
// each run all of it.
//
//   node scripts/reader-cases.mjs          writes it
//   node scripts/reader-cases.mjs --check  says whether it is as written here
//
// A case is a line, its words apart by tabs, with \n, \r and \t for those
// characters in them. `-` is none. The first word says what it is of:
//
//   signed  name  release-signers  SHA256SUMS  its .sig  its .sig2   yes|no
//   sums    name  SHA256SUMS                                         yes|no
//   log     name  RELEASE  RELEASES  SHA-256 of SHA256SUMS  known    what comes of it
//   has     name  RELEASE  RELEASES  SHA-256 of SHA256SUMS  version  SHA-256 of its SHA256SUMS  yes|no
//
// `known` is the number of the newest release seen, and the SHA-256 of its line
// and of some before it, the newest last. What comes of it: `taken` and what is
// known then, `hides` with the number and the two sums that differ, or `refused`.
//
// What is expected is written out here, and asked of none of the three.

import { createHash, createPrivateKey, createPublicKey, sign } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const FILE = fileURLToPath(new URL("../crates/host/src/release/kept/reader-cases.tsv", import.meta.url));
const sha = (kind, data) => createHash(kind).update(data).digest();
const sum = (text) => sha("sha256", text).toString("hex");

// ---- Signatures ----

/// No secrets: whoever reads this has them.
const key = (seed) => {
  const secret = createPrivateKey({ key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), Buffer.alloc(32, seed)]), format: "der", type: "pkcs8" });
  const point = createPublicKey(secret).export({ format: "der", type: "spki" }).subarray(-32);
  return { secret, line: fields("ssh-ed25519", point) };
};
function fields(...parts) {
  return Buffer.concat(parts.flatMap((part) => {
    const bytes = Buffer.from(part);
    const length = Buffer.alloc(4);
    length.writeUInt32BE(bytes.length);
    return [length, bytes];
  }));
}
/// As `ssh-keygen -Y sign` writes it, but for what `its` changes.
function signature(by, message, { purpose = "moose-release", more = "", hash = "sha512", change = (signed) => signed } = {}) {
  const signed = Buffer.concat([Buffer.from("SSHSIG"), fields(purpose, more, hash, sha(hash, message))]);
  const inner = fields("ssh-ed25519", change(sign(null, signed, by.secret)));
  const blob = Buffer.concat([Buffer.from("SSHSIG\0\0\0\x01"), fields(by.line, purpose, more, hash, inner)]);
  return `-----BEGIN SSH SIGNATURE-----\n${blob.toString("base64").replace(/.{70}(?=.)/g, "$&\n")}\n-----END SSH SIGNATURE-----\n`;
}
/// The same signature with the order of the group added to its second half,
/// which a careless check takes as well.
function unreduced(signed) {
  const order = 2n ** 252n + 27742317777372353535851937790883648493n;
  const bytes = Buffer.from(signed);
  const s = BigInt(`0x${Buffer.from(bytes.subarray(32)).reverse().toString("hex")}`) + order;
  Buffer.from(s.toString(16).padStart(64, "0"), "hex").reverse().copy(bytes, 32);
  return bytes;
}

const [a, b, c, stranger] = [1, 2, 3, 4].map(key);
const signer = (one, purposes = "git,moose-release") => `releases@moose namespaces="${purposes}" ssh-ed25519 ${one.line.toString("base64")} a test's\n`;
const needs = (many, ...keys) => `# The keys of these cases.\n# Needed: ${many}\n${keys.map((one) => signer(one)).join("")}`;
const SUMS = `${sum("RELEASE")}  RELEASE\n`;
const [one, two] = [needs(1, a), needs(2, a, b)];
const [byA, byB, byC] = [a, b, c].map((by) => signature(by, SUMS));

const signed = [
  ["one key of one", one, byA, "-", "yes"],
  ["another key", one, signature(stranger, SUMS), "-", "no"],
  ["either of two keys, where one is needed", needs(1, a, b), byB, "-", "yes"],
  ["both keys", two, byA, byB, "yes"],
  ["both keys, the other way round", two, byB, byA, "yes"],
  ["two of three keys", needs(2, a, b, c), byB, byC, "yes"],
  ["the first key alone", two, byA, "-", "no"],
  ["the second key alone", two, byB, "-", "no"],
  ["the same key twice", two, byA, byA, "no"],
  ["a stranger beside the first key", two, byA, signature(stranger, SUMS), "no"],
  ["a second signature of something else", two, byA, signature(b, `${SUMS}${SUMS}`), "no"],
  ["a second signature for another purpose", two, byA, signature(b, SUMS, { purpose: "git" }), "no"],
  ["a second signature that is empty", two, byA, "", "no"],
  ["two needed of a single key", needs(2, a), byA, byA, "no"],
  ["a key for tags alone", `# Needed: 1\n${signer(a, "git")}`, byA, "-", "no"],
  ["not said how many are needed", signer(a), byA, "-", "no"],
  ["said twice how many are needed", `# Needed: 1\n${one}`, byA, "-", "no"],
  ["none needed", needs(0, a), byA, "-", "no"],
  ["three needed", needs(3, a, b, c), byA, byB, "no"],
  ["another way to write one", needs("1 ", a), byA, "-", "no"],
  ["a tag's signature", one, signature(a, SUMS, { purpose: "git" }), "-", "no"],
  ["over SHA-256", one, signature(a, SUMS, { hash: "sha256" }), "-", "no"],
  ["with something in the empty field", one, signature(a, SUMS, { more: "x" }), "-", "no"],
  ["a signature written in another way", one, signature(a, SUMS, { change: unreduced }), "-", "no"],
  ["a signature a byte short", one, signature(a, SUMS, { change: (s) => s.subarray(1) }), "-", "no"],
  ["lines broken elsewhere", one, byA.replace("U1NI", "U1\nNI"), "-", "yes"],
  ["lines of Windows", one, byA.replaceAll("\n", "\r\n"), "-", "no"],
  ["without its last line feed", one, byA.slice(0, -1), "-", "yes"],
  ["something after it", one, `${byA}x`, "-", "no"],
  ["something before it", one, `\n${byA}`, "-", "no"],
  ["an equals sign too many", one, byA.replace("\n-----END", "=\n-----END"), "-", "no"],
  ["an equals sign in the middle", one, byA.replace("U1NI", "U1N="), "-", "no"],
  ["a space in the middle", one, byA.replace("U1NI", "U1NI "), "-", "no"],
  ["far too long", one, byA.replace("U1NI", `U1NI${"\n".repeat(2000)}`), "-", "no"],
  ["cut short", one, byA.slice(0, 200), "-", "no"],
].map(([name, signers, ...rest]) => ["signed", name, signers, SUMS, ...rest]);

const F = "f".repeat(64);
const sums = [
  ["two files", `${F}  RELEASE\n${F}  a.b-c_D\n`, "yes"],
  ["a name of 100 letters", `${F}  ${"a".repeat(100)}\n`, "yes"],
  ["a name of 101 letters", `${F}  ${"a".repeat(101)}\n`, "no"],
  ["nothing", "", "no"],
  ["an empty line", `${F}  a\n\n`, "no"],
  ["no end", `${F}  a`, "no"],
  ["a file twice", `${F}  a\n${F}  a\n`, "no"],
  ["capitals", `${"F".repeat(64)}  a\n`, "no"],
  ["a digit short", `${"f".repeat(63)}  a\n`, "no"],
  ["one space", `${F} a\n`, "no"],
  ["as binary", `${F} *a\n`, "no"],
  ["lines of Windows", `${F}  a\r\n`, "no"],
  ["a folder", `${F}  a/b\n`, "no"],
  ["the folder above", `${F}  ../a\n`, "no"],
  ["a hidden file", `${F}  .a\n`, "no"],
  ["an option", `${F}  -a\n`, "no"],
  ["a low line first", `${F}  _a\n`, "no"],
].map((its) => ["sums", ...its]);

// ---- The list of all releases ----

const BEGIN = "Moose releases, oldest first: number, version, date, SHA-256 of its SHA256SUMS, SHA-256 of the line before\n";
const REMEMBERED = 20;
/// Lines that each go on from the one before. `of` gives one without that.
function list(many, of = entry, begin = BEGIN) {
  const lines = [begin];
  for (let n = 1; n <= many; n++) lines.push(`${of(n)} ${sum(lines.at(-1))}\n`);
  return lines;
}
const day = (n) => `2027-01-${String(n).padStart(2, "0")}`;
const sumsOf = (n, who = "all") => sum(`the sums of ${n} for ${who}`);
const entry = (n) => `${n} 1.${n}.0 ${day(n)} ${sumsOf(n)}`;
/// From the second release on another history, as whoever has the keys could make it for one person.
const other = (n) => (n < 2 ? entry(n) : `${n} 1.${n}.0 ${day(n)} ${sumsOf(n, "one")}`);

/// Release `n`, whose list is `lines`, and what it is known by.
function release(n, lines = list(n - 1), { version = `1.${n}.0`, date = `date ${day(n)}\n`, log = `log ${lines.length - 1} ${sum(lines.at(-1))}\n`, its = sumsOf(n) } = {}) {
  return [`Moose v${version}\ncommit ${"a".repeat(40)}\n${date}previous 1.0.0\n${log}urgent yes\nsize 5 x\n`, lines.join(""), its];
}
/// What is known of `lines` up to number `n`.
const known = (n, lines = list(n), most = REMEMBERED) => `${n} ${lines.slice(0, n + 1).slice(-most).map(sum).join(" ")}`;
const hides = (n, here, there) => `hides ${n} ${sum(here)} ${sum(there)}`;
const all = list(40);
const forked = list(40, other);

const taken = [
  ["the first that has a list", release(1), "-", `taken ${known(1)}`],
  ["a first install", release(5), "-", `taken ${known(5)}`],
  ["the next one", release(3), known(2), `taken ${known(3)}`],
  ["some later, as after a backup or a long time off", release(9), known(2), `taken ${known(9)}`],
  ["the same again", release(3), known(3), `taken ${known(3)}`],
  ["where little is known", release(5), known(3, all, 1), `taken ${known(5)}`],
  ["the same where little is known", release(3), known(3, all, 1), `taken ${known(3, all, 1)}`],
  ["the one before, as the newest was taken back", release(4), known(5), `taken ${known(5)}`],
  ["the oldest that is remembered", release(21), known(40, all), `taken ${known(40, all)}`],
  ["a list longer than what is remembered", release(30), known(12), `taken ${known(30, all)}`],
];
const hidden = [
  ["another at the same number", release(3, all.slice(0, 3), { its: sumsOf(3, "one") }), known(3), hides(3, all[3], `3 1.3.0 ${day(3)} ${sumsOf(3, "one")} ${sum(all[2])}\n`)],
  ["the one after another", release(4, forked.slice(0, 4)), known(3), hides(3, all[3], forked[3])],
  ["the true one, where a false one was seen", release(4), known(3, forked), hides(3, forked[3], all[3])],
  ["cut short, with a newer version", release(4, all.slice(0, 4), { version: "1.9.0", its: sumsOf(9) }), known(6), hides(4, all[4], `4 1.9.0 ${day(4)} ${sumsOf(9)} ${sum(all[3])}\n`)],
  ["begun anew", release(1, list(0), { version: "1.9.0" }), known(3), hides(1, all[1], `1 1.9.0 ${day(1)} ${sumsOf(1)} ${sum(BEGIN)}\n`)],
  ["older than all that is remembered", release(20), known(40, all), hides(40, all[40], all[20])],
  ["older, where little is known", release(3), known(5, all, 1), hides(5, all[5], all[3])],
];
const swapped = (at, line) => [...all.slice(0, at), line, ...all.slice(at + 1, 5)];
const odd = (n, line) => (k) => (k === n ? line : entry(k));
const refused = [
  ["a line is missing", release(5, [...all.slice(0, 2), ...all.slice(3, 5)])],
  ["a line is there twice", release(5, [...all.slice(0, 3), ...all.slice(2, 4)])],
  ["two lines changed places", release(5, [all[0], all[2], all[1], all[3], all[4]])],
  ["another sum in a line", release(5, swapped(2, forked[2]))],
  ["another version in a line", release(5, swapped(3, all[3].replace("1.3.0", "1.3.1")))],
  ["another day in a line", release(5, swapped(3, all[3].replace(day(3), day(4))))],
  ["RELEASE names another list", release(5, list(4), { log: `log 4 ${sum(forked[4])}\n` })],
  ["RELEASE names a shorter list", release(5, list(4), { log: `log 3 ${sum(all[3])}\n` })],
  ["RELEASE names the right line by a wrong number", release(5, list(4), { log: `log 5 ${sum(all[4])}\n` })],
  ["RELEASE names its number in another way", release(5, list(4), { log: `log 04 ${sum(all[4])}\n` })],
  ["RELEASE names no list", release(5, list(4), { log: "" })],
  ["RELEASE names it twice", release(5, list(4), { log: `log 4 ${sum(all[4])}\n`.repeat(2) })],
  ["RELEASE has a space after it", release(5, list(4), { log: `log 4 ${sum(all[4])} \n` })],
  ["RELEASE has lines of Windows", release(5, list(4), { log: `log 4 ${sum(all[4])}\r\n` })],
  ["RELEASE has no day", release(5, list(4), { date: "" })],
  ["RELEASE has two days", release(5, list(4), { date: `date ${day(5)}\ndate ${day(6)}\n` })],
  ["RELEASE has a day that is none", release(5, list(4), { date: "date soon\n" })],
  ["RELEASE has no version", release(5, list(4), { version: "1.5" })],
  ["RELEASE has a version written in another way", release(5, list(4), { version: "1.05.0" })],
  ["RELEASE has a version that is too long", release(5, list(4), { version: "1.5000000.0" })],
  ["no end", release(3, [all[0], all[1], all[2].slice(0, -1)])],
  ["lines of Windows", release(3, [BEGIN.replace("\n", "\r\n")])],
  ["an empty line", release(3, [...all.slice(0, 3), "\n"])],
  ["nothing", release(1, [""])],
  ["another beginning", release(3, list(2, entry, "Another list\n"))],
  ["no beginning", release(3, all.slice(1, 3))],
  ["a line of another number", release(5, list(4, odd(3, entry(3).replace("3 ", "4 "))))],
  ["a number written in another way", release(5, list(4, odd(3, `0${entry(3)}`)))],
  ["a version written in another way", release(5, list(4, odd(3, entry(3).replace("1.3.0", "1.03.0"))))],
  ["a version that is too long", release(5, list(4, odd(3, entry(3).replace("1.3.0", "1.3000000.0"))))],
  ["a day written in another way", release(5, list(4, odd(3, entry(3).replace(day(3), "3 Jan 2027"))))],
  ["a sum in capitals", release(5, list(4, odd(3, entry(3).replace(sumsOf(3), "F".repeat(64)))))],
  ["a word more", release(5, list(4, odd(3, `${entry(3)} x`)))],
  ["two spaces", release(5, list(4, odd(3, entry(3).replace(" ", "  "))))],
].map(([name, its]) => [name, its, known(1), "refused"]);
const log = [...taken, ...hidden, ...refused].map(([name, its, before, expected]) => ["log", name, ...its, before, expected]);

const five = release(5);
const has = [
  ["the newest", "1.5.0", sumsOf(5), "yes"],
  ["an older one", "1.2.0", sumsOf(2), "yes"],
  ["an older one, known by its version", "1.2.0", "-", "yes"],
  ["made for one alone", "1.2.0", sumsOf(2, "one"), "no"],
  ["another than the newest", "1.5.0", sumsOf(5, "one"), "no"],
  ["another's sum", "1.2.0", sumsOf(3), "no"],
  ["never public", "1.2.1", "-", "no"],
  ["newer than all", "9.0.0", sumsOf(9), "no"],
  ["from before the list", "0.19.0", "-", "yes"],
  ["from before the list, with its sum", "0.19.0", sumsOf(0), "yes"],
].map(([name, ...rest]) => ["has", name, ...five, ...rest]);

const escaped = (word) => word.replaceAll("\n", "\\n").replaceAll("\r", "\\r").replaceAll("\t", "\\t");

export const readerCases = () => [...signed, ...sums, ...log, ...has].map((its) => `${its.map(escaped).join("\t")}\n`).join("");

const isMain = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain && process.argv[2] === "--check") {
  if (readFileSync(FILE, "utf8") !== readerCases()) {
    console.error("reader-cases.tsv isn't what scripts/reader-cases.mjs writes.");
    process.exit(1);
  }
} else if (isMain) writeFileSync(FILE, readerCases());
