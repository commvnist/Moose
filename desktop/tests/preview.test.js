// Which links the desktop app previews, and what it reads from a page: a
// wrong answer fetches a machine on the person's network, or seals a
// misleading preview into their message.

import { test } from "node:test";
import assert from "node:assert/strict";
import { describePage, isPrivateAddress, makePreview, makePublicLookup, pinnedFetch, previewable } from "../src/preview.js";

test("only public web addresses on default ports are previewed", () => {
  for (const link of ["https://example.com/a?b#c", "http://news.example.org/", "https://93.184.215.14/x", "https://[2606:4700::1]/"]) {
    assert.ok(previewable(link), link);
  }
  for (const link of [
    "ftp://example.com/",
    "javascript:alert(1)",
    "https://localhost/",
    "https://printer.local/",
    "https://router.lan/",
    "https://intranet/",
    "https://127.0.0.1/",
    "https://10.1.2.3/",
    "https://172.20.0.1/",
    "https://192.168.1.1/",
    "https://169.254.169.254/latest/meta-data",
    "https://100.100.1.1/",
    "https://[::1]/",
    "https://[fd00::1]/",
    "https://[fe80::1]/",
    "https://[::ffff:127.0.0.1]/",
    "https://[::ffff:10.0.0.1]/",
    "https://[64:ff9b::a00:1]/",
    "https://example.com:8443/",
    "https://user:pass@example.com/",
  ]) {
    assert.equal(previewable(link), null, link);
  }
  assert.equal(isPrivateAddress("172.32.0.1"), false);
  assert.equal(isPrivateAddress("172.31.255.255"), true);
});

test("addresses no one outside reaches, or that lead to one, are private", () => {
  for (const address of [
    "198.18.0.1", // benchmarking, 198.18.0.0/15
    "198.19.255.255",
    "192.0.0.8", // protocol assignments
    "192.0.2.1", // documentation
    "198.51.100.7",
    "203.0.113.9",
    "192.88.99.1", // 6to4 relays
    "224.0.0.1", // multicast
    "240.0.0.1", // reserved
    "255.255.255.255",
    "2002:7f00:1::", // 6to4 around 127.0.0.1
    "2002:a00:1::1", // 6to4 around 10.0.0.1
    "2002:7f00:0001:0000:0000:0000:0000:0001",
    "2001:0:4136:e378:8000:63bf:3fff:fdd2", // Teredo
    "2001:0000:4136:e378:8000:63bf:3fff:fdd2",
    "2001:db8::1", // documentation
    "ff02::1", // multicast
    "fec0::1", // site-local
    "100::1", // discard
  ]) {
    assert.equal(isPrivateAddress(address), true, address);
  }
  for (const address of ["198.17.255.255", "198.20.0.1", "223.255.255.255", "2002:5db8:d70e::1", "2001:4860:4860::8888", "2606:4700::1", "::ffff:93.184.215.14"]) {
    assert.equal(isPrivateAddress(address), false, address);
  }
});

test("a name with any private address is refused, though others are public", async () => {
  /** @param {{ address: string, family: number }[]} answer */
  const resolving = (answer) =>
    makePublicLookup(/** @type {any} */ ((/** @type {string} */ _host, /** @type {object} */ _options, /** @type {Function} */ callback) => callback(null, answer)));
  const ask = (/** @type {import("node:net").LookupFunction} */ lookup) =>
    new Promise((done) => lookup("mixed.example", { all: false }, (error, address) => done(error ? error.code : address)));
  const both = [
    { address: "93.184.215.14", family: 4 },
    { address: "127.0.0.1", family: 4 },
  ];
  assert.equal(await ask(resolving(both)), "EPRIVATE");
  assert.equal(await ask(resolving([...both].reverse())), "EPRIVATE");
  assert.equal(await ask(resolving([both[0]])), "93.184.215.14");
});

test("a page is described by Open Graph first, decoded and cut to the limits", () => {
  const page = `<html><head><title>Fallback</title>
    <meta property="og:title" content="Tom &amp; Jerry&#39;s &#x1F600;">
    <meta name="description" content='${"long ".repeat(400)}'>
    <meta property="og:image" content="/cover.png">
    <meta property="og:site_name" content="Cartoons"></head>`;
  const got = describePage(page, new URL("https://www.example.com/show"));
  assert.equal(got.title, "Tom & Jerry's 😀");
  assert.equal([...got.description].length, 1000);
  assert.ok(got.description.endsWith("…"));
  assert.equal(got.site, "Cartoons");
  assert.equal(got.image?.href, "https://www.example.com/cover.png");
  const plain = describePage("<title>Just a title</title>", new URL("https://www.example.com/"));
  assert.deepEqual(plain, { title: "Just a title", description: "", site: "example.com", image: null });
  // An image on the local network is left out.
  assert.equal(describePage('<meta property="og:image" content="http://192.168.0.1/x.png">', new URL("https://example.com/")).image, null);
});

// The app can do nothing else while it reads a page, so a page made to be
// slow must take no longer than others. Unhurried, each takes a few
// milliseconds; read badly, from ten seconds up.
for (const [what, html] of /** @type {const} */ ([
  ["tags that never end", "<meta".repeat(100_000)],
  ["one endless attribute name", `<meta ${"a".repeat(500_000)}>`],
  ["long attribute names in many tags", `<meta ${"a".repeat(8000)}>`.repeat(64)],
  ["titles that never end", "<title>".repeat(70_000)],
])) {
  test(`a page of ${what} is read in no time`, () => {
    const started = performance.now();
    describePage(html, new URL("https://example.com/"));
    const took = performance.now() - started;
    assert.ok(took < 1000, `took ${Math.round(took)} ms`);
  });
}

test("a redirect to a private address is not followed", async () => {
  /** @type {string[]} */
  const fetched = [];
  /** @param {string} url */
  const fetcher = async (url) => {
    fetched.push(url);
    return new Response(null, { status: 302, headers: { location: "http://127.0.0.1/admin" } });
  };
  assert.equal(await makePreview(fetcher, "https://93.184.215.14/go"), null);
  assert.deepEqual(fetched, ["https://93.184.215.14/go"]);
});

test("a page's text past the limit is not read, and a type that isn't a page or image gives no preview", async () => {
  const big = `<title>Big</title>${"x".repeat(2_000_000)}`;
  const got = await makePreview(async () => new Response(big, { headers: { "content-type": "text/html" } }), "https://93.184.215.14/");
  assert.equal(got?.title, "Big");
  const pdf = await makePreview(
    async () => new Response("%PDF", { headers: { "content-type": "application/pdf" } }),
    "https://93.184.215.14/a.pdf",
  );
  assert.equal(pdf, null);
});

test("a name that leads to this machine is never connected to, whatever it answered before", async () => {
  const { createServer } = await import("node:http");
  let hits = 0;
  const server = createServer((_req, res) => {
    hits += 1;
    res.end("<title>local</title>");
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", () => done(undefined)));
  const port = /** @type {import("node:net").AddressInfo} */ (server.address()).port;
  try {
    await assert.rejects(pinnedFetch(`http://localhost:${port}/`, {}), /private network/);
    assert.equal(hits, 0);
  } finally {
    server.close();
  }
});

test("a status no fetch can hold is answered as a failed fetch, not thrown", { timeout: 5000 }, async () => {
  const { createServer } = await import("node:net");
  const server = createServer((s) => s.on("data", () => s.end("HTTP/1.1 999 Odd\r\ncontent-length: 0\r\n\r\n")));
  await new Promise((done) => server.listen(0, "127.0.0.1", () => done(undefined)));
  server.unref();
  const port = /** @type {import("node:net").AddressInfo} */ (server.address()).port;
  try {
    const response = await pinnedFetch(`http://127.0.0.1:${port}/`, {});
    assert.equal(response.ok, false);
  } finally {
    server.close();
  }
});
