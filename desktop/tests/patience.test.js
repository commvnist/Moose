// @ts-check
// Over Node's fetch; what Electron makes of the answer is in window.spec.ts.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { after, before, test } from "node:test";
import { ANSWER_MS, BYTE_MS, patiently } from "../src/patience.js";

/** What each request came to on the server: how much was sent, and whether it was closed before its answer. */
const seen = /** @type {Record<string, { bytes: number, closed: boolean, type?: string }>} */ ({});
const server = createServer((request, response) => {
  const one = (seen[request.url ?? ""] = /** @type {typeof seen[string]} */ ({ bytes: 0, closed: false, type: request.headers["content-type"] }));
  request.on("data", (part) => {
    one.bytes += part.length;
    // A connection that is slow to take it.
    if (request.url === "/v1/media/slow-line") request.pause(), setTimeout(() => request.resume(), 60);
  });
  response.on("close", () => (one.closed = !response.writableEnded));
  if (request.url === "/slow-answer") {
    response.writeHead(200).write("a");
    setTimeout(() => response.end("b"), limits.answer + 200);
  } else if (request.url === "/early") response.end("early");
  else if (!request.url?.startsWith("/never")) request.on("end", () => response.end("ok"));
});
let at = "";
before(() => new Promise((ready) => server.listen(0, "127.0.0.1", () => ((at = `http://127.0.0.1:${/** @type {any} */ (server.address()).port}`), ready(undefined)))));
after(() => (server.closeAllConnections(), server.close()));

/** Long enough for a busy computer to begin an answer. */
const limits = { answer: 1_000, byte: 1 / 100_000 };
const ask = (/** @type {string} */ path, /** @type {any} */ init = {}, answer = limits.answer) => patiently((request, more) => fetch(request, more), new Request(at + path, init), { ...limits, answer });
/** A body whose parts come slowly. */
const slowly = (parts = 5) =>
  new ReadableStream({
    async pull(to) {
      await new Promise((later) => setTimeout(later, 250));
      if (parts-- > 0) to.enqueue(new Uint8Array(1000));
      else to.close();
    },
  });
const wait = (/** @type {number} */ ms) => new Promise((later) => setTimeout(later, ms));

test("a request that is never answered is given up, and its connection let go", async () => {
  await assert.rejects(ask("/never"), { name: "AbortError" });
  await assert.rejects(ask("/never-sent", { method: "POST", body: "hello" }), { name: "AbortError" });
  while (!seen["/never"].closed || !seen["/never-sent"].closed) await wait(20);
  assert.deepEqual([seen["/never"].closed, seen["/never-sent"].closed, seen["/never-sent"].bytes], [true, true, 5]);
});

test("what is sent and what is answered take as long as they need", async () => {
  const sent = await ask("/slow-sent", { method: "PUT", body: slowly(), duplex: "half", headers: { "content-type": "application/octet-stream" } });
  assert.equal(await sent.text(), "ok");
  assert.deepEqual(seen["/slow-sent"], { bytes: 5000, closed: false, type: "application/octet-stream" });
  assert.equal(await (await ask("/slow-answer")).text(), "ab");
  // Taken from the page at once, as Electron does, and sent for longer than any limit.
  const took = Date.now();
  const all = async (/** @type {Request} */ request, /** @type {any} */ more) => fetch(new Request(request, { ...more, body: await new Response(more.body).bytes() }), { signal: more.signal });
  const slow = await patiently(all, new Request(`${at}/v1/media/slow-line`, { method: "PUT", body: new Uint8Array(1_500_000) }), limits);
  assert.equal(await slow.text(), "ok");
  assert.ok(Date.now() - took > limits.answer, `${Date.now() - took} ms`);
  const early = await ask("/early", { method: "PUT", body: slowly(), duplex: "half" });
  await wait(limits.answer + 200);
  assert.equal(await early.text(), "early");
});

test("nothing is given up that the page still waits for", () => {
  const number = (/** @type {string} */ file, /** @type {string} */ name) =>
    Number(new RegExp(`const ${name} = ([\\d_]+);`).exec(readFileSync(new URL(`../../web/src/shared/${file}`, import.meta.url), "utf8"))?.[1].replaceAll("_", ""));
  assert.ok(ANSWER_MS > number("refusal.ts", "QUIET_MS"));
  assert.ok(BYTE_MS >= 1000 / number("ways.ts", "SLOWEST"));
});

test("an answer is given back untouched, which Electron needs to end it with its page", async () => {
  const response = new Response("a");
  assert.equal(await patiently(async () => response, new Request(`${at}/x`), limits), response);
  assert.equal(Object.hasOwn(response, "body"), false);
});
