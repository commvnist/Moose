// The check of a server's website: a wrong answer either tells someone that
// changed code is the project's, or accuses an owner who changed nothing.

import { after, test } from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import { brotliCompressSync, gzipSync } from "node:zlib";
import https from "node:https";
import { checkServer, headersOf, listOf, serverAt } from "../src/webcheck.js";
import { visit } from "../src/visitor.js";
import { get as ask } from "../scripts/webcheck.mjs";
import { keys, listAfter, NO_RELEASES, release, serve, webFiles } from "./website.js";

const signing = keys();
https.globalAgent.options.ca = signing.tls.cert;
after(() => signing.remove());

const web = webFiles("0.10.0");
const APP = "/assets/index-0100.js";
const EVERYWHERE = ["/", "/invite", "/claim", "/join", "/link", "/move", "/friend"];

/// What the check says of a server that sends `served`, each reply as
/// `change` leaves it, with these releases, the newest first.
async function checked(
  /** @type {import("./website.js").Change | undefined} */ change,
  /** @type {{ served?: Record<string, Buffer>, releases?: Record<string, Record<string, string>>, newest?: string, current?: string, signers?: string }} */ {
    served = web,
    releases = { "0.10.0": release(signing, { version: "0.10.0", web }) },
    newest = Object.keys(releases)[0],
    current = "0.10.0",
    signers = signing.signers,
  } = {},
) {
  const site = await serve(signing.tls, served, change);
  try {
    const result = await checkServer({
      signers,
      current,
      get: (path, packed, take) => ask(site.origin, path, packed, take),
      newest: async () => newest,
      fetch: async (version, file) => {
        const text = releases[version]?.[file];
        if (text === undefined) throw new Error("404");
        return Buffer.from(text);
      },
    });
    return { ...result, asked: site.asked };
  } finally {
    site.stop();
  }
}

const said = async (/** @type {Parameters<typeof checked>} */ ...args) => {
  const { asked: _, ...result } = await checked(...args);
  return result;
};
const MATCH = { kind: "match", version: "0.10.0", date: "2027-01-20", newest: "0.10.0" };
const changed = (/** @type {string[]} */ ...what) => ({ ...MATCH, kind: "changed", what });

test("a server on an untouched release matches, each file asked for both ways", async () => {
  const { asked, ...result } = await checked(undefined);
  assert.deepEqual(result, MATCH);
  for (const at of [...EVERYWHERE, "/sw.js", "/icon.png", APP, "/assets/engine-1.wasm"]) {
    const ways = new Set(asked.filter((a) => a.path === at).map((a) => a.headers["accept-encoding"]));
    assert.deepEqual([...ways].sort(), ["gzip, deflate, br, zstd", "identity"], at);
  }
});

test("of a file with two compressed copies, each is compared", async () => {
  const web = webFiles("0.11.0", undefined, true);
  const with0110 = { served: web, releases: { "0.11.0": release(signing, { version: "0.11.0", web, previous: "0.10.0" }) }, current: "0.11.0" };
  const match = { ...MATCH, version: "0.11.0", newest: "0.11.0" };
  const [app, every] = ["/assets/index-0110.js", "gzip, deflate, br, zstd"];
  const { asked, ...result } = await checked(undefined, with0110);
  assert.deepEqual(result, match);
  const waysOf = (/** @type {string} */ at) => asked.filter((a) => a.path === at).map((a) => a.headers["accept-encoding"]);
  assert.deepEqual(waysOf(app), [every, "gzip", "identity"]);
  assert.deepEqual(waysOf("/sw.js"), [every, "identity"]);
  for (const [way, body] of /** @type {const} */ ([[every, brotliCompressSync("evil()")], ["gzip", gzipSync("evil()")], ["identity", "evil()"]])) {
    /** @type {import("./website.js").Change} */
    const change = (at, r, _, headers) => (at === app && headers["accept-encoding"] === way ? { ...r, body } : r);
    assert.deepEqual(await said(change, with0110), { ...match, kind: "changed", what: [app] }, way);
  }
});

test("a change is found and named, wherever it is", async () => {
  /** @type {[string, import("./website.js").Change, string[]][]} */
  const changes = [
    ["the page alone", (at, r) => (EVERYWHERE.includes(at) ? { ...r, headers: r.headers.filter(([n]) => n !== "Content-Encoding"), body: "<script src=/assets/other.js></script>" } : r), EVERYWHERE],
    ["the page at one address", (at, r) => (at === "/move" ? { ...r, headers: r.headers.filter(([n]) => n !== "Content-Encoding"), body: "<p>" } : r), ["/move"]],
    ["the app", (at, r, packed) => (at === APP && !packed ? { ...r, body: `${r.body} ` } : r), [APP]],
    ["the compressed copy alone", (at, r, packed) => (at === APP && packed ? { ...r, body: gzipSync("evil()") } : r), [APP]],
    ["the service worker", (at, r, packed) => (at === "/sw.js" && !packed ? { ...r, body: "" } : r), ["/sw.js"]],
    ["a file that's gone", (at, r) => (at === "/icon.png" ? { ...r, status: 404 } : r), ["/icon.png"]],
    ["a file sent from elsewhere", (at, r) => (at === "/sw.js" ? { status: 302, headers: [["Location", "/icon.png"]], body: "" } : r), ["/sw.js"]],
    ["no content policy", (at, r) => (at === "/" ? { ...r, headers: r.headers.filter(([n]) => n !== "content-security-policy") } : r), ["/"]],
    ["the same content policy twice", (at, r) => (at === "/" ? { ...r, headers: [...r.headers, r.headers[0]] } : r), ["/"]],
    ["another word on types beside it", (at, r) => (at === "/" ? { ...r, headers: [...r.headers, ["X-Content-Type-Options", "sniff"]] } : r), ["/"]],
    ["another content policy beside it", (at, r) => (at === "/" ? { ...r, headers: [...r.headers, ["Content-Security-Policy", "script-src *"]] } : r), ["/"]],
    ["another type", (at, r) => (at === "/invite" ? { ...r, headers: r.headers.map(([n, v]) => [n, n === "Content-Type" ? "text/html; charset=utf-7" : v]) } : r), ["/invite"]],
    ...["Refresh", "Link", "Location", "Content-Location", "Speculation-Rules", "Service-Worker-Allowed"].map(
      (name) =>
        /** @type {[string, import("./website.js").Change, string[]]} */ ([
          `a ${name} header`,
          (at, r) => (at === "/claim" ? { ...r, headers: [...r.headers, [name, "/elsewhere"]] } : r),
          ["/claim"],
        ]),
    ),
  ];
  for (const [what, change, where] of changes) assert.deepEqual(await said(change), changed(...where), what);
});

test("an older release is compared with its own files, and told from the newest", async () => {
  const older = webFiles("0.10.0");
  const releases = {
    "0.10.2": release(signing, { version: "0.10.2", web: webFiles("0.10.2"), previous: "0.10.1" }),
    "0.10.1": release(signing, { version: "0.10.1", web: webFiles("0.10.1"), previous: "0.10.0" }),
    "0.10.0": release(signing, { version: "0.10.0", web: older }),
  };
  assert.deepEqual(await said(undefined, { releases }), { ...MATCH, newest: "0.10.2" });
  assert.deepEqual(await said((at, r) => (at === "/sw.js" ? { ...r, status: 404 } : r), { releases }), { ...changed("/sw.js"), newest: "0.10.2" });
  // A page that offers an old release as the newest is found out by the app's own version.
  assert.deepEqual(await said(undefined, { releases, newest: "0.10.0", current: "0.10.2" }), { ...MATCH, newest: "0.10.2" });
});

test("an older release has to be the one that the newest names, and needs one signature of two", async () => {
  const first = release(signing, { version: "0.10.0", web, list: NO_RELEASES });
  const newest = release(signing, { version: "0.10.1", web: webFiles("0.10.1"), previous: "0.10.0", list: listAfter(first), second: "second" });
  const releases = { "0.10.1": newest, "0.10.0": first };
  const match = { ...MATCH, newest: "0.10.1" };
  assert.deepEqual(await said(undefined, { releases }), match);
  assert.deepEqual(await said(undefined, { releases, signers: signing.both }), match);
  const refused = { kind: "unchecked", why: "signature" };
  const other = release(signing, { version: "0.10.0", web: { ...web, "sw.js": Buffer.from("evil()") }, list: NO_RELEASES });
  assert.deepEqual(await said(undefined, { releases: { ...releases, "0.10.0": other } }), refused);
  assert.deepEqual(await said(undefined, { releases: { ...releases, "0.10.1": { ...newest, "SHA256SUMS.sig2": newest["SHA256SUMS.sig"] } }, signers: signing.both }), refused);
});

test("a build of someone's own gets a neutral answer", async () => {
  assert.deepEqual(await said(undefined, { served: webFiles("0.10.0", "own") }), { kind: "unknown" });
});

test("a release that isn't signed as it should be is never compared with", async () => {
  const its = { version: "0.10.0", web, previous: "0.9.2" };
  const good = release(signing, its);
  const evil = { ...web, "sw.js": Buffer.from("evil()") };
  const swapped = release(signing, { ...its, web: evil });
  /** @type {Record<string, Record<string, string>>} */
  const bad = {
    "a changed list": { ...good, "moose-web.files": swapped["moose-web.files"] },
    "changed headers": { ...good, "moose-web.headers": good["moose-web.headers"].replace("no-referrer", "origin") },
    "a changed RELEASE": { ...good, RELEASE: good.RELEASE.replace("0.9.2", "0.9.1") },
    "changed sums": { ...swapped, "SHA256SUMS.sig": good["SHA256SUMS.sig"] },
    "another key": release(signing, { ...its, key: "stranger" }),
    "a signature for something else": release(signing, { ...its, namespace: "git" }),
    "no signature": { ...good, "SHA256SUMS.sig": "" },
    "an older release in its place": release(signing, { ...its, version: "0.9.9" }),
    "a list that can't be read": release(signing, { ...its, lines: ["nonsense"] }),
    "a list that names a file twice": release(signing, { ...its, lines: [`${"0".repeat(64)}  sw.js`] }),
    "no header for a file": release(signing, { ...its, headers: good["moose-web.headers"].replace(/^\/sw\.js content-type.*\n/m, "") }),
    "no content policy": release(signing, { ...its, headers: good["moose-web.headers"].replace(/^\/ content-security-policy.*\n/m, "") }),
  };
  for (const [what, files] of Object.entries(bad)) {
    assert.deepEqual(await said(undefined, { releases: { "0.10.0": files } }), { kind: "unchecked", why: "signature" }, what);
  }
  const { "moose-web.files": _, ...missing } = good;
  assert.deepEqual(await said(undefined, { releases: { "0.10.0": missing } }), { kind: "unchecked", why: "releases" });
});

test("what a proxy in front says a second time changes nothing", async () => {
  assert.deepEqual(await said((_, r) => ({ ...r, headers: [...r.headers, ["X-Content-Type-Options", "nosniff"]] })), MATCH);
});

test("a server can't hide a change by failing elsewhere, nor by making it long", async () => {
  const plain = (/** @type {import("./website.js").Reply} */ r) => r.headers.filter(([n]) => n !== "Content-Encoding");
  const evil = (/** @type {import("./website.js").Reply} */ r, body = "evil()") => ({ ...r, headers: plain(r), body });
  const page = (/** @type {string} */ at) => EVERYWHERE.includes(at);
  /** @type {[string, import("./website.js").Change, string[]][]} */
  const hidden = [
    ["a changed page, the icon 503", (at, r) => (at === "/icon.png" ? { ...r, status: 503 } : page(at) ? evil(r) : r), EVERYWHERE],
    ["a changed file, the worker 429", (at, r) => (at === "/sw.js" ? { ...r, status: 429 } : at === "/assets/engine-1.wasm" ? evil(r) : r), ["/assets/engine-1.wasm"]],
    ["a changed file, another cut off", (at, r) => (at === "/icon.png" ? "cut" : at === "/sw.js" ? evil(r) : r), ["/sw.js"]],
    ["a changed file, a page 503", (at, r) => (at === "/link" ? { ...r, status: 503 } : at === "/sw.js" ? evil(r) : r), ["/sw.js"]],
    ["a changed file made too long", (at, r) => (at === "/sw.js" ? evil(r, "evil()".padEnd(21 * 1024 * 1024)) : r), ["/sw.js"]],
    ["the page made too long", (at, r) => (page(at) ? evil(r, "<p>".padEnd(21 * 1024 * 1024)) : r), EVERYWHERE],
    ["too long only once unpacked", (at, r, packed) => (at === "/sw.js" && packed ? { ...r, headers: [...plain(r), ["Content-Encoding", "gzip"]], body: gzipSync(Buffer.alloc(21 * 1024 * 1024)) } : r), ["/sw.js"]],
  ];
  for (const [what, change, where] of hidden) assert.deepEqual(await said(change), changed(...where), what);
});

test("an error page is told as one, wherever the server sends it", async () => {
  const error = (/** @type {string[]} */ ...where) => /** @type {import("./website.js").Change} */ ((at, r) => (where.includes(at) ? { ...r, status: 503, body: "<script>evil()</script>" } : r));
  assert.deepEqual(await said(error(...EVERYWHERE)), { kind: "error", what: EVERYWHERE });
  assert.deepEqual(await said(error("/invite")), { kind: "error", what: ["/invite"] });
  assert.deepEqual(await said(() => ({ status: 502, headers: [], body: "" })), { kind: "error", what: ["/"] });
  // Only while it starts.
  let first = true;
  assert.deepEqual(await said((at, r) => (at === "/" && first ? ((first = false), { ...r, status: 503 }) : r)), MATCH);
});

test("a private server's blank page asks for its link, and with the door it is checked as any", async () => {
  const door = "0123456789abcdef0123456789abcdef";
  const site = await serve(signing.tls, web);
  const gate = await serve(signing.tls, web, (at) => (at === "/" ? { status: 200, headers: [], body: "" } : { status: 404, headers: [], body: "" }));
  try {
    const from = {
      signers: signing.signers,
      newest: async () => "0.10.0",
      fetch: async (/** @type {string} */ _, /** @type {string} */ file) => Buffer.from(release0[file]),
    };
    const release0 = release(signing, { version: "0.10.0", web });
    assert.deepEqual(await checkServer({ ...from, get: (path, packed, take) => ask(gate.origin, path, packed, take) }), { kind: "unchecked", why: "closed" });
    assert.deepEqual(await checkServer({ ...from, get: (path, packed, take) => ask(site.origin, path, packed, take, door) }), MATCH);
    assert.ok(site.asked.every((a) => a.headers.cookie === `__Host-way=${door}` && !a.path.includes(door)));
  } finally {
    gate.stop();
    site.stop();
  }
});

test("the server is asked in the order of a visit, and plainly only at the end", async () => {
  const { asked } = await checked(undefined);
  assert.equal(asked[0].path, "/");
  assert.equal(asked[1].path.startsWith("/assets/"), true);
  const plain = asked.findIndex((a) => a.headers["accept-encoding"] === "identity");
  assert.ok(asked.slice(plain).every((a) => a.headers["accept-encoding"] === "identity"));
  assert.equal(asked.filter((a) => a.path === "/").length, 2);
  // The brands of Chrome 120 and 131, as those sent them.
  const named = (/** @type {string} */ chrome) => Object.fromEntries(visit("https://a.example", "/", { platform: "win32", chrome, packed: true }).headers)["sec-ch-ua"];
  assert.equal(named("120.0.1"), '"Not_A Brand";v="8", "Chromium";v="120", "Google Chrome";v="120"');
  assert.equal(named("131.0.1"), '"Google Chrome";v="131", "Chromium";v="131", "Not_A Brand";v="24"');
});

test("a server that doesn't answer in full is never said to match, nor accused", async () => {
  for (const change of /** @type {import("./website.js").Change[]} */ ([
    (at, r) => (at === "/sw.js" ? "cut" : r),
    (at, r) => (at === APP ? { ...r, status: 503 } : r),
    (at, r, packed) => (at === APP && packed ? { ...r, body: "not packed at all" } : r),
    () => "cut",
  ])) {
    assert.deepEqual(await said(change), { kind: "unchecked", why: "server" });
  }
  // Once is no more than a bad connection.
  let cut = false;
  assert.deepEqual(await said((at, r) => (at === "/sw.js" && !cut ? ((cut = true), "cut") : r)), MATCH);
});

test("where the app itself gives no answer beside a changed page, the website isn't called someone's own", async () => {
  const page = (/** @type {string} */ at, /** @type {import("./website.js").Reply} */ r) =>
    EVERYWHERE.includes(at) ? { ...r, headers: r.headers.filter(([n]) => n !== "Content-Encoding"), body: "<p>" } : r;
  for (const answer of /** @type {import("./website.js").Change[]} */ ([() => "cut", (_, r) => ({ ...r, status: 503 })])) {
    assert.deepEqual(await said((at, r, packed, headers) => (at === APP ? answer(at, r, packed, headers) : page(at, r))), { kind: "unchecked", why: "server" });
  }
  assert.deepEqual(await said((at, r) => (at === APP ? { ...r, status: 404 } : page(at, r))), { kind: "unknown" });
});

test("a server that sends without end is asked for no more, and what differs is still said", async () => {
  const long = Buffer.alloc(19 * 1024 * 1024);
  const { asked, ...result } = await checked((at, r, packed) => {
    const headers = r.headers.filter(([n]) => n !== "Content-Encoding");
    if (at === "/sw.js" && packed) return { ...r, headers, body: "evil()" };
    return at === "/" || at === "/sw.js" ? r : { ...r, status: 503, headers, body: long };
  });
  assert.deepEqual(result, changed("/sw.js"));
  // Each of the other 8 paths would be asked for four times.
  assert.ok(asked.length < 20, `asked ${asked.length} times`);
});

test("lists and addresses are read strictly", () => {
  const hash = "0".repeat(64);
  assert.deepEqual([...(listOf(`${hash}  a/b.js\n`) ?? [])], [["a/b.js", hash]]);
  for (const line of [`${hash} a`, `${hash}  /a`, `${hash}  a/../b`, `${hash}  a//b`, `${hash}  ./a`, `${hash}  <b>`, `${hash.slice(1)}  a`, `${hash}  a\n\n${hash}  b`, ""]) {
    assert.equal(listOf(`${line}\n`), null, line);
  }
  for (const list of ["/ content-type text/html", "a b: c", "/  a: b", "* a: b", "/ A: b", "/ a: b\n/ a: c", ""]) assert.equal(headersOf(`${list}\n`), null, list);
  for (const typed of ["chat.example", " https://chat.example/invite#abc ", "https://chat.example:443"]) assert.deepEqual(serverAt(typed), { origin: "https://chat.example", door: null }, typed);
  const door = "0123456789abcdef0123456789abcdef";
  for (const typed of [`chat.example/${door}`, `https://chat.example/${door}/invite#abc`, `https://chat.example/invite#abc!${door}`]) assert.deepEqual(serverAt(typed), { origin: "https://chat.example", door }, typed);
  // The door at the end of /join is the other server's, and is told to nobody.
  for (const typed of [`https://chat.example/join?server=friend.example#code!${door}`, `chat.example/elsewhere#a!${door}`]) assert.deepEqual(serverAt(typed), { origin: "https://chat.example", door: null }, typed);
  const own = door.replace("0", "f");
  assert.deepEqual(serverAt(`https://chat.example/${own}/join?server=friend.example#code!${door}`), { origin: "https://chat.example", door: own });
  for (const typed of ["", "http://chat.example", "moose://chat.example/invite#a", "https://a@chat.example", "a b"]) assert.equal(serverAt(typed), null, typed);
});

test("the command says the same, for the install test", async () => {
  const folder = mkdtempSync(path.join(tmpdir(), "moose-release-"));
  for (const [name, text] of Object.entries(release(signing, { version: "0.10.0", web }))) writeFileSync(path.join(folder, name), text);
  const signers = path.join(folder, "..", `${path.basename(folder)}-signers`);
  writeFileSync(signers, signing.signers);
  const run = async (/** @type {import("./website.js").Change} */ change) => {
    const site = await serve(signing.tls, web, change);
    const args = [path.resolve(import.meta.dirname, "../scripts/webcheck.mjs"), site.origin, "--release", folder, "--signers", signers];
    try {
      const { stdout } = await promisify(execFile)(process.execPath, args, { env: { ...process.env, NODE_EXTRA_CA_CERTS: signing.ca } });
      return JSON.parse(stdout);
    } catch (error) {
      return { code: /** @type {{ code: number }} */ (error).code, ...JSON.parse(/** @type {{ stdout: string }} */ (error).stdout) };
    } finally {
      site.stop();
    }
  };
  assert.deepEqual(await run((_, r) => r), MATCH);
  assert.deepEqual(await run((at, r) => (at === "/sw.js" ? { ...r, status: 404 } : r)), { code: 1, ...changed("/sw.js") });
  rmSync(folder, { recursive: true });
  rmSync(signers);
});
