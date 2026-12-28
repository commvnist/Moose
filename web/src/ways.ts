// How the worker reaches servers. A private server's Caddy lets in only who
// knows its door, a secret first part of its addresses' path
// (deploy/Caddyfile): this keeps the doors this device was told of, finds out
// which of them leads in before anything is sent, and asks for a newer one
// where none does. Every request of the worker goes through `fetch` here, so
// none can forget the door; with none known, or none that works, it goes to
// the plain address, as to a server that isn't private.
//
// A door is never logged, and no error's text holds one.

import { mayOpen, mayStore, saysFull, tore } from "./disk";
import { behindDoor, isDoor, originOf, serverName, splitDoor } from "./links";
import { MOST_REFUSED, QUIET_MS } from "./refusal";
import { begun, turnOn } from "./turns";

/// What is kept of a server: its door, and whether it is private, so that
/// links to it need the door.
export interface KeptWay {
  door: string;
  hidden: boolean;
}

interface Way {
  /// The door that let this device in last.
  door: string | null;
  /// One a link or the server itself gave, which takes `door`'s place once it
  /// lets this device in; those from the account's list and its friends, the
  /// newest first, tried where neither does; and one a stranger gave, last.
  offered: string | null;
  spares: string[];
  guest: string | null;
  /// Those last turned away.
  refused: Set<string>;
  hidden: boolean;
  /// Whether `door` leads in, as last asked, and when that was.
  through: boolean;
  askedAt: number;
  asking: Promise<string | null> | null;
  /// Whether the server keeps this device out, as last found out.
  shutOut: boolean;
  lookedAt: number;
  looking: Promise<boolean> | null;
}

/// Where a server's own link goes, in the apps and on the website.
const OPEN_IT = import.meta.env?.VITE_MOOSE_PACKAGED === "1"
  ? 'Then paste it here, under "Add a server", or on the app\'s first page if you\'re signed out.'
  : "Then open it here.";

/// Said where a server keeps this device out.
export class ShutOut extends Error {
  /// `owner`: this account owns the community there, so that there may be
  /// nobody else to ask.
  constructor(host: string, owner = false) {
    const there = serverName(host);
    const whom = owner ? 'On the server itself, "sudo moose private link" shows it. If someone else runs the server, ask them.' : "Or ask its owner.";
    super(
      host === location.host
        ? `${there} doesn't let this device in without the server's link. Another device you're signed in on shows it in Settings › Privacy and security, under "Open on another device". ${whom} ${OPEN_IT} Nothing on this device is lost.`
        : `${there} doesn't let this device in. Paste the whole link you were sent for it, under "Add a server". ${whom} Nothing on this device is lost.`,
    );
  }
}

/// Longest wait for a server's word on a door.
const ENTER_MS = 5_000;
/// How long doors that didn't let this device in aren't tried again, and a
/// server that kept it out isn't looked at again. One that did counts until
/// something speaks against it (`doubt`).
const FRESH_MS = 10_000;
const LOOK_AGAIN_MS = 30_000;
/// The most spares kept of a server, each of which may be tried in turn.
const SPARES = 8;

const ways = new Map<string, Way>();

/// What the worker does for this: asks the home for `host`'s door, and keeps
/// what changed.
let home: { ask(host: string): Promise<string | null>; changed(host: string): void } = {
  ask: async () => null,
  changed: () => undefined,
};

export function waysOf(by: typeof home) {
  home = by;
}

function wayTo(host: string): Way {
  let w = ways.get(host);
  if (!w) {
    w = {
      ...{ door: null, offered: null, spares: [], guest: null, refused: new Set<string>(), hidden: false, through: false, askedAt: 0, asking: null },
      ...{ shutOut: false, lookedAt: 0, looking: null },
    };
    ways.set(host, w);
  }
  return w;
}

// -- What this site's own door is kept in ----------------------------------------

// Outside the device lock, which its server may be needed to open, and apart
// from the account: whoever signs out still has to get in to sign in again.
const DB = "moose-door";
/// How long the browser may take over it.
const KEPT_MS = 5_000;

function kept<T>(mode: IDBTransactionMode, act: (store: IDBObjectStore) => IDBRequest<T>): Promise<T | null> {
  return new Promise((resolve) => {
    // Nothing is asked of this server before this is known.
    setTimeout(() => resolve(null), KEPT_MS);
    const open = () => {
      const opening = indexedDB.open(DB, 1);
      opening.onupgradeneeded = () => opening.result.createObjectStore("ways");
      // Without storage, as in some private windows, the browser's cookie does.
      opening.onerror = () => resolve(null);
      opening.onsuccess = () => {
        const db = opening.result;
        db.onversionchange = () => db.close();
        turnOn(DB)
          .then((turn) => {
            const tx = begun(turn, () => db.transaction("ways", mode), () => resolve(null));
            const asked = act(tx.objectStore("ways"));
            tx.oncomplete = () => resolve(asked.result);
            tx.onerror = tx.onabort = () => {
              if (saysFull(tx.error)) tore();
              resolve(null);
            };
          })
          .catch(() => resolve(null))
          .finally(() => db.close());
      };
    };
    (mode === "readonly" ? mayOpen() : mayStore())
      .then(open)
      .catch(() => resolve(null));
  });
}

const own = location.host;
const loaded = kept<KeptWay | undefined>("readonly", (ways) => ways.get(own)).then((way) => way && takeKept(own, way));

function takeKept(host: string, way: Partial<KeptWay>) {
  const w = wayTo(host);
  if (typeof way.door === "string" && isDoor(way.door)) w.door ??= way.door;
  w.hidden ||= way.hidden === true;
}

/// What the account keeps of other servers.
export function takeWays(all: Record<string, KeptWay>) {
  for (const [host, way] of Object.entries(all)) if (host !== own) takeKept(host, way);
}

export function otherWays(): Record<string, KeptWay> {
  return Object.fromEntries([...ways].flatMap(([host, { door, hidden }]) => (host !== own && door ? [[host, { door, hidden }]] : [])));
}

async function keep(host: string) {
  const { door, hidden } = wayTo(host);
  if (host === own && door) await kept("readwrite", (ways) => ways.put({ door, hidden } satisfies KeptWay, own));
  home.changed(host);
}

/// The door that let this device in at `host`, as last asked, or null: the
/// only one worth telling the account's other devices.
export const leadingTo = (host: string): string | null => {
  const w = ways.get(host);
  return w?.through ? w.door : null;
};

/// The door kept for `host`, or null.
export const doorOf = (host: string): string | null => ways.get(host)?.door ?? null;

/// The likeliest door of `host`'s that this device was given, tried or not:
/// asks nobody.
export const anyDoorOf = (host: string): string | null => {
  const w = ways.get(host);
  return w ? (w.door ?? w.offered ?? w.spares[0] ?? w.guest ?? null) : null;
};

/// Whether `host` itself turned `door` down, rather than not answering.
export const isRefused = (host: string, door: string): boolean => ways.get(host)?.refused.has(door) ?? false;

// -- Getting in ------------------------------------------------------------------

/// Asks whether `door` leads to `host`, which renews a browser's cookie there
/// too; null where the server can't be reached or is too busy to say.
async function enters(host: string, door: string): Promise<boolean | null> {
  const signal = AbortSignal.timeout(ENTER_MS);
  try {
    const { status } = await globalThis.fetch(`${originOf(host)}/${door}/enter`, { cache: "no-store", signal });
    return status === 204 ? true : status === 429 || status >= 500 ? null : false;
  } catch {
    // Too slow to say.
    if (signal.aborted) return null;
    // Any other answer of another server's can't be read from here.
    return host !== own && (await answers(host)) ? false : null;
  }
}

/// Whether a server is at `host` at all, whatever it says.
async function answers(host: string): Promise<boolean> {
  const signal = AbortSignal.timeout(ENTER_MS);
  try {
    await globalThis.fetch(`${originOf(host)}/`, { mode: "no-cors", credentials: "omit", cache: "no-store", signal });
    return true;
  } catch {
    return false;
  }
}

/// Whether a door of `host` is to be tried before anything is sent there.
export function asksFirst(host: string): boolean {
  const w = ways.get(host);
  if (!w || !(w.door || w.offered || w.guest || w.spares.length > 0)) return false;
  return w.through ? w.askedAt === 0 : Date.now() - w.askedAt > FRESH_MS;
}

/// The door that leads to `host` now, trying those known where that isn't
/// known; null to go without.
export async function enter(host: string): Promise<string | null> {
  if (host === own) await loaded;
  const w = ways.get(host);
  if (!w) return null;
  if (w.asking) return w.asking;
  if (!asksFirst(host)) return w.through ? w.door : null;
  w.asking = (async () => {
    let had = w.door;
    w.through = false;
    const tried = new Set<string>();
    // One given while another is tried has its turn before anyone is told.
    const next = () => (w.through ? [w.offered] : [w.offered, w.door, ...w.spares, w.guest]).find((door) => door && !tried.has(door));
    for (;;) {
      for (let door = next(); door; door = next()) {
        tried.add(door);
        const leads = await enters(host, door);
        // Not reached: kept to be tried again.
        if (leads === null) {
          if (w.offered && !tried.has(w.offered)) continue;
          break;
        }
        if (door === w.offered) w.offered = null;
        if (!leads) {
          w.refused.add(door);
          continue;
        }
        w.refused.delete(door);
        // The one before is kept for as long as it may still be of use.
        if (w.door && w.door !== door) w.spares = [w.door, ...w.spares.filter((s) => s !== w.door)].slice(0, SPARES);
        w.door = door;
        w.through = true;
        w.shutOut = false;
      }
      w.askedAt = Date.now();
      if (w.door === had) return w.through ? w.door : null;
      had = w.door;
      await keep(host);
      void look(host);
    }
  })().finally(() => (w.asking = null));
  return w.asking;
}

/// Takes `door`, which a link or `host` itself gave: used once it lets this
/// device in, so one that was made up or has ended takes no other's place.
/// Resolves once it is kept, not once it was tried.
export async function offer(host: string, door: string) {
  if (!isDoor(door)) return;
  if (host === own) await loaded;
  const w = wayTo(host);
  if (w.door === door) {
    if (!w.through) w.askedAt = 0;
    return;
  }
  w.offered = door;
  w.askedAt = w.lookedAt = 0;
  w.shutOut = false;
  // Kept at once where there is none to lose, so that a reload has it.
  if (!w.door && host === own) await kept("readwrite", (ways) => ways.put({ door, hidden: false } satisfies KeptWay, own));
}

/// Takes a door the account's list or a friend has for `host`: older than
/// this device's, perhaps, so tried only where that one no longer works.
/// `guest`: from somebody who may be anyone, so it takes no other's place.
export function spare(host: string, door: string, guest = false) {
  const w = wayTo(host);
  if (!isDoor(door) || host === own || w.door === door || w.spares.includes(door)) return;
  if (guest) {
    if (w.guest === door) return;
    w.guest = door;
  } else w.spares = [door, ...w.spares].slice(0, SPARES);
  if (!w.through) w.askedAt = 0;
}

/// The connection to `host` ended: its door is tried again before the next.
export function doubt(host: string) {
  const w = ways.get(host);
  if (w) w.askedAt = 0;
}

/// Finds out whether strangers get in at `host`, for the links made to it.
export async function look(host: string) {
  const w = ways.get(host);
  if (!w) return;
  let hidden: boolean;
  try {
    const { status } = await globalThis.fetch(`${originOf(host)}/.well-known/moose/server`, {
      credentials: "omit",
      cache: "no-store",
      signal: AbortSignal.timeout(ENTER_MS),
    });
    if (status !== 404 && status !== 200) return;
    hidden = status === 404;
  } catch {
    if (host === own || !(await answers(host))) return;
    hidden = true;
  }
  if (hidden === w.hidden) return;
  w.hidden = hidden;
  await keep(host);
}

/// Whether `host` has a wall this device stands before: asks a person's home
/// for a newer door then, and answers whether it still keeps them out.
async function keptOut(host: string): Promise<boolean> {
  const w = wayTo(host);
  if (w.looking) return w.looking;
  if (Date.now() - w.lookedAt < LOOK_AGAIN_MS) return w.shutOut;
  w.looking = (async () => {
    if (await enter(host)) return false;
    let out: boolean;
    try {
      const card = await globalThis.fetch(`${originOf(host)}/.well-known/moose/server`, {
        cache: "no-store",
        signal: AbortSignal.timeout(ENTER_MS),
      });
      out = card.status === 404;
    } catch {
      out = host !== own && (await answers(host));
    }
    if (out && host !== own) {
      const door = await home.ask(host).catch(() => null);
      if (door && door !== w.door) {
        await offer(host, door);
        if (await enter(host)) out = false;
      }
    }
    return out;
  })()
    .then((out) => {
      w.lookedAt = Date.now();
      if (out !== w.shutOut) {
        w.shutOut = out;
        home.changed(host);
      }
      return out;
    })
    .finally(() => (w.looking = null));
  return w.looking;
}

/// After a try to connect to `host` failed: `in` where a door was found that
/// lets this device in, so it can try again at once.
export async function afterFailing(host: string): Promise<"in" | "out" | "away"> {
  const had = ways.get(host)?.through ? doorOf(host) : null;
  if (await keptOut(host)) return "out";
  const w = wayTo(host);
  return w.through && w.door !== had ? "in" : "away";
}

/// Whether `host` was last found to keep this device out. Where nothing says
/// that it is a private server, it may only be starting: a server's own
/// proxy answers then too.
export function shutOut(host: string): boolean {
  const w = ways.get(host);
  return !!w?.shutOut && (host === own || w.hidden || !!(w.door || w.spares.length > 0));
}

// -- Requests --------------------------------------------------------------------

/// The slowest that what a request carries is taken to go (bytes a second):
/// the browser doesn't tell how much of it went.
const SLOWEST = 4_000;

const bytesOf = (body: RequestInit["body"]) =>
  typeof body === "string" ? body.length : body instanceof Blob ? body.size : body instanceof ArrayBuffer || ArrayBuffer.isView(body) ? body.byteLength : 0;

/// The global `fetch`, where a request without a limit of its own fails once
/// the server has said nothing for `QUIET_MS`, while its answer is read too.
/// Those are the large ones: they may take as long as they need while
/// anything of them arrives.
async function heard(url: string, init: RequestInit = {}): Promise<Response> {
  if (init.signal) return globalThis.fetch(url, init);
  const over = new AbortController();
  const within = async <T>(job: Promise<T>, ms: number): Promise<T> => {
    const timer = setTimeout(() => over.abort(new DOMException("The server went quiet.", "TimeoutError")), ms);
    return job.finally(() => clearTimeout(timer));
  };
  const response = await within(globalThis.fetch(url, { ...init, signal: over.signal }), QUIET_MS + (bytesOf(init.body) / SLOWEST) * 1000);
  const { status, statusText, headers } = response;
  // As in `bounded`: these have no body, whatever the browser gives.
  if (!response.body || [204, 205, 304].includes(status)) return response;
  const from = response.body.getReader();
  const body = new ReadableStream<Uint8Array<ArrayBuffer>>(
    {
      async pull(to) {
        const { done, value } = await within(from.read(), QUIET_MS);
        if (done) to.close();
        else to.enqueue(value);
      },
      cancel: (why) => from.cancel(why),
    },
    // Nothing is read, nor waited for, before somebody asks for it.
    { highWaterMark: 0 },
  );
  return new Response(body, { status, statusText, headers });
}

/// The address to ask `url` at, once it is known which door leads there.
export async function reach(url: string): Promise<string> {
  const { host } = new URL(url, location.origin);
  const door = await enter(host);
  return door ? behindDoor(url, door) : url;
}

/// The gateway's address at `host`, through the door that let this device in
/// last (`enter`).
export function socketAt(host: string): string {
  const w = ways.get(host);
  const plain = `${originOf(host)}/v1/gateway`;
  return (w?.through && w.door ? behindDoor(plain, w.door) : plain).replace(/^http/, "ws");
}

/// The most an answer may hold that isn't a file, which is read to its own
/// size: far more than any does.
const MOST_ANSWERED = 64 * 1024 * 1024;

/// `response`, which breaks off once it runs past `most`.
function bounded(response: Response, most: number): Response {
  // Chromium gives one that can't have a body an empty one, which no new
  // answer of that status takes.
  if (!response.body || [204, 205, 304].includes(response.status)) return response;
  let left = most;
  const counted = new TransformStream<Uint8Array<ArrayBuffer>, Uint8Array<ArrayBuffer>>({
    transform(chunk, on) {
      left -= chunk.byteLength;
      if (left < 0) on.error(new TypeError("the answer is too long"));
      else on.enqueue(chunk);
    },
  });
  const { status, statusText, headers } = response;
  return new Response(response.body.pipeThrough(counted), { status, statusText, headers });
}

/// The global `fetch`, for Moose's servers: through the door where one leads
/// in. What a private server's wall answered never counts as the server's:
/// the request goes again through a newer door, or fails with `ShutOut`.
export async function fetch(url: string, init?: RequestInit): Promise<Response> {
  const { host, pathname } = new URL(url, location.origin);
  const door = await enter(host);
  const send = async (by: string | null) => {
    const response = await heard(by ? behindDoor(url, by) : url, init);
    if (!response.ok) return bounded(response, MOST_REFUSED);
    // A file is read by the size its message says.
    return pathname.includes("/v1/media/") ? response : bounded(response, MOST_ANSWERED);
  };
  let response: Response | null = null;
  let failure: unknown = null;
  try {
    response = await send(door);
    // The server's own 404 says something.
    if (response.status !== 404 || (await response.clone().text()) !== "") return response;
  } catch (error) {
    failure = error;
    if (init?.signal?.aborted) throw error;
  }
  if (door) doubt(host);
  const out = await keptOut(host);
  const now = await enter(host);
  // Not where the server may have taken the request: only one that changes
  // nothing there is sent twice, or one that the wall is known to have met.
  const again = response !== null || /^(GET|HEAD)$/.test(init?.method ?? "GET") || (door !== null && ways.get(host)!.refused.has(door));
  if (now && now !== door && again) return send(now);
  if (out && shutOut(host)) throw new ShutOut(host);
  // Sent without the cookie that lets this browser in: not the server's word.
  if (response && init?.credentials === "omit" && !door) {
    await look(host);
    if (ways.get(host)?.hidden) throw new ShutOut(host);
  }
  if (response) return response;
  throw failure;
}

// -- Links -----------------------------------------------------------------------

/// `link`, one to a server, as another person or device has to open it: with
/// the server's door while it is private, else without.
export function linkFor(link: string): string {
  const { url, door } = splitDoor(link);
  const w = ways.get(new URL(url).host);
  return w?.hidden ? ((w.door ?? door) ? behindDoor(url, (w.door ?? door)!) : url) : url;
}

/// Whether `host` is private, looking where that isn't known yet.
export async function isHidden(host: string): Promise<boolean> {
  const w = wayTo(host);
  if (!w.hidden) await look(host);
  return w.hidden;
}
