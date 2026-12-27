// @ts-check
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { after, before, test } from "node:test";
import { patiently } from "../src/patience.js";

/** What each request came to on the server: how much was sent, and whether it was closed before its answer. */
const seen = /** @type {Record<string, { bytes: number, closed: boolean, type?: string }>} */ ({});
const server = createServer((request, response) => {
  const one = (seen[request.url ?? ""] = /** @type {typeof seen[string]} */ ({ bytes: 0, closed: false, type: request.headers["content-type"] }));
  request.on("data", (part) => {
    one.bytes += part.length;
    // A connection that is slow to take it.
    if (request.url === "/slow-line") request.pause(), setTimeout(() => request.resume(), 20);
  });
  response.on("close", () => (one.closed = !response.writableEnded));
  if (request.url === "/slow-answer") {
    response.writeHead(200).write("a");
    setTimeout(() => response.end("b"), 400);
  } else if (request.url === "/early") response.end("early");
  else if (request.url !== "/never" && request.url !== "/never-sent") request.on("end", () => response.end("ok"));
});
let at = "";
before(() => new Promise((ready) => server.listen(0, "127.0.0.1", () => ((at = `http://127.0.0.1:${/** @type {any} */ (server.address()).port}`), ready(undefined)))));
after(() => (server.closeAllConnections(), server.close()));

const limits = { answer: 150, sent: 150, byte: 1 / 1000 };
const ask = (/** @type {string} */ path, /** @type {any} */ init = {}) => patiently((request, more) => fetch(request, more), new Request(at + path, init), limits);
/** A body whose parts come slowly. */
const slowly = (parts = 5) =>
  new ReadableStream({
    async pull(to) {
      await new Promise((later) => setTimeout(later, 80));
      if (parts-- > 0) to.enqueue(new Uint8Array(1000));
      else to.close();
    },
  });
const wait = (/** @type {number} */ ms) => new Promise((later) => setTimeout(later, ms));

test("a request that is never answered is given up, and its connection let go", async () => {
  await assert.rejects(ask("/never"), { name: "AbortError" });
  await assert.rejects(ask("/never-sent", { method: "POST", body: "hello" }), { name: "AbortError" });
  await wait(50);
  assert.deepEqual([seen["/never"].closed, seen["/never-sent"].closed, seen["/never-sent"].bytes], [true, true, 5]);
});

test("what is sent and what is answered take as long as they need", async () => {
  const sent = await ask("/slow-sent", { method: "PUT", body: slowly(), duplex: "half", headers: { "content-type": "application/octet-stream" } });
  assert.equal(await sent.text(), "ok");
  assert.deepEqual(seen["/slow-sent"], { bytes: 5000, closed: false, type: "application/octet-stream" });
  assert.equal(await (await ask("/slow-answer")).text(), "ab");
  // Taken from the page at once, as Electron does, and sent for longer than `sent`.
  const took = Date.now();
  const all = async (/** @type {Request} */ request, /** @type {any} */ more) => fetch(new Request(request, { ...more, body: await new Response(more.body).bytes() }), { signal: more.signal });
  const slow = await patiently(all, new Request(`${at}/slow-line`, { method: "PUT", body: new Uint8Array(1_500_000) }), limits);
  assert.equal(await slow.text(), "ok");
  assert.ok(Date.now() - took > limits.sent, `${Date.now() - took} ms`);
  const early = await ask("/early", { method: "PUT", body: slowly(), duplex: "half" });
  await wait(700);
  assert.equal(await early.text(), "early");
});
