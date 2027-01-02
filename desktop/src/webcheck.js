// @ts-check
// Whether a server's website is a release's: asks the server for its web
// files as a browser does, and compares them with the hashes the project
// signed (docs/releases.md). Nothing the server sends is run, and nothing it
// says is shown. It proves only what this server sent to this computer just
// now. main.js and scripts/webcheck.mjs bring the network.

import { createHash, createPublicKey, verify } from "node:crypto";
import { isIn, LIST, readHistory } from "./releaseHistory.js";
import { doorOf } from "./setup/routes.js";
import { isNewer } from "./update.js";
import { PAGES } from "./visitor.js";

/** @typedef {{ status: number, headers: [string, string][] }} Head headers as they came */
/** @typedef {(part: Uint8Array) => void} Take is given a body part by part, unpacked; the request ends with what it throws */
/** @typedef {boolean | "gzip"} Packed how an answer may be compressed: `true` as every browser asks, "gzip" that way alone, `false` not at all */
/** @typedef {(path: string, packed: Packed, take: Take) => Promise<Head>} Get one request to the server (visitor.js), no redirect followed; rejects where no whole answer came */
/** @typedef {Head & { size: number, hash: string, failed?: boolean }} Answer what is kept of one: a server could send more than memory holds. `failed`: no whole answer came */
/** @typedef {(version: string, file: string) => Promise<Uint8Array>} Fetch a file of a release; rejects where there is none */
/** @typedef {{ version: string, date: string, previous: string | null, files: Map<string, string>, headers: Map<string, Map<string, string>>, history: import("./releaseHistory.js").History | null }} Release */
/**
 * @typedef {{ kind: "match", version: string, date: string, newest: string }
 *   | { kind: "changed", version: string, date: string, newest: string, what: string[] }
 *   | { kind: "unknown" }
 *   | { kind: "error", what: string[] }
 *   | { kind: "unchecked", why: "server" | "closed" | "releases" | "signature" }} Result
 *   `error`: pages the server answered with an error of its own; `closed`: the
 *   blank page of a private server
 */

/// Headers that take the browser elsewhere or have it load more. No server
/// of a release sends them with these files.
const CARRIES_CODE = new Set(["refresh", "link", "location", "content-location", "speculation-rules", "service-worker-allowed"]);
/// Those that decide what the browser makes of a file. The rest a release
/// lists (how long to keep one, say) a proxy may change, and runs nothing.
const COMPARED = ["content-type", "content-security-policy", "x-content-type-options", "referrer-policy", "permissions-policy"];
const RELEASES_BACK = 10;
const AT_ONCE = 6;
/// What a server answers while it starts, or is asked too much.
const BUSY = [429, 502, 503, 504];

/// Limits: on the time until an answer goes on, on that of a whole check, and
/// on the size of an answer and of all together, unpacked. A release's files,
/// asked for in each form, come to about 30 MB.
export const LATE_MS = 30_000;
export const WHOLE_MS = 15 * 60_000;
const MOST_BYTES = 20 * 1024 * 1024;
const MOST_IN_ALL = 10 * MOST_BYTES;

/// An answer over MOST_BYTES: whatever it is, it isn't a release's.
class TooLong extends Error {}

/// `take` for as long as an answer isn't over MOST_BYTES.
/** @returns {Take} */
export function withinLimit(/** @type {Take} */ take) {
  let size = 0;
  return (part) => {
    size += part.length;
    if (size > MOST_BYTES) throw new TooLong();
    take(part);
  };
}

/// The server someone names, by its name or any link to it, and the door of
/// a private one where the link has it (setup/routes.js); or null.
/** @returns {{ origin: string, door: string | null } | null} */
export function serverAt(/** @type {string} */ typed) {
  try {
    const url = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(typed.trim()) ? typed.trim() : `https://${typed.trim()}`);
    if (url.protocol !== "https:" || url.username || url.password) return null;
    return { origin: url.origin, door: doorOf(url) };
  } catch {
    return null;
  }
}

/// The cookie by which a private server knows a browser that has its door.
export const WAY = "__Host-way";

/// The check can't be made, whatever the server sent.
class Unchecked extends Error {
  /** @param {"releases" | "signature"} why @param {string} [detail] */
  constructor(why, detail) {
    super(detail ?? why);
    this.why = why;
  }
}

/// A compressed copy beside a file, sent in that one's place.
const isCopy = (/** @type {string} */ file) => /\.(br|gz)$/.test(file);

const sha256 = (/** @type {Uint8Array} */ bytes) => createHash("sha256").update(bytes).digest("hex");
const text = (/** @type {Uint8Array} */ bytes) => Buffer.from(bytes).toString("utf8");

/**
 * Checks a server against the newest release, or an older one whose page it
 * sends. What differs is said whatever else goes wrong, or a server could
 * hide a change by breaking off something else.
 * @param {{ get: Get, newest: () => Promise<string>, fetch: Fetch, signers: string, current?: string }} from
 *   `signers`: deploy/release-signers. `current`: this app's own version.
 * @returns {Promise<Result>}
 */
export async function checkServer({ get, newest, fetch, signers, current }) {
  try {
    let version = await newest().catch((error) => {
      throw new Unchecked("releases", String(error));
    });
    // A page that offers an older release than this app's hides a newer one.
    const latest = current && isNewer(current, version) ? current : version;
    let release = await readRelease(version, fetch, signers);
    const first = release;
    const ask = asker(get);
    const front = await ask("/", true);
    if (front.status === 200 && front.size === 0 && !front.failed) return { kind: "unchecked", why: "closed" };
    const page = front.status === 200 && !front.failed ? front.hash : null;
    /** @type {Release[]} */
    const known = [];
    let its;
    for (let n = 0; ; n++) {
      known.push(release);
      if (release.files.get("index.html") === page) {
        its = release;
        break;
      }
      if (n === RELEASES_BACK || !release.previous || !isNewer(version, release.previous)) break;
      version = release.previous;
      release = await readRelease(version, fetch, signers, first.history);
    }
    // The page is none of theirs, but the app beside it is: the page was changed.
    let missing = front.failed;
    for (const other of known) {
      if (its) break;
      const sends = await sendsAppOf(other, ask);
      if (sends) its = other;
      else if (sends === null) missing = true;
    }
    if (!its) {
      if (BUSY.includes(front.status)) return { kind: "error", what: ["/"] };
      return missing ? { kind: "unchecked", why: "server" } : { kind: "unknown" };
    }
    const { changed, busy, failed } = await compare(its, ask);
    if (changed.length) return { kind: "changed", version: its.version, date: its.date, newest: latest, what: changed };
    if (busy.length) return { kind: "error", what: busy };
    if (failed) return { kind: "unchecked", why: "server" };
    return { kind: "match", version: its.version, date: its.date, newest: latest };
  } catch (error) {
    if (error instanceof Unchecked) return { kind: "unchecked", why: error.why };
    throw error;
  }
}

/** @typedef {(path: string, packed: Packed) => Promise<Answer>} Ask */

/** @type {Answer} */
const NOTHING = { status: 0, headers: [], size: 0, hash: "" };

/// Asks the server for a path, a second time where no answer came or it was
/// busy, and never for what it has answered. Once MOST_IN_ALL has come, no
/// more is asked for.
/** @returns {Ask} */
function asker(/** @type {Get} */ get) {
  /** @type {Map<string, ReturnType<Ask>>} */
  const asked = new Map();
  let left = MOST_IN_ALL;
  /** @returns {Promise<Answer>} */
  const once = async (/** @type {string} */ path, /** @type {Packed} */ packed) => {
    if (left < 0) return { ...NOTHING, failed: true };
    const hash = createHash("sha256");
    let size = 0;
    const take = withinLimit((part) => {
      hash.update(part);
      size += part.length;
    });
    try {
      const { status, headers } = await get(path, packed, (part) => {
        left -= part.length;
        if (left < 0) throw new Error("too much in all");
        take(part);
      });
      return { status, headers, size, hash: hash.digest("hex") };
    } catch (error) {
      // Its hash is none of a release's.
      return error instanceof TooLong ? NOTHING : { ...NOTHING, failed: true };
    }
  };
  const twice = async (/** @type {string} */ path, /** @type {Packed} */ packed) => {
    const answer = await once(path, packed);
    return answer.failed || BUSY.includes(answer.status) ? once(path, packed) : answer;
  };
  return (path, packed) => {
    const key = `${packed} ${path}`;
    const known = asked.get(key) ?? twice(path, packed);
    asked.set(key, known);
    return known;
  };
}

/// Whether the server sends the script that is the app itself in `release`,
/// whatever its page says; null where it gave no answer to that. A build of
/// someone's own has another.
async function sendsAppOf(/** @type {Release} */ release, /** @type {Ask} */ ask) {
  for (const [file, hash] of release.files) {
    if (!/^assets\/index-[\w-]+\.js$/.test(file)) continue;
    const answer = await ask(`/${file}`, true);
    if (answer.failed || BUSY.includes(answer.status)) return null;
    if (answer.status === 200 && answer.hash === hash) return true;
  }
  return false;
}

/// The paths at which the server sends something else than `release` does,
/// the pages it answered with an error, and whether another answer is missing.
async function compare(/** @type {Release} */ release, /** @type {Ask} */ ask) {
  const { files } = release;
  const others = [...files.keys()].filter((f) => f !== "index.html" && !isCopy(f)).map((f) => `/${f}`);
  // In the order of a visit: the page and what it loads, then the rest.
  const paths = ["/", ...others.filter((p) => p.startsWith("/assets/")), ...others.filter((p) => !p.startsWith("/assets/")), ...PAGES.slice(1)];
  /** @type {Set<string>} */
  const changed = new Set();
  /** @type {Set<string>} */
  const busy = new Set();
  let failed = false;
  // In each form: the server keeps compressed copies of some files, and
  // could change one of them alone. Where it has two, a browser is sent the
  // Brotli one, and only who takes no Brotli the other. Hardly any visitor
  // asks for that or the plain file, so those come last.
  const work = async (/** @type {string[]} */ left, /** @type {Packed} */ packed) => {
    for (let path = left.shift(); path; path = left.shift()) {
      const answer = await ask(path, packed);
      const hash = files.get(PAGES.includes(path) ? "index.html" : path.slice(1));
      if (answer.failed) failed = true;
      else if (BUSY.includes(answer.status)) PAGES.includes(path) ? busy.add(path) : (failed = true);
      else if (answer.status !== 200 || answer.hash !== hash || !headersAre(release, path, answer.headers)) changed.add(path);
    }
  };
  const hasBoth = (/** @type {string} */ path) => files.has(`${path.slice(1)}.br`) && files.has(`${path.slice(1)}.gz`);
  for (const packed of /** @type {Packed[]} */ ([true, "gzip", false])) {
    const left = packed === "gzip" ? paths.filter(hasBoth) : [...paths];
    await Promise.all(Array.from({ length: AT_ONCE }, () => work(left, packed)));
  }
  const inOrder = (/** @type {Set<string>} */ found) => [...PAGES, ...others].filter((path) => found.has(path));
  return { changed: inOrder(changed), busy: inOrder(busy), failed };
}

/// Whether `sent` holds the COMPARED headers as `release` sends them at
/// `path`, and none that carries code. The same said twice (by a proxy in front,
/// say) is said once; of the content policy, which browsers join, no second.
function headersAre(/** @type {Release} */ release, /** @type {string} */ path, /** @type {[string, string][]} */ sent) {
  const wanted = release.headers.get(PAGES.includes(path) ? "/" : path) ?? new Map();
  /** @type {Map<string, string>} */
  const got = new Map();
  for (const [name, value] of sent) {
    const key = name.toLowerCase();
    const before = got.get(key);
    const again = before === value.trim() && key !== "content-security-policy";
    got.set(key, before === undefined || again ? value.trim() : `${before}, ${value.trim()}`);
  }
  return COMPARED.every((name) => got.get(name) === wanted.get(name)) && ![...got.keys()].some((name) => CARRIES_CODE.has(name));
}

/**
 * A release's own word on its web files, checked in the order docs/releases.md
 * gives. `among`: what a newer one says of those before it. One named there
 * needs one signature, as it may be from before a second key was needed.
 * @param {string} version
 * @param {Fetch} fetch
 * @param {string} signers
 * @param {import("./releaseHistory.js").History | null} among
 * @returns {Promise<Release>}
 */
async function readRelease(version, fetch, signers, among = null) {
  const file = (/** @type {string} */ name) =>
    fetch(version, name).catch((error) => {
      throw new Unchecked("releases", `${name} of ${version}: ${error}`);
    });
  const names = signatureFiles(signers).slice(0, among ? 1 : undefined);
  const [sums, ...signatures] = await Promise.all(["SHA256SUMS", ...names].map(file));
  if (!isSigned(signers, sums, signatures, names.length)) throw new Unchecked("signature", `SHA256SUMS of ${version}`);
  if (among && !isIn(among, version, sha256(sums))) throw new Unchecked("signature", `${version} isn't the one that a newer release names`);
  const listed = sumsOf(text(sums));
  const signed = async (/** @type {string} */ name) => {
    const bytes = await file(name);
    if (listed?.get(name) !== sha256(bytes)) throw new Unchecked("signature", `${name} of ${version}`);
    return text(bytes);
  };
  const about = await signed("RELEASE");
  const line = (/** @type {string} */ word) => about.split("\n").find((l) => l.startsWith(`${word} `))?.slice(word.length + 1);
  // An older release is signed too, and mustn't pass for the one asked for.
  if (about.split("\n")[0] !== `Moose v${version}`) throw new Unchecked("signature", `RELEASE of ${version} is another's`);
  const history = listed?.has(LIST) ? readHistory(about, await signed(LIST), sha256(sums)) : null;
  if (listed?.has(LIST) && !history) throw new Unchecked("signature", `the list of releases in ${version} can't be read`);
  const files = listOf(await signed("moose-web.files"));
  const headers = headersOf(await signed("moose-web.headers"));
  if (!files || !headers || !isWhole(files, headers)) throw new Unchecked("signature", `the web files of ${version} can't be read`);
  return { version, date: line("date") ?? "", previous: line("previous") ?? null, files, headers, history };
}

/// The lines of a release's SHA256SUMS, by the file's name, or null where one
/// isn't such a line. They are plain names, and the last line is whole.
export function sumsOf(/** @type {string} */ sums) {
  const listed = sums.endsWith("\n") ? listOf(sums) : null;
  return listed && [...listed.keys()].every((name) => /^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/.test(name)) ? listed : null;
}

/// The lines "<sha256>  <name>" of `list`, by name, or null where one isn't
/// such a line.
export function listOf(/** @type {string} */ list) {
  /** @type {Map<string, string>} */
  const found = new Map();
  for (const line of list.replace(/\n$/, "").split("\n")) {
    const [, hash, name] = /^([0-9a-f]{64}) {2}([A-Za-z0-9_][A-Za-z0-9._/-]*)$/.exec(line) ?? [];
    if (!name || name.split("/").some((part) => part === "" || /^\.+$/.test(part)) || found.has(name)) return null;
    found.set(name, hash);
  }
  return found;
}

/// The lines "<path> <name>: <value>" of `list`, by path, or null where one
/// isn't such a line.
export function headersOf(/** @type {string} */ list) {
  /** @type {Map<string, Map<string, string>>} */
  const found = new Map();
  for (const line of list.replace(/\n$/, "").split("\n")) {
    const [, path, name, value] = /^(\/[A-Za-z0-9._/-]*) ([a-z0-9-]+): (\S(?:.*\S)?)$/.exec(line) ?? [];
    if (!path) return null;
    const its = found.get(path) ?? new Map();
    if (its.has(name)) return null;
    found.set(path, its.set(name, value));
  }
  return found;
}

/// Whether the two lists name all that a check has to compare.
function isWhole(/** @type {Map<string, string>} */ files, /** @type {Map<string, Map<string, string>>} */ headers) {
  const paths = [...files.keys()].filter((f) => !isCopy(f)).map((f) => (f === "index.html" ? "/" : `/${f}`));
  return (
    files.has("index.html") &&
    files.has("sw.js") &&
    paths.every((path) => COMPARED.every((name) => headers.get(path)?.has(name)))
  );
}

/// The files that hold a release's signatures, one for each key that has to
/// sign it: `signers` (deploy/release-signers) says how many that is. None where
/// it doesn't, and then no release is taken.
export function signatureFiles(/** @type {string} */ signers) {
  const said = [...signers.matchAll(/^# Needed: (.*?)\r?$/gm)].map(([, many]) => many);
  const many = said.length === 1 ? ["1", "2"].indexOf(said[0]) + 1 : 0;
  return ["SHA256SUMS.sig", "SHA256SUMS.sig2"].slice(0, many);
}

/// Whether each of `signatures` is one of `bytes`, by at least `needed` of the
/// keys in `signers`, each counted once.
export function isSigned(/** @type {string} */ signers, /** @type {Uint8Array} */ bytes, /** @type {Uint8Array[]} */ signatures, needed = signatureFiles(signers).length) {
  const by = signatures.map((file) => signerOf(signers, bytes, file));
  return needed > 0 && !by.includes(null) && new Set(by).size >= needed;
}

/// Whose `file` is as `ssh-keygen -Y sign`'s signature of `bytes` for a
/// release: one of the keys in `signers` (allowed_signers), or null. The format
/// is OpenSSH's PROTOCOL.sshsig; the project's keys are Ed25519.
/** @returns {string | null} */
function signerOf(/** @type {string} */ signers, /** @type {Uint8Array} */ bytes, /** @type {Uint8Array} */ file) {
  if (file.length > 2000) return null;
  const body = /^-----BEGIN SSH SIGNATURE-----\n([A-Za-z0-9+/=\n]+)\n-----END SSH SIGNATURE-----\n?$/.exec(text(file))?.[1].replaceAll("\n", "");
  if (!body) return null;
  try {
    const blob = Buffer.from(body, "base64");
    // Node passes over what isn't base64.
    if (blob.toString("base64") !== body) return null;
    if (blob.toString("latin1", 0, 6) !== "SSHSIG" || blob.readUInt32BE(6) !== 1) return null;
    const [key, namespace, reserved, algorithm, signature, ...more] = strings(blob.subarray(10));
    if (more.length || namespace.toString("latin1") !== "moose-release" || reserved.length || algorithm.toString("latin1") !== "sha512") return null;
    if (!keysOf(signers).some((known) => known.equals(key))) return null;
    const [keyType, point, ...moreKey] = strings(key);
    const [signatureType, value, ...moreValue] = strings(signature);
    if (moreKey.length || moreValue.length || keyType.toString("latin1") !== "ssh-ed25519" || signatureType.toString("latin1") !== "ssh-ed25519") return null;
    const said = [namespace, reserved, algorithm, createHash("sha512").update(bytes).digest()];
    const signed = Buffer.concat([Buffer.from("SSHSIG"), ...said.flatMap((s) => [length(s), s])]);
    const publicKey = createPublicKey({ key: { kty: "OKP", crv: "Ed25519", x: point.toString("base64url") }, format: "jwk" });
    return verify(null, signed, publicKey, value) ? key.toString("base64") : null;
  } catch {
    return null;
  }
}

function length(/** @type {Buffer} */ s) {
  const n = Buffer.alloc(4);
  n.writeUInt32BE(s.length);
  return n;
}

/// The SSH strings `bytes` is made of, each after its length. Throws where
/// one doesn't end within it.
function strings(/** @type {Buffer} */ bytes) {
  const found = [];
  for (let at = 0; at < bytes.length; ) {
    const end = at + 4 + bytes.readUInt32BE(at);
    if (end > bytes.length) throw new Error("cut off");
    found.push(bytes.subarray(at + 4, end));
    at = end;
  }
  return found;
}

/// The keys that may sign releases, as SSH writes them.
function keysOf(/** @type {string} */ signers) {
  return signers.split("\n").flatMap((line) => {
    const [, namespaces, key] = /^releases@moose namespaces="([^"]*)" ssh-ed25519 ([A-Za-z0-9+/=]+)(?: |\r?$)/.exec(line) ?? [];
    return namespaces?.split(",").includes("moose-release") ? [Buffer.from(key, "base64")] : [];
  });
}
