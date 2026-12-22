// @ts-check
// Whether a server's website is a release's: asks the server for its web
// files as a browser does, and compares them with the hashes the project
// signed (docs/releases.md). Nothing the server sends is run, and nothing it
// says is shown. It proves only what this server sent to this computer just
// now. main.js and scripts/webcheck.mjs bring the network.

import { createHash, createPublicKey, verify } from "node:crypto";
import { isNewer } from "./update.js";

/** @typedef {{ status: number, headers: [string, string][], body: Uint8Array }} Answer the body unpacked, headers as they came */
/** @typedef {(url: string, headers: Record<string, string>) => Promise<Answer>} Get one request, no redirect followed; rejects where no whole answer came */
/** @typedef {(version: string, file: string) => Promise<Uint8Array>} Fetch a file of a release; rejects where there is none */
/** @typedef {{ version: string, date: string, previous: string | null, files: Map<string, string> | null, headers: Map<string, Map<string, string>> }} Release `files` is null before 0.10.0 */
/**
 * @typedef {{ kind: "match", version: string, date: string, newest: string }
 *   | { kind: "changed", version: string, date: string, newest: string, what: string[] }
 *   | { kind: "unknown" }
 *   | { kind: "unchecked", why: "server" | "releases" | "signature" }} Result
 */

/// The addresses the app answers with its page (App.tsx `route()`). A server
/// could change it at one of them alone.
const PAGES = ["/", "/invite", "/claim", "/join", "/link", "/move"];
/// Headers that take the browser elsewhere or have it load more. No server
/// of a release sends them with these files.
const CARRIES_CODE = new Set(["refresh", "link", "location", "content-location", "speculation-rules", "service-worker-allowed"]);
/// Those that decide what the browser makes of a file. The rest a release
/// lists (how long to keep one, say) a proxy may change, and runs nothing.
const COMPARED = ["content-type", "content-security-policy", "x-content-type-options", "referrer-policy", "permissions-policy"];
const RELEASES_BACK = 10;
const AT_ONCE = 6;
/// What a browser asks for a page and for the rest with, and how it takes them.
const AS_PAGE = { Accept: "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8", "Upgrade-Insecure-Requests": "1" };
const AS_FILE = { Accept: "*/*" };
const PACKED = { "Accept-Encoding": "gzip, deflate, br, zstd" };
const PLAIN = { "Accept-Encoding": "identity" };

/// Limits on one answer, and on all of one check's.
export const LATE_MS = 30_000;
export const MOST_BYTES = 20 * 1024 * 1024;
export const MOST_IN_ALL = 60 * 1024 * 1024;

/// How Chrome names itself on `platform`, so that a server can't tell the
/// check from a visitor by it.
export function browserName(/** @type {string} */ platform, /** @type {string} */ chrome) {
  const system = { win32: "Windows NT 10.0; Win64; x64", darwin: "Macintosh; Intel Mac OS X 10_15_7" }[platform] ?? "X11; Linux x86_64";
  return `Mozilla/5.0 (${system}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/${chrome.split(".")[0]}.0.0.0 Safari/537.36`;
}

/// The address of the server someone names, by its name or any link to it,
/// or null.
export function serverAt(/** @type {string} */ typed) {
  try {
    const url = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(typed.trim()) ? typed.trim() : `https://${typed.trim()}`);
    return url.protocol === "https:" && !url.username && !url.password ? url.origin : null;
  } catch {
    return null;
  }
}

/// The check can't be made, whatever the server sent.
class Unchecked extends Error {
  /** @param {"server" | "releases" | "signature"} why @param {string} [detail] */
  constructor(why, detail) {
    super(detail ?? why);
    this.why = why;
  }
}

const sha256 = (/** @type {Uint8Array} */ bytes) => createHash("sha256").update(bytes).digest("hex");
const text = (/** @type {Uint8Array} */ bytes) => Buffer.from(bytes).toString("utf8");
const isPage = (/** @type {string} */ path) => PAGES.includes(path);

/**
 * Checks the server at `origin` against the newest release, or an older one
 * whose page it sends.
 * @param {{ origin: string, get: Get, newest: () => Promise<string>, fetch: Fetch, signers: string, current?: string }} from
 *   `signers`: deploy/release-signers. `current`: this app's own version.
 * @returns {Promise<Result>}
 */
export async function checkServer({ origin, get, newest, fetch, signers, current }) {
  try {
    const ask = asker(origin, get);
    const page = sha256((await ask("/", PACKED)).body);
    let version = await newest().catch((error) => {
      throw new Unchecked("releases", String(error));
    });
    // A page that offers an older release than this app's hides a newer one.
    const latest = current && isNewer(current, version) ? current : version;
    /** @type {Release[]} */
    const known = [];
    let its;
    for (let n = 0; n <= RELEASES_BACK; n++) {
      const release = await readRelease(version, fetch, signers);
      if (!release.files) break;
      known.push(release);
      if (release.files.get("index.html") === page) {
        its = release;
        break;
      }
      if (!release.previous || !isNewer(version, release.previous)) break;
      version = release.previous;
    }
    // The page is none of theirs, but the app beside it is: the page was changed.
    for (const release of known) its ??= (await sendsAppOf(release, ask)) ? release : undefined;
    if (!its) return { kind: "unknown" };
    const what = await differences(its, ask);
    const { date } = its;
    return what.length
      ? { kind: "changed", version: its.version, date, newest: latest, what }
      : { kind: "match", version: its.version, date, newest: latest };
  } catch (error) {
    if (error instanceof Unchecked) return { kind: "unchecked", why: error.why };
    throw error;
  }
}

/// Asks `origin` for a path, once more where no answer came.
/** @returns {(path: string, encoding: Record<string, string>) => Promise<Answer>} */
function asker(/** @type {string} */ origin, /** @type {Get} */ get) {
  return async (path, encoding) => {
    const headers = { ...(isPage(path) ? AS_PAGE : AS_FILE), ...encoding };
    const once = async () => {
      const answer = await get(origin + path, headers);
      // Being restarted, or asked too much: nothing of what it serves.
      if ([429, 502, 503, 504].includes(answer.status)) throw new Error(`${path} answered ${answer.status}`);
      return answer;
    };
    return once()
      .catch(once)
      .catch((error) => {
        throw new Unchecked("server", String(error));
      });
  };
}

/// Whether the server sends the script that is the app itself in `release`,
/// whatever its page says. A build of someone's own has another.
async function sendsAppOf(/** @type {Release} */ release, /** @type {ReturnType<typeof asker>} */ ask) {
  for (const [file, hash] of release.files ?? []) {
    if (!/^assets\/index-[\w-]+\.js$/.test(file)) continue;
    const answer = await ask(`/${file}`, PACKED);
    if (answer.status === 200 && sha256(answer.body) === hash) return true;
  }
  return false;
}

/// The paths at which the server sends something else than `release` does.
async function differences(/** @type {Release} */ release, /** @type {ReturnType<typeof asker>} */ ask) {
  const files = release.files ?? new Map();
  const paths = [...PAGES, ...[...files.keys()].filter((f) => f !== "index.html" && !f.endsWith(".gz")).map((f) => `/${f}`)];
  /** @type {Set<string>} */
  const wrong = new Set();
  // Compressed and not: the server keeps a compressed copy of some files,
  // and could change one of the two alone.
  const left = paths.flatMap((path) => [PACKED, PLAIN].map((encoding) => ({ path, encoding })));
  const work = async () => {
    for (let next = left.shift(); next; next = left.shift()) {
      const { path, encoding } = next;
      const answer = await ask(path, encoding);
      const hash = files.get(isPage(path) ? "index.html" : path.slice(1));
      if (answer.status !== 200 || sha256(answer.body) !== hash || !headersAre(release, path, answer.headers)) wrong.add(path);
    }
  };
  await Promise.all(Array.from({ length: AT_ONCE }, work));
  return paths.filter((path) => wrong.has(path));
}

/// Whether `sent` holds the COMPARED headers as `release` sends them at
/// `path`, each once, and none that carries code.
function headersAre(/** @type {Release} */ release, /** @type {string} */ path, /** @type {[string, string][]} */ sent) {
  const wanted = release.headers.get(isPage(path) ? "/" : path) ?? new Map();
  /** @type {Map<string, string>} */
  const got = new Map();
  for (const [name, value] of sent) {
    const key = name.toLowerCase();
    const before = got.get(key);
    got.set(key, before === undefined ? value.trim() : `${before}, ${value.trim()}`);
  }
  return COMPARED.every((name) => got.get(name) === wanted.get(name)) && ![...got.keys()].some((name) => CARRIES_CODE.has(name));
}

/**
 * A release's own word on its web files, checked in the order docs/releases.md
 * gives.
 * @returns {Promise<Release>}
 */
async function readRelease(/** @type {string} */ version, /** @type {Fetch} */ fetch, /** @type {string} */ signers) {
  const file = (/** @type {string} */ name) =>
    fetch(version, name).catch((error) => {
      throw new Unchecked("releases", `${name} of ${version}: ${error}`);
    });
  const [sums, signature] = await Promise.all([file("SHA256SUMS"), file("SHA256SUMS.sig")]);
  if (!signedBy(signers, sums, text(signature))) throw new Unchecked("signature", `SHA256SUMS of ${version}`);
  const listed = listOf(text(sums));
  const signed = async (/** @type {string} */ name) => {
    const bytes = await file(name);
    if (listed?.get(name) !== sha256(bytes)) throw new Unchecked("signature", `${name} of ${version}`);
    return text(bytes);
  };
  const about = await signed("RELEASE");
  const line = (/** @type {string} */ word) => about.split("\n").find((l) => l.startsWith(`${word} `))?.slice(word.length + 1);
  // An older release is signed too, and mustn't pass for the one asked for.
  if (about.split("\n")[0] !== `Moose v${version}`) throw new Unchecked("signature", `RELEASE of ${version} is another's`);
  const release = { version, date: line("date") ?? "", previous: line("previous") ?? null };
  if (!listed?.has("moose-web.files")) return { ...release, files: null, headers: new Map() };
  const files = listOf(await signed("moose-web.files"));
  const headers = headersOf(await signed("moose-web.headers"));
  if (!files || !headers || !isWhole(files, headers)) throw new Unchecked("signature", `the web files of ${version} can't be read`);
  return { ...release, files, headers };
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
  const paths = [...files.keys()].filter((f) => !f.endsWith(".gz")).map((f) => (f === "index.html" ? "/" : `/${f}`));
  return (
    files.has("index.html") &&
    files.has("sw.js") &&
    paths.every((path) => COMPARED.every((name) => headers.get(path)?.has(name)))
  );
}

/// Whether `armoured` is `ssh-keygen -Y sign`'s signature of `bytes` for a
/// release, by one of the keys in `signers` (allowed_signers). The format is
/// OpenSSH's PROTOCOL.sshsig; the project's keys are Ed25519.
export function signedBy(/** @type {string} */ signers, /** @type {Uint8Array} */ bytes, /** @type {string} */ armoured) {
  const body = /^-----BEGIN SSH SIGNATURE-----\n([A-Za-z0-9+/=\n]+)\n-----END SSH SIGNATURE-----\n?$/.exec(armoured.replaceAll("\r\n", "\n"))?.[1];
  if (!body) return false;
  try {
    const blob = Buffer.from(body, "base64");
    if (blob.toString("latin1", 0, 6) !== "SSHSIG" || blob.readUInt32BE(6) !== 1) return false;
    const [key, namespace, reserved, algorithm, signature, ...more] = strings(blob.subarray(10));
    const hash = { sha512: "sha512", sha256: "sha256" }[algorithm.toString("latin1")];
    if (more.length || namespace.toString("latin1") !== "moose-release" || !hash) return false;
    if (!keysOf(signers).some((known) => known.equals(key))) return false;
    const [keyType, point] = strings(key);
    const [signatureType, value] = strings(signature);
    if (keyType.toString("latin1") !== "ssh-ed25519" || signatureType.toString("latin1") !== "ssh-ed25519") return false;
    const said = [namespace, reserved, algorithm, createHash(hash).update(bytes).digest()];
    const signed = Buffer.concat([Buffer.from("SSHSIG"), ...said.flatMap((s) => [length(s), s])]);
    const publicKey = createPublicKey({ key: { kty: "OKP", crv: "Ed25519", x: point.toString("base64url") }, format: "jwk" });
    return verify(null, signed, publicKey, value);
  } catch {
    return false;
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
