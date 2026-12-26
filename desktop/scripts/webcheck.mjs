// Runs the website check (src/webcheck.js) from a terminal, against a
// release in a folder: for scripts/install-test.sh, and to look at a result
// more closely than the app shows it.
//
//   node desktop/scripts/webcheck.mjs https://chat.example.org --release <folder> --signers deploy/release-signers
//
// Prints the result as JSON; ends with 0 only where the website matches. For
// a certificate the system doesn't trust, name its CA in NODE_EXTRA_CA_CERTS.
// A private server's door goes in MOOSE_DOOR, which no process list shows.
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import https from "node:https";
import path from "node:path";
import { PassThrough } from "node:stream";
import { pipeline } from "node:stream/promises";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import zlib from "node:zlib";
import { visit } from "../src/visitor.js";
import { checkServer, LATE_MS, serverAt, WAY } from "../src/webcheck.js";

/** @type {Record<string, () => import("node:stream").Duplex>} */
const UNPACK = { gzip: zlib.createGunzip, deflate: zlib.createInflate, br: zlib.createBrotliDecompress, zstd: zlib.createZstdDecompress };

/**
 * One answer, whole, its body given to `take` unpacked, asked for as main.js
 * `askFor` has Chromium ask.
 * @returns {Promise<import("../src/webcheck.js").Head>}
 */
export async function get(
  /** @type {string} */ origin,
  /** @type {string} */ path,
  /** @type {import("../src/webcheck.js").Packed} */ packed,
  /** @type {import("../src/webcheck.js").Take} */ take,
  /** @type {string | null} */ door = null,
) {
  const { headers } = visit(origin, path, { platform: process.platform, chrome: "140", packed });
  if (door) headers.push(["Cookie", `${WAY}=${door}`]);
  const request = https.get(origin + path, { headers: Object.fromEntries(headers), timeout: LATE_MS });
  request.on("timeout", () => request.destroy(new Error("no answer in time")));
  const [response] = /** @type {[import("node:http").IncomingMessage]} */ (await once(request, "response"));
  request.on("error", () => {}); // The body's reader below is told too.
  const encoding = response.headers["content-encoding"] ?? "identity";
  const unpacked = encoding === "identity" ? new PassThrough() : UNPACK[encoding]();
  /** @type {unknown[]} */
  const refused = [];
  const reading = pipeline(response, unpacked, async (/** @type {AsyncIterable<Buffer>} */ parts) => {
    for await (const part of parts) {
      try {
        take(part);
      } catch (error) {
        refused.push(error);
        throw error;
      }
    }
  });
  // Why it was broken off, which Node 22 tells only as an answer cut short.
  await reading.catch((error) => {
    throw refused.length ? refused[0] : error;
  });
  const raw = response.rawHeaders;
  return {
    status: response.statusCode ?? 0,
    headers: raw.flatMap((name, i) => (i % 2 ? [] : [/** @type {[string, string]} */ ([name, raw[i + 1]])])),
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { values, positionals } = parseArgs({ allowPositionals: true, options: { release: { type: "string" }, signers: { type: "string" } } });
  const server = serverAt(positionals[0] ?? "");
  if (!server || !values.release || !values.signers) {
    console.error("usage: node webcheck.mjs <https://server> --release <folder> --signers <file>");
    process.exit(2);
  }
  const folder = values.release;
  const about = await readFile(path.join(folder, "RELEASE"), "utf8");
  const version = /^Moose v([0-9.]+)\n/.exec(about)?.[1] ?? "";
  const door = process.env.MOOSE_DOOR || server.door;
  const result = await checkServer({
    signers: await readFile(values.signers, "utf8"),
    get: (at, packed, take) => get(server.origin, at, packed, take, door),
    newest: async () => version,
    fetch: async (asked, file) => {
      if (asked !== version) throw new Error("the folder holds another release");
      return readFile(path.join(folder, file));
    },
  });
  console.log(JSON.stringify(result));
  process.exit(result.kind === "match" ? 0 : 1);
}
