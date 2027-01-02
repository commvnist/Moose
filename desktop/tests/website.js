// @ts-check
// A server's website and the project's releases, for the website check's
// tests: signed by ssh-keygen as scripts/release.sh does, and served over
// HTTPS, compressed as the server and Caddy do.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import https from "node:https";
import { tmpdir } from "node:os";
import path from "node:path";
import { brotliCompressSync, gzipSync, zstdCompressSync } from "node:zlib";

/** @typedef {{ status: number, headers: [string, string][], body: Buffer | string }} Reply */
/** @typedef {(path: string, reply: Reply, packed: boolean, headers: import("node:http").IncomingHttpHeaders) => Reply | "hang" | "cut" | "slow" | "endless" | void} Change `slow`: the reply, over 2 seconds; `endless`: a little at a time, for ever */

const sha256 = (/** @type {string | Buffer} */ bytes) => createHash("sha256").update(bytes).digest("hex");
const TYPES = { html: "text/html", js: "text/javascript", css: "text/css", wasm: "application/wasm", png: "image/png", br: "application/octet-stream" };
const typeOf = (/** @type {string} */ file) => TYPES[/** @type {keyof typeof TYPES} */ (file.split(".").pop())];

/** @type {[string, string][]} */
export const SECURITY = [
  ["content-security-policy", "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'"],
  ["x-content-type-options", "nosniff"],
  ["referrer-policy", "no-referrer"],
  ["permissions-policy", "microphone=(self), camera=(self)"],
];

/// The web files of `version`, whose app is `build`; with `brotli`, as
/// releases since 0.11.0 have them.
/** @returns {Record<string, Buffer>} */
export function webFiles(/** @type {string} */ version, build = version.replaceAll(".", ""), brotli = false) {
  /** @type {Record<string, Buffer>} */
  const files = {
    "index.html": Buffer.from(`<!doctype html><script type="module" src="/assets/index-${build}.js"></script>`),
    "sw.js": Buffer.from(`const RELEASE = "${build}";`),
    "icon.png": Buffer.from("a picture"),
    [`assets/index-${build}.js`]: Buffer.from(`// the app ${build}\n`.repeat(200)),
    "assets/engine-1.wasm": Buffer.from("the engine ".repeat(500)),
  };
  for (const name of Object.keys(files)) {
    if (!/^assets\//.test(name)) continue;
    files[`${name}.gz`] = gzipSync(files[name]);
    if (brotli) files[`${name}.br`] = brotliCompressSync(files[name]);
  }
  return files;
}

/// Keys and a certificate, made once for a test file and removed with `remove`.
export function keys() {
  const dir = mkdtempSync(path.join(tmpdir(), "moose-website-"));
  const at = (/** @type {string} */ name) => path.join(dir, name);
  for (const name of ["release", "second", "stranger"]) execFileSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-C", "", "-f", at(name)]);
  execFileSync(
    "openssl",
    ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2", "-subj", "/CN=localhost"].concat(
      ["-addext", "subjectAltName=DNS:localhost", "-keyout", at("tls.key"), "-out", at("tls.pem")],
    ),
    { stdio: "ignore" },
  );
  const line = (/** @type {string} */ name) => `releases@moose namespaces="git,moose-release" ${readFileSync(at(`${name}.pub`), "utf8").trim()} Moose releases\n`;
  return {
    signers: `# A comment.\n# Needed: 1\n${line("release")}`,
    /// As it is once two keys have to sign.
    both: `# Needed: 2\n${line("release")}${line("second")}`,
    ca: at("tls.pem"),
    tls: { key: readFileSync(at("tls.key")), cert: readFileSync(at("tls.pem")) },
    sign(/** @type {string} */ sums, key = "release", namespace = "moose-release") {
      writeFileSync(at("sums"), sums);
      rmSync(at("sums.sig"), { force: true });
      execFileSync("ssh-keygen", ["-Y", "sign", "-q", "-f", at(key), "-n", namespace, at("sums")], { stdio: "ignore" });
      return readFileSync(at("sums.sig"), "utf8");
    },
    remove: () => rmSync(dir, { recursive: true, force: true }),
  };
}

/// The files of a release of `web`, as the releases page holds them.
/** @returns {Record<string, string>} */
export function release(
  /** @type {ReturnType<typeof keys>} */ signing,
  /** @type {{ version: string, web: Record<string, Buffer>, previous?: string, key?: string, namespace?: string, lines?: string[], headers?: string, list?: string, second?: string }} */
  { version, web, previous, key, namespace, lines = [], headers, list, second },
) {
  const paths = Object.keys(web).filter((f) => !f.endsWith(".gz"));
  /** @type {Record<string, string>} */
  const files = {
    RELEASE: `Moose v${version}\ncommit ${"a".repeat(40)}\ndate 2027-01-20\n${previous ? `previous ${previous}\n` : ""}later word\n${list === undefined ? "" : `log ${endOf(list)}\n`}`,
    ...(list === undefined ? {} : { RELEASES: list }),
    "moose-web.files": [...Object.entries(web).map(([name, bytes]) => `${sha256(bytes)}  ${name}`), ...lines].map((l) => `${l}\n`).join(""),
    "moose-web.headers":
      headers ??
      // As scripts/web-files.sh writes them.
      paths
        .flatMap((f) => {
          const its = [["cache-control", "no-cache"], ["content-type", typeOf(f)], ...SECURITY];
          return its.map(([name, value]) => `/${f === "index.html" ? "" : f} ${name}: ${value}\n`);
        })
        .join(""),
  };
  const sums = Object.entries(files).map(([name, text]) => `${sha256(text)}  ${name}\n`).join("");
  return { ...files, SHA256SUMS: sums, "SHA256SUMS.sig": signing.sign(sums, key, namespace), ...(second ? { "SHA256SUMS.sig2": signing.sign(sums, second) } : {}) };
}

/// The list of all releases before there was one that has it.
export const NO_RELEASES = "Moose releases, oldest first: number, version, date, SHA-256 of its SHA256SUMS, SHA-256 of the line before\n";
/// The number of a list's last line, and its SHA-256.
export const endOf = (/** @type {string} */ list) => `${list.split("\n").length - 2} ${sha256(`${list.split("\n").at(-2)}\n`)}`;
/// The list that the release after this one brings.
export function listAfter(/** @type {Record<string, string>} */ its) {
  const [number, last] = endOf(its.RELEASES).split(" ");
  const [, version] = /^Moose v(.*)/.exec(its.RELEASE) ?? [];
  const [, day] = /^date (.*)/m.exec(its.RELEASE) ?? [];
  return `${its.RELEASES}${Number(number) + 1} ${version} ${day} ${sha256(its.SHA256SUMS)} ${last}\n`;
}

/// Serves `web` as a server does, and `releases` under /releases/<version>/.
/// What `change` gives replaces a reply; `asked` are the requests' headers.
export async function serve(
  /** @type {{ key: Buffer, cert: Buffer }} */ tls,
  /** @type {Record<string, Buffer>} */ web,
  /** @type {Change} */ change = () => undefined,
  /** @type {Record<string, Record<string, string>>} */ releases = {},
) {
  /** @type {{ path: string, headers: import("node:http").IncomingHttpHeaders }[]} */
  const asked = [];
  const server = https.createServer(tls, (request, response) => {
    const at = new URL(request.url ?? "/", "https://localhost").pathname;
    const [, where, version, name] = at.split("/");
    if (where === "releases") {
      const file = releases[version]?.[name];
      response.writeHead(file === undefined ? 404 : 200).end(file);
      return;
    }
    asked.push({ path: at, headers: request.headers });
    const takes = String(request.headers["accept-encoding"] ?? "");
    const file = at.slice(1);
    const found = web[file] ? file : /^(assets|v1)\//.test(file) ? null : "index.html";
    /** @type {Reply} */
    let reply = { status: 404, headers: [...SECURITY], body: "" };
    if (found) {
      const packed = takes.includes("gzip");
      const brotli = takes.includes("br") && web[`${found}.br`];
      const kept = brotli || web[`${found}.gz`];
      reply = {
        status: 200,
        headers: [...SECURITY, ["Content-Type", typeOf(found)], ["Vary", "Accept-Encoding"], ["Alt-Svc", 'h3=":443"']],
        // Caddy packs what the server keeps no packed copy of.
        body: packed ? (kept ?? (takes.includes("zstd") ? zstdCompressSync(web[found]) : gzipSync(web[found]))) : web[found],
      };
      if (packed) reply.headers.push(["Content-Encoding", brotli ? "br" : kept || !takes.includes("zstd") ? "gzip" : "zstd"]);
    }
    const answer = change(at, reply, takes.includes("gzip"), request.headers) ?? reply;
    if (answer === "hang") return;
    if (answer === "endless") {
      response.writeHead(reply.status, reply.headers.filter(([n]) => n !== "Content-Encoding").flat());
      const more = setInterval(() => response.write("more"), 200);
      response.on("close", () => clearInterval(more));
      return;
    }
    if (answer === "slow") {
      const body = Buffer.from(reply.body);
      const part = Math.ceil(body.length / 5);
      response.writeHead(reply.status, reply.headers.flat());
      for (let i = 0; i < 5; i++) setTimeout(() => (i < 4 ? response.write(body.subarray(i * part, (i + 1) * part)) : response.end(body.subarray(4 * part))), 500 * i);
      return;
    }
    response.writeHead(answer === "cut" ? 200 : answer.status, (answer === "cut" ? [...reply.headers, ["Content-Length", "100000"]] : answer.headers).flat());
    if (answer === "cut") response.write("the beginning", () => response.destroy());
    else response.end(answer.body);
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", () => done(undefined)));
  const { port } = /** @type {import("node:net").AddressInfo} */ (server.address());
  return {
    origin: `https://localhost:${port}`,
    asked,
    stop: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}

/// `bytes` as `encoding` sends them.
export const pack = { gzip: gzipSync, br: brotliCompressSync, zstd: zstdCompressSync };
