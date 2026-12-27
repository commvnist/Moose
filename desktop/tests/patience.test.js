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
  } else if (request.url?.startsWith("/drips")) {
    let left = 12;
    const drip = setInterval(() => (left-- > 0 ? response.write("a") : (clearInterval(drip), response.end())), 50);
  } else if (request.url === "/early") response.end("early");
  else if (!request.url?.startsWith("/never")) request.on("end", () => response.end("ok"));
});
let at = "";
before(() => new Promise((ready) => server.listen(0, "127.0.0.1", () => ((at = `http://127.0.0.1:${/** @type {any} */ (server.address()).port}`), ready(undefined)))));
after(() => (server.closeAllConnections(), server.close()));

const limits = { answer: 150, sent: 150, byte: 1 / 100_000 };
/** What Electron makes of an answer: it reads its body alone. */
const text = (/** @type {Response} */ response) => new Response(response.body).text();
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
  assert.equal(await text(sent), "ok");
  assert.deepEqual(seen["/slow-sent"], { bytes: 5000, closed: false, type: "application/octet-stream" });
  assert.equal(await text(await ask("/slow-answer")), "ab");
  // Taken from the page at once, as Electron does, and sent for longer than any limit.
  const took = Date.now();
  const all = async (/** @type {Request} */ request, /** @type {any} */ more) => fetch(new Request(request, { ...more, body: await new Response(more.body).bytes() }), { signal: more.signal });
  const slow = await patiently(all, new Request(`${at}/slow-line`, { method: "PUT", body: new Uint8Array(1_500_000) }), limits);
  assert.equal(await text(slow), "ok");
  assert.ok(Date.now() - took > limits.sent, `${Date.now() - took} ms`);
  const early = await ask("/early", { method: "PUT", body: slowly(), duplex: "half" });
  await wait(700);
  assert.equal(await text(early), "early");
});

test("a request that waits its turn isn't given up while something still comes from that server, or a file goes there", async () => {
  // As the seventh, behind six that hold the connections.
  const given = async (/** @type {Promise<unknown>} */ asked) => {
    const since = performance.now();
    await assert.rejects(asked, { name: "AbortError" });
    return performance.now() - since;
  };
  const drips = await ask("/drips");
  const [after, all] = await Promise.all([given(ask("/never-1")), text(drips)]);
  assert.equal(all, "a".repeat(12));
  assert.ok(after > 600, `${after} ms`);
  const file = ask("/v1/media/x", { method: "PUT", body: slowly(8), duplex: "half" });
  const [later, sent] = await Promise.all([given(ask("/never-2")), file.then(text)]);
  assert.equal(sent, "ok");
  assert.ok(later > 600, `${later} ms`);
  assert.ok((await given(ask("/never-3"))) < 400, "and is after that");
});

test("a page that wants no more of an answer lets its connection go", async () => {
  const drips = await ask("/drips?all");
  assert.equal(drips.status, 200);
  await drips.body?.cancel();
  await wait(100);
  assert.equal(seen["/drips?all"].closed, true);
});
