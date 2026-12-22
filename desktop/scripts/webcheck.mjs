// Runs the website check (src/webcheck.js) from a terminal, against a
// release in a folder: for scripts/install-test.sh, and to look at a result
// more closely than the app shows it.
//
//   node desktop/scripts/webcheck.mjs https://chat.example.org --release <folder> --signers deploy/release-signers
//
// Prints the result as JSON; ends with 0 only where the website matches. For
// a certificate the system doesn't trust, name its CA in NODE_EXTRA_CA_CERTS.
import { readFile } from "node:fs/promises";
import https from "node:https";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import zlib from "node:zlib";
import { browserName, checkServer, LATE_MS, MOST_BYTES, MOST_IN_ALL, serverAt } from "../src/webcheck.js";

/** @type {Record<string, (bytes: Buffer, options: { maxOutputLength: number }) => Buffer>} */
const UNPACK = { gzip: zlib.gunzipSync, deflate: zlib.inflateSync, br: zlib.brotliDecompressSync, zstd: zlib.zstdDecompressSync };

/**
 * One answer, whole and unpacked, as main.js `askFor` gets it from Chromium.
 * @returns {Promise<import("../src/webcheck.js").Answer>}
 */
export function get(/** @type {string} */ url, /** @type {Record<string, string>} */ headers, budget = { left: MOST_IN_ALL }) {
  return new Promise((resolve, reject) => {
    const request = https.get(url, { headers, signal: AbortSignal.timeout(LATE_MS) }, (response) => {
      /** @type {Buffer[]} */
      const parts = [];
      let size = 0;
      response.on("data", (part) => {
        parts.push(part);
        size += part.length;
        if (size > MOST_BYTES) request.destroy(new Error("too long"));
      });
      response.on("error", reject);
      response.on("end", () => {
        if (!response.complete) return reject(new Error("broke off"));
        try {
          const packed = response.headers["content-encoding"];
          const all = Buffer.concat(parts);
          const body = packed && packed !== "identity" ? UNPACK[packed](all, { maxOutputLength: MOST_BYTES }) : all;
          budget.left -= body.length;
          if (budget.left < 0) throw new Error("too long");
          const raw = response.rawHeaders;
          const sent = raw.flatMap((name, i) => (i % 2 ? [] : [/** @type {[string, string]} */ ([name, raw[i + 1]])]));
          resolve({ status: response.statusCode ?? 0, headers: sent, body });
        } catch (error) {
          reject(error);
        }
      });
    });
    request.on("error", reject);
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { values, positionals } = parseArgs({ allowPositionals: true, options: { release: { type: "string" }, signers: { type: "string" } } });
  const origin = serverAt(positionals[0] ?? "");
  if (!origin || !values.release || !values.signers) {
    console.error("usage: node webcheck.mjs <https://server> --release <folder> --signers <file>");
    process.exit(2);
  }
  const folder = values.release;
  const about = await readFile(path.join(folder, "RELEASE"), "utf8");
  const version = /^Moose v([0-9.]+)\n/.exec(about)?.[1] ?? "";
  const budget = { left: MOST_IN_ALL };
  const browser = { "User-Agent": browserName(process.platform, "140") };
  const result = await checkServer({
    origin,
    signers: await readFile(values.signers, "utf8"),
    get: (url, headers) => get(url, { ...browser, ...headers }, budget),
    newest: async () => version,
    fetch: async (asked, file) => {
      if (asked !== version) throw new Error("the folder holds another release");
      return readFile(path.join(folder, file));
    },
  });
  console.log(JSON.stringify(result));
  process.exit(result.kind === "match" ? 0 : 1);
}
