// @ts-check
// Link previews, made on the sender's device as they write: the page's
// title, description and image are sealed into the message, so readers
// never fetch the link and its site never learns who read it. Only a link
// the person typed is fetched, by Node with no cookies, and only from
// addresses checked as public, never this machine or its local network.

import { lookup } from "node:dns";
import http from "node:http";
import https from "node:https";
import { isIP } from "node:net";
import { Readable } from "node:stream";

/// The most of a page read, in bytes: page heads come first.
export const MAX_PAGE_BYTES = 512 * 1024;
/// The largest image read, in bytes; the app shrinks it before sending.
export const MAX_IMAGE_BYTES = 4 * 1024 * 1024;
/// The longest `<meta>` tag read, in characters. A real one is far shorter.
const MAX_TAG_LENGTH = 8192;
const MAX_REDIRECTS = 3;
const TIMEOUT_MS = 5000;
const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// Whether `address` (an IP address as text) is on this machine, a
/// private, shared or link-local network, or anywhere else no public site
/// is: reserved, documentation, benchmarking and multicast ranges, and
/// IPv6 addresses that carry such an IPv4 address or tunnel to one.
export function isPrivateAddress(/** @type {string} */ address) {
  const v4 = address.startsWith("::ffff:") ? address.slice(7) : address;
  if (isIP(v4) === 4) {
    const [a, b, c] = v4.split(".").map(Number);
    return (
      a === 0 ||
      a === 10 ||
      a === 127 ||
      (a === 100 && b >= 64 && b <= 127) ||
      (a === 169 && b === 254) ||
      (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 0 && (c === 0 || c === 2)) ||
      (a === 192 && b === 88 && c === 99) ||
      (a === 192 && b === 168) ||
      (a === 198 && (b === 18 || b === 19)) ||
      (a === 198 && b === 51 && c === 100) ||
      (a === 203 && b === 0 && c === 113) ||
      // Multicast, reserved and broadcast: 224.0.0.0 and up.
      a >= 224
    );
  }
  const groups = ipv6Groups(address);
  if (!groups) return true;
  const [g0, g1, g2] = groups;
  const v4At = (/** @type {number} */ high, /** @type {number} */ low) => `${high >> 8}.${high & 255}.${low >> 8}.${low & 255}`;
  // IPv4-mapped: as the IPv4 address it maps.
  if (groups.slice(0, 5).every((g) => g === 0) && groups[5] === 0xffff) return isPrivateAddress(v4At(groups[6], groups[7]));
  // 6to4 (2002::/16): as the IPv4 address it tunnels to.
  if (g0 === 0x2002) return isPrivateAddress(v4At(g1, g2));
  // Teredo (2001::/32) and documentation (2001:db8::/32).
  if (g0 === 0x2001 && (g1 === 0 || g1 === 0xdb8)) return true;
  // Only global unicast (2000::/3) is public: this leaves out loopback,
  // IPv4-compatible and NAT64 (64:ff9b::/96) addresses, discard-only,
  // unique-local, link- and site-local, and multicast.
  return (g0 & 0xe000) !== 0x2000;
}

/// The eight 16-bit groups of an IPv6 address as text (an IPv4 address
/// in its last 32 bits too), or null if it isn't one.
function ipv6Groups(/** @type {string} */ address) {
  if (isIP(address) !== 6) return null;
  let text = address.toLowerCase();
  const dotted = /^(.*:)(\d+\.\d+\.\d+\.\d+)$/.exec(text);
  if (dotted) {
    const [a, b, c, d] = dotted[2].split(".").map(Number);
    text = `${dotted[1]}${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`;
  }
  const [head, tail] = text.split("::");
  const part = (/** @type {string | undefined} */ s) => (s ? s.split(":").map((g) => parseInt(g, 16)) : []);
  const front = part(head);
  const back = part(tail);
  const groups = tail === undefined ? front : [...front, ...Array(8 - front.length - back.length).fill(0), ...back];
  return groups.length === 8 ? groups : null;
}

/// The link as a URL that may be previewed, or null: http(s) on the
/// default ports, to a public host name or address.
export function previewable(/** @type {string} */ text) {
  let url;
  try {
    url = new URL(text);
  } catch {
    return null;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  if (url.username || url.password || url.port) return null;
  const host = url.hostname.replace(/^\[|\]$/g, "").toLowerCase();
  if (isIP(host)) return isPrivateAddress(host) ? null : url;
  if (!host.includes(".") || /\.(localhost|local|internal|lan|home\.arpa)$/.test(host)) return null;
  return url;
}

/// A lookup that asks `resolve` (Node's `dns.lookup`, or a stand-in) as
/// Node's connections do, refusing a name unless every address it has is
/// public. The connection goes to an address this checked, so a name that
/// answers differently a moment later (DNS rebinding) can't lead it onto
/// this machine's network.
/** @returns {import("node:net").LookupFunction} */
export function makePublicLookup(/** @type {typeof lookup} */ resolve) {
  return (hostname, options, callback) => resolve(hostname, { ...options, all: true }, (error, addresses) => {
    if (error) return callback(error, "", 4);
    if (addresses.length === 0 || addresses.some((a) => isPrivateAddress(a.address))) {
      return callback(Object.assign(new Error(`${hostname} has an address on a private network`), { code: "EPRIVATE" }), "", 4);
    }
    if (options.all) return /** @type {any} */ (callback)(null, addresses);
    callback(null, addresses[0].address, addresses[0].family);
  });
}

export const publicLookup = makePublicLookup(lookup);

/// A fetch for previews: Node's own requests, connecting only to the
/// addresses `publicLookup` allowed, never following a redirect, sending
/// no cookies.
/** @type {(url: string, init: RequestInit) => Promise<Response>} */
export function pinnedFetch(url, init) {
  return new Promise((resolve, reject) => {
    const target = new URL(url);
    const headers = /** @type {Record<string, string>} */ (init.headers ?? {});
    const request = (target.protocol === "https:" ? https : http).request(
      target,
      { method: "GET", headers: { "user-agent": "Moose link preview", ...headers }, lookup: publicLookup, signal: init.signal ?? undefined },
      (response) => {
        try {
          const status = response.statusCode ?? 0;
          const out = new Headers();
          for (const [name, value] of Object.entries(response.headers)) {
            if (value !== undefined) out.set(name, Array.isArray(value) ? value.join(", ") : value);
          }
          const empty = [101, 204, 205, 304].includes(status) || status < 200;
          if (empty) response.resume();
          const body = empty ? null : /** @type {ReadableStream} */ (Readable.toWeb(response));
          // A status a Response can't hold (Node's parser takes up to 999)
          // is a failed fetch.
          resolve(new Response(body, { status: status >= 200 && status <= 599 ? status : 502, headers: out }));
        } catch (error) {
          response.destroy();
          reject(error);
        }
      },
    );
    request.on("error", reject);
    request.end();
  });
}

/// Reads at most `max` bytes of `response`'s body; null when it is longer
/// and `whole` is asked for.
async function readUpTo(/** @type {Response} */ response, /** @type {number} */ max, whole = false) {
  const reader = response.body?.getReader();
  if (!reader) return new Uint8Array();
  const parts = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > max) {
      await reader.cancel();
      if (whole) return null;
      parts.push(value.subarray(0, value.length - (size - max)));
      size = max;
      break;
    }
    parts.push(value);
  }
  const out = new Uint8Array(size);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

/// Fetches `url`, following up to 3 redirects, each checked as the first;
/// `fetcher` checks the addresses it connects to (`pinnedFetch`).
/** @param {(url: string, init: RequestInit) => Promise<Response>} fetcher */
async function fetchChecked(fetcher, /** @type {URL} */ url, /** @type {string} */ accept) {
  let at = url;
  for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
    const response = await fetcher(at.href, {
      redirect: "manual",
      credentials: "omit",
      headers: { accept },
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
    if (response.status >= 300 && response.status < 400) {
      const next = previewable(new URL(response.headers.get("location") ?? "", at).href);
      await response.body?.cancel();
      if (!next) return null;
      at = next;
      continue;
    }
    return response.ok ? { response, url: at } : null;
  }
  return null;
}

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " " };

function decode(/** @type {string} */ text) {
  return text
    .replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (whole, name) => {
      if (name[0] === "#") {
        const code = name[1] === "x" || name[1] === "X" ? parseInt(name.slice(2), 16) : parseInt(name.slice(1), 10);
        return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : whole;
      }
      return ENTITIES[/** @type {keyof typeof ENTITIES} */ (name.toLowerCase())] ?? whole;
    })
    .replace(/\s+/g, " ")
    .trim();
}

function clip(/** @type {string} */ text, /** @type {number} */ max) {
  const chars = [...text];
  return chars.length <= max ? text : `${chars.slice(0, max - 1).join("")}…`;
}

/// The `<meta>` tags of `html`. This and what reads the tags look at each
/// character a fixed number of times: the page is a stranger's, and may be
/// made to take long.
function* metaTags(/** @type {string} */ html) {
  const start = /<meta\b/gi;
  for (let found = start.exec(html); found; found = start.exec(html)) {
    const end = html.indexOf(">", found.index);
    if (end < 0) return;
    if (end - found.index < MAX_TAG_LENGTH) yield html.slice(found.index, end + 1);
    start.lastIndex = end + 1;
  }
}

/// The text of `html`'s first title that is closed, or "".
function titleText(/** @type {string} */ html) {
  const start = /<title\b/i.exec(html);
  const from = start ? html.indexOf(">", start.index) + 1 : 0;
  if (from === 0) return "";
  const text = html.slice(from);
  const end = text.search(/<\/title>/i);
  return end < 0 ? "" : text.slice(0, end);
}

/// What a page's head says of it: Open Graph first, then its title and
/// description. Within the limits moose-client's `rich` checks.
/** @typedef {{ title: string, description: string, site: string, image: URL | null }} PageDescription */
/** @returns {PageDescription} */
export function describePage(/** @type {string} */ html, /** @type {URL} */ url) {
  const head = html.slice(0, MAX_PAGE_BYTES);
  /** @type {Record<string, string>} */
  const meta = {};
  for (const tag of metaTags(head)) {
    const attrs = Object.fromEntries(
      // A name is only tried from its first letter: from each of them, a
      // long one without a value would take the square of its length.
      [...tag.matchAll(/(?<![a-z:-])([a-z:-]+)\s*=\s*("([^"]*)"|'([^']*)'|([^\s>]+))/gi)].map((m) => [
        m[1].toLowerCase(),
        m[3] ?? m[4] ?? m[5] ?? "",
      ]),
    );
    const key = (attrs.property ?? attrs.name ?? "").toLowerCase();
    if (key && attrs.content !== undefined && !(key in meta)) meta[key] = decode(attrs.content);
  }
  const title = meta["og:title"] || meta["twitter:title"] || decode(titleText(head));
  const description = meta["og:description"] || meta["twitter:description"] || meta.description || "";
  let image = null;
  const imageUrl = meta["og:image"] || meta["twitter:image"];
  if (imageUrl) {
    try {
      image = previewable(new URL(imageUrl, url).href);
    } catch {
      image = null;
    }
  }
  return {
    title: clip(title, 300),
    description: clip(description, 1000),
    site: clip(meta["og:site_name"] || url.hostname.replace(/^www\./, ""), 100),
    image,
  };
}

/// A preview of `link`, or null when it can't be made. Its image, if any,
/// is returned as fetched; the app redraws it small before sending.
/// `describe` is `describePage`, or what runs it elsewhere.
/**
 * @param {(url: string, init: RequestInit) => Promise<Response>} fetcher
 * @param {unknown} link
 * @param {(html: string, url: URL) => PageDescription | Promise<PageDescription>} describe
 */
export async function makePreview(fetcher, link, describe = describePage) {
  if (typeof link !== "string" || link.length > 2048) return null;
  const url = previewable(link);
  if (!url) return null;
  try {
    const page = await fetchChecked(fetcher, url, "text/html,application/xhtml+xml;q=0.9,*/*;q=0.1");
    if (!page) return null;
    const type = (page.response.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase();
    if (IMAGE_TYPES.includes(type)) {
      const bytes = await readUpTo(page.response, MAX_IMAGE_BYTES, true);
      return { title: "", description: "", site: url.hostname.replace(/^www\./, ""), image: bytes && { type, bytes } };
    }
    if (type !== "text/html" && type !== "application/xhtml+xml") {
      await page.response.body?.cancel();
      return null;
    }
    const html = new TextDecoder().decode((await readUpTo(page.response, MAX_PAGE_BYTES)) ?? undefined);
    const described = await describe(html, page.url);
    if (!described.title && !described.description) return null;
    let image = null;
    if (described.image) {
      const got = await fetchChecked(fetcher, described.image, IMAGE_TYPES.join(","));
      const imageType = (got?.response.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase();
      if (got && IMAGE_TYPES.includes(imageType)) {
        const bytes = await readUpTo(got.response, MAX_IMAGE_BYTES, true);
        if (bytes) image = { type: imageType, bytes };
      } else {
        await got?.response.body?.cancel();
      }
    }
    return { title: described.title, description: described.description, site: described.site, image };
  } catch (error) {
    console.error(`couldn't preview ${url.host}: ${error}`);
    return null;
  }
}
