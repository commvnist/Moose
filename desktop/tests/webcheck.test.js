// The check of a server's website: a wrong answer either tells someone that
// changed code is the project's, or accuses an owner who changed nothing.

import { after, test } from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { promisify } from "node:util";
import { gzipSync } from "node:zlib";
import https from "node:https";
import { checkServer, headersOf, listOf, serverAt } from "../src/webcheck.js";
import { get as ask } from "../scripts/webcheck.mjs";
import { keys, release, serve, webFiles } from "./website.js";

const signing = keys();
https.globalAgent.options.ca = signing.tls.cert;
after(() => signing.remove());

const web = webFiles("0.10.0");
const APP = "/assets/index-0100.js";
const EVERYWHERE = ["/", "/invite", "/claim", "/join", "/link", "/move"];

/// What the check says of a server that sends `served`, each reply as
/// `change` leaves it, with these releases, the newest first.
async function checked(
  /** @type {import("./website.js").Change | undefined} */ change,
  /** @type {{ served?: Record<string, Buffer>, releases?: Record<string, Record<string, string>>, newest?: string, current?: string }} */ {
    served = web,
    releases = { "0.10.0": release(signing, { version: "0.10.0", web, previous: "0.9.2" }), "0.9.2": release(signing, { version: "0.9.2", web: null }) },
    newest = Object.keys(releases)[0],
    current = "0.10.0",
  } = {},
) {
  const site = await serve(signing.tls, served, change);
  try {
    const result = await checkServer({
      origin: site.origin,
      signers: signing.signers,
      current,
      get: (url, headers) => ask(url, headers),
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
    "0.10.0": release(signing, { version: "0.10.0", web: older, previous: "0.9.2" }),
  };
  assert.deepEqual(await said(undefined, { releases }), { ...MATCH, newest: "0.10.2" });
  assert.deepEqual(await said((at, r) => (at === "/sw.js" ? { ...r, status: 404 } : r), { releases }), { ...changed("/sw.js"), newest: "0.10.2" });
  // A page that offers an old release as the newest is found out by the app's own version.
  assert.deepEqual(await said(undefined, { releases, newest: "0.10.0", current: "0.10.2" }), { ...MATCH, newest: "0.10.2" });
});

test("a build of someone's own, or a server from before, gets a neutral answer", async () => {
  assert.deepEqual(await said(undefined, { served: webFiles("0.10.0", "own") }), { kind: "unknown" });
  const old = { "0.9.2": release(signing, { version: "0.9.2", web: null }) };
  assert.deepEqual(await said(undefined, { releases: old }), { kind: "unknown" });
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

test("a server that doesn't answer in full is never said to match, nor accused", async () => {
  for (const change of /** @type {import("./website.js").Change[]} */ ([
    (at, r) => (at === "/sw.js" ? "cut" : r),
    (at, r) => (at === APP ? { ...r, status: 503 } : r),
    (at, r, packed) => (at === APP && packed ? { ...r, body: "not packed at all" } : r),
    (at, r, packed) => (at === APP && packed ? { ...r, body: gzipSync(Buffer.alloc(21 * 1024 * 1024)) } : r),
    () => "cut",
  ])) {
    assert.deepEqual(await said(change), { kind: "unchecked", why: "server" });
  }
  // Once is no more than a bad connection.
  let cut = false;
  assert.deepEqual(await said((at, r) => (at === "/sw.js" && !cut ? ((cut = true), "cut") : r)), MATCH);
});

test("lists and addresses are read strictly", () => {
  const hash = "0".repeat(64);
  assert.deepEqual([...(listOf(`${hash}  a/b.js\n`) ?? [])], [["a/b.js", hash]]);
  for (const line of [`${hash} a`, `${hash}  /a`, `${hash}  a/../b`, `${hash}  a//b`, `${hash}  ./a`, `${hash}  <b>`, `${hash.slice(1)}  a`, `${hash}  a\n\n${hash}  b`, ""]) {
    assert.equal(listOf(`${line}\n`), null, line);
  }
  for (const list of ["/ content-type text/html", "a b: c", "/  a: b", "* a: b", "/ A: b", "/ a: b\n/ a: c", ""]) assert.equal(headersOf(`${list}\n`), null, list);
  for (const typed of ["chat.example", " https://chat.example/invite#abc ", "https://chat.example:443"]) assert.equal(serverAt(typed), "https://chat.example", typed);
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
