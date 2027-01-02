// A page that saves a large file (log/save.ts) with the worker's own code
// (worker/downloads.ts) in it, from a server and into disks that are made up:
// what is given and written is counted, and a test says what goes wrong.

import { fileURLToPath } from "node:url";
import { createServer, type ViteDevServer } from "vite";

/// Stands in for the page's session: the requests go to the download code.
const SESSION = `
  import init, * as wasm from "/src/wasm/moose_wasm.js";
  import { Downloads } from "/src/worker/downloads.ts";
  await init();

  const t = (window.t = {
    size: 0, alter: -1, drop: -1, cut: 0, fullAtEnd: false, dismiss: false, before: false,
    ranges: [], given: 0, written: 0, ahead: 0, picked: 0, closed: 0, aborted: 0, removed: 0,
  });
  const key = JSON.parse(wasm.attachment_keys()).key;
  const [CHUNK, SEALED] = wasm.attachment_chunk();
  const plain = (i) => {
    const bytes = new Uint8Array(Math.min(CHUNK, t.size - i * CHUNK)).fill(i % 251);
    new DataView(bytes.buffer).setUint32(0, i);
    return bytes;
  };

  const real = window.fetch.bind(window);
  window.fetch = async (url, init) => {
    if (!String(url).startsWith("https://files.test/")) return real(url, init);
    const from = Number(/bytes=(\\d+)-/.exec(init.headers.range ?? "")?.[1] ?? 0);
    t.ranges.push(from);
    const expected = wasm.attachment_fetch_len(t.size, 0);
    const chunks = Math.ceil(expected / SEALED);
    const end = t.cut || expected;
    let at = from;
    const body = new ReadableStream(
      {
        pull(out) {
          if (at >= end) return out.close();
          const i = Math.floor(at / SEALED);
          if (i === t.drop) {
            t.drop = -1;
            return out.error(new TypeError("network error"));
          }
          const bytes = plain(i);
          const sealed = wasm.attachment_seal_chunk(key, i, i === chunks - 1, bytes);
          if (i === t.alter) sealed[100] ^= 1;
          const part = sealed.slice(at - i * SEALED, Math.min(sealed.length, end - i * SEALED));
          at += part.length;
          t.given += bytes.length;
          t.ahead = Math.max(t.ahead, t.given - t.written);
          out.enqueue(part);
        },
      },
      { highWaterMark: 0 },
    );
    const headers = from ? { "content-range": "bytes " + from + "-" + (expected - 1) + "/" + expected } : {};
    return new Response(body, { status: from ? 206 : 200, headers });
  };

  window.showSaveFilePicker = async () => {
    t.picked++;
    if (t.dismiss) throw new DOMException("closed", "AbortError");
    // A file that was there before the picker has its bytes still.
    let size = t.before ? 5 : 0;
    return {
      createWritable: async () => ({
        async write(bytes) {
          if (t.fullAtEnd && t.written + bytes.length === t.size) throw new DOMException("full", "QuotaExceededError");
          await new Promise((done) => setTimeout(done));
          t.written += bytes.length;
        },
        async close() {
          t.closed++;
          size = t.written;
        },
        async abort() {
          t.aborted++;
        },
      }),
      getFile: async () => ({ size }),
      remove: async () => void t.removed++,
    };
  };

  const downloads = new Downloads(
    () => ({ url: "https://files.test/file", file: { blob: "", readSecret: "s", key, type: "application/octet-stream", size: t.size }, passes: { get: async () => "pass", over() {} } }),
    () => Promise.resolve(),
  );
  export const client = {
    async request(r) {
      if (r.op === "openDownload") return downloads.start(r.where, r.channel, r.message, r.index);
      if (r.op === "nextOfDownload") return downloads.next(r.id);
      downloads.close(r.id);
      return null;
    },
  };
`;

export async function serveSave(): Promise<ViteDevServer> {
  const server = await createServer({
    root: fileURLToPath(new URL("..", import.meta.url)),
    configFile: false,
    logLevel: "error",
    cacheDir: fileURLToPath(new URL("../node_modules/.vite-save", import.meta.url)),
    // Found while the page runs, they would reload it.
    optimizeDeps: { include: ["react", "react-dom", "react/jsx-runtime", "react/jsx-dev-runtime"] },
    server: { host: "127.0.0.1", port: 0, hmr: false },
    plugins: [
      {
        name: "a-tab",
        load: (id) => (id.endsWith("/src/session.ts") ? SESSION : undefined),
        configureServer: (s) => () => void s.middlewares.use((_, response) => response.setHeader("content-type", "text/html").end("<title>a tab</title>")),
      },
    ],
  });
  await server.listen();
  return server;
}
