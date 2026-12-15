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
const MAX_REDIRECTS = 3;
const TIMEOUT_MS = 5000;
const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// Whether `address` (an IP address as text) is on this machine or a
/// private, shared or link-local network.
export function isPrivateAddress(/** @type {string} */ address) {
  const v4 = address.startsWith("::ffff:") ? address.slice(7) : address;
  if (isIP(v4) === 4) {
    const [a, b] = v4.split(".").map(Number);
    return (
      a === 0 ||
      a === 10 ||
      a === 127 ||
      (a === 100 && b >= 64 && b <= 127) ||
      (a === 169 && b === 254) ||
      (a === 172 && b >= 16 && b <= 31) ||
      (a === 192 && b === 168) ||
      a >= 224
    );
  }
  const v6 = address.toLowerCase();
  const mapped = /^::ffff:([0-9a-f]{1,4}):([0-9a-f]{1,4})$/.exec(v6);
  if (mapped) {
    const [high, low] = [parseInt(mapped[1], 16), parseInt(mapped[2], 16)];
    return isPrivateAddress(`${high >> 8}.${high & 255}.${low >> 8}.${low & 255}`);
  }
  // Other addresses that embed IPv4 ones (compatible, NAT64) count as
  // private, as do loopback, unique-local, link-local and multicast.
  return v6.startsWith("::") || v6.startsWith("64:ff9b:") || /^f[cd]/.test(v6) || /^fe[89ab]/.test(v6) || /^ff/.test(v6);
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

/// Looks a host name up as Node's connections do, refusing it unless
/// every address it has is public. The connection goes to an address this
/// checked, so a name that answers differently a moment later (DNS
/// rebinding) can't lead it onto this machine's network.
/** @type {import("node:net").LookupFunction} */
export const publicLookup = (hostname, options, callback) => {
  lookup(hostname, { ...options, all: true }, (error, addresses) => {
    if (error) return callback(error, "", 4);
    if (addresses.length === 0 || addresses.some((a) => isPrivateAddress(a.address))) {
      return callback(Object.assign(new Error(`${hostname} has an address on a private network`), { code: "EPRIVATE" }), "", 4);
    }
    if (options.all) return /** @type {any} */ (callback)(null, addresses);
    callback(null, addresses[0].address, addresses[0].family);
  });
};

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
      { method: "GET", headers: { "user-agent": "ComVOIP link preview", ...headers }, lookup: publicLookup, signal: init.signal ?? undefined },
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

/// What a page's head says of it: Open Graph first, then its title and
/// description. Within the limits comvoip-client's `rich` checks.
export function describePage(/** @type {string} */ html, /** @type {URL} */ url) {
  const head = html.slice(0, MAX_PAGE_BYTES);
  /** @type {Record<string, string>} */
  const meta = {};
  for (const tag of head.match(/<meta\b[^>]*>/gi) ?? []) {
    const attrs = Object.fromEntries(
      [...tag.matchAll(/([a-z:-]+)\s*=\s*("([^"]*)"|'([^']*)'|([^\s>]+))/gi)].map((m) => [
        m[1].toLowerCase(),
        m[3] ?? m[4] ?? m[5] ?? "",
      ]),
    );
    const key = (attrs.property ?? attrs.name ?? "").toLowerCase();
    if (key && attrs.content !== undefined && !(key in meta)) meta[key] = decode(attrs.content);
  }
  const titleTag = /<title\b[^>]*>([\s\S]*?)<\/title>/i.exec(head);
  const title = meta["og:title"] || meta["twitter:title"] || (titleTag ? decode(titleTag[1]) : "");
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
/** @param {(url: string, init: RequestInit) => Promise<Response>} fetcher */
export async function makePreview(fetcher, /** @type {unknown} */ link) {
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
    const described = describePage(html, page.url);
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
