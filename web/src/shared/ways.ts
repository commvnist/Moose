// How the worker reaches its server, the one this page is from. A private
// server's Caddy lets in only who knows its door, a secret first part of its
// addresses' path (deploy/Caddyfile): this keeps the doors this device was
// told of, and finds out which of them leads in before anything is sent. Every
// request of the worker goes through `fetch` here, so none can forget the
// door; with none known, or none that works, it goes to the plain address, as
// to a server that isn't private.
//
// A door is never logged, and no error's text holds one.

import { mayOpen, mayStore, saysFull, tore } from "./disk";
import { behindDoor, isDoor, originOf, serverName, splitDoor } from "./links";
import { MOST_REFUSED, QUIET_MS } from "./refusal";
import { begun, turnOn } from "./turns";

/// What is kept of the server: its door, and whether it is private, so that
/// links to it need the door.
export interface KeptWay {
  door: string;
  hidden: boolean;
}

/// Where a server's own link goes, in the apps and on the website.
const OPEN_IT = import.meta.env?.VITE_MOOSE_PACKAGED === "1"
  ? 'Then paste it here, under "Add a server", or on the app\'s first page if you\'re signed out.'
  : "Then open it here.";

/// Said where the server keeps this device out.
export class ShutOut extends Error {
  /// `owner`: this account owns the community there, so that there may be
  /// nobody else to ask.
  constructor(owner = false) {
    const whom = owner ? 'On the server itself, "sudo moose private link" shows it. If someone else runs the server, ask them.' : "Or ask its owner.";
    super(
      `${serverName(location.host)} doesn't let this device in without the server's link. Another device you're signed in on shows it in Settings › Privacy and security, under "Open on another device". ${whom} ${OPEN_IT} Nothing on this device is lost.`,
    );
  }
}

/// Longest wait for a server's word on a door.
const ENTER_MS = 5_000;
/// How long doors that didn't let this device in aren't tried again, and a
/// server that kept it out isn't looked at again. One that did counts until
/// something speaks against it (`Way.doubt`).
const FRESH_MS = 10_000;
const LOOK_AGAIN_MS = 30_000;
/// The most spares kept, each of which may be tried in turn.
const SPARES = 8;

// -- What the door is kept in -------------------------------------------------------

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

// -- Getting in ------------------------------------------------------------------

/// The way to the server at `host`.
export class Way {
  /// The door that let this device in last, or null.
  door: string | null = null;
  /// One a link or the server itself gave, which takes `door`'s place once it
  /// lets this device in; and those that led in before, the newest first,
  /// tried where neither does.
  private offered: string | null = null;
  private spares: string[] = [];
  /// Those last turned away.
  private readonly refused = new Set<string>();
  /// Whether strangers don't get in there, as last found out.
  hidden = false;
  /// Whether `door` leads in, as last asked, and when that was.
  private through = false;
  private askedAt = 0;
  private asking: Promise<string | null> | null = null;
  /// Whether the server keeps this device out, as last found out.
  shutOut = false;
  private lookedAt = 0;
  private looking: Promise<boolean> | null = null;
  private readonly loaded: Promise<unknown>;
  /// Runs once what the page shows of it changed.
  changed: () => void = () => undefined;

  constructor(private readonly host: string) {
    this.loaded = kept<KeptWay | undefined>("readonly", (ways) => ways.get(host)).then((way) => {
      if (!way) return;
      if (typeof way.door === "string" && isDoor(way.door)) this.door ??= way.door;
      this.hidden ||= way.hidden === true;
    });
  }

  private async keep() {
    const { door, hidden, host } = this;
    if (door) await kept("readwrite", (ways) => ways.put({ door, hidden } satisfies KeptWay, host));
    this.changed();
  }

  /// Whether the server itself turned `door` down, rather than not answering.
  isRefused(door: string): boolean {
    return this.refused.has(door);
  }

  /// Asks whether `door` leads in, which renews a browser's cookie too; null
  /// where the server can't be reached or is too busy to say.
  private async enters(door: string): Promise<boolean | null> {
    try {
      const { status } = await globalThis.fetch(`${originOf(this.host)}/${door}/enter`, { cache: "no-store", signal: AbortSignal.timeout(ENTER_MS) });
      return status === 204 ? true : status === 429 || status >= 500 ? null : false;
    } catch {
      return null;
    }
  }

  /// Whether a door is to be tried before anything is sent.
  asksFirst(): boolean {
    if (!(this.door || this.offered || this.spares.length > 0)) return false;
    return this.through ? this.askedAt === 0 : Date.now() - this.askedAt > FRESH_MS;
  }

  /// The door that leads in now, trying those known where that isn't known;
  /// null to go without.
  async enter(): Promise<string | null> {
    await this.loaded;
    if (this.asking) return this.asking;
    if (!this.asksFirst()) return this.through ? this.door : null;
    this.asking = (async () => {
      let had = this.door;
      this.through = false;
      const tried = new Set<string>();
      // One given while another is tried has its turn before anyone is told.
      const next = () => (this.through ? [this.offered] : [this.offered, this.door, ...this.spares]).find((door) => door && !tried.has(door));
      for (;;) {
        for (let door = next(); door; door = next()) {
          tried.add(door);
          const leads = await this.enters(door);
          // Not reached: kept to be tried again.
          if (leads === null) {
            if (this.offered && !tried.has(this.offered)) continue;
            break;
          }
          if (door === this.offered) this.offered = null;
          if (!leads) {
            this.refused.add(door);
            continue;
          }
          this.refused.delete(door);
          // The one before is kept for as long as it may still be of use.
          if (this.door && this.door !== door) this.spares = [this.door, ...this.spares.filter((s) => s !== this.door)].slice(0, SPARES);
          this.door = door;
          this.through = true;
          this.shutOut = false;
        }
        this.askedAt = Date.now();
        if (this.door === had) return this.through ? this.door : null;
        had = this.door;
        await this.keep();
        void this.look();
      }
    })().finally(() => (this.asking = null));
    return this.asking;
  }

  /// Takes `door`, which a link or the server itself gave: used once it lets
  /// this device in, so one that was made up or has ended takes no other's
  /// place. Resolves once it is kept, not once it was tried.
  async offer(door: string) {
    if (!isDoor(door)) return;
    await this.loaded;
    if (this.door === door) {
      if (!this.through) this.askedAt = 0;
      return;
    }
    this.offered = door;
    this.askedAt = this.lookedAt = 0;
    this.shutOut = false;
    // Kept at once where there is none to lose, so that a reload has it.
    if (!this.door) await kept("readwrite", (ways) => ways.put({ door, hidden: false } satisfies KeptWay, this.host));
  }

  /// The connection ended: its door is tried again before the next.
  doubt() {
    this.askedAt = 0;
  }

  /// Finds out whether strangers get in, for the links made to the server.
  async look() {
    let hidden: boolean;
    try {
      const { status } = await globalThis.fetch(`${originOf(this.host)}/.well-known/moose/server`, {
        credentials: "omit",
        cache: "no-store",
        signal: AbortSignal.timeout(ENTER_MS),
      });
      if (status !== 404 && status !== 200) return;
      hidden = status === 404;
    } catch {
      return;
    }
    if (hidden === this.hidden) return;
    this.hidden = hidden;
    await this.keep();
  }

  /// Whether the server has a wall this device stands before.
  private async keptOut(): Promise<boolean> {
    if (this.looking) return this.looking;
    if (Date.now() - this.lookedAt < LOOK_AGAIN_MS) return this.shutOut;
    this.looking = (async () => {
      if (await this.enter()) return false;
      try {
        const card = await globalThis.fetch(`${originOf(this.host)}/.well-known/moose/server`, {
          cache: "no-store",
          signal: AbortSignal.timeout(ENTER_MS),
        });
        return card.status === 404;
      } catch {
        return false;
      }
    })()
      .then((out) => {
        this.lookedAt = Date.now();
        if (out !== this.shutOut) {
          this.shutOut = out;
          this.changed();
        }
        return out;
      })
      .finally(() => (this.looking = null));
    return this.looking;
  }

  /// After a try to connect failed: `in` where a door was found that lets this
  /// device in, so it can try again at once.
  async afterFailing(): Promise<"in" | "out" | "away"> {
    const had = this.through ? this.door : null;
    if (await this.keptOut()) return "out";
    return this.through && this.door !== had ? "in" : "away";
  }

  /// The address to ask `url` at, once it is known which door leads there.
  async reach(url: string): Promise<string> {
    const door = await this.enter();
    return door ? behindDoor(url, door) : url;
  }

  /// The gateway's address at `host`, this server's, through the door that let
  /// this device in last (`enter`).
  socketAt(host: string): string {
    const plain = `${originOf(host)}/v1/gateway`;
    return (this.through && this.door ? behindDoor(plain, this.door) : plain).replace(/^http/, "ws");
  }

  /// The global `fetch`, for the server: through the door where one leads in.
  /// What a private server's wall answered never counts as the server's: the
  /// request goes again through a newer door, or fails with `ShutOut`.
  async fetch(url: string, init?: RequestInit): Promise<Response> {
    const { pathname } = new URL(url, location.origin);
    const door = await this.enter();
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
    if (door) this.doubt();
    const out = await this.keptOut();
    const now = await this.enter();
    // Not where the server may have taken the request: only one that changes
    // nothing there is sent twice, or one that the wall is known to have met.
    const again = response !== null || /^(GET|HEAD)$/.test(init?.method ?? "GET") || (door !== null && this.refused.has(door));
    if (now && now !== door && again) return send(now);
    if (out) throw new ShutOut();
    // Sent without the cookie that lets this browser in: not the server's word.
    if (response && init?.credentials === "omit" && !door) {
      await this.look();
      if (this.hidden) throw new ShutOut();
    }
    if (response) return response;
    throw failure;
  }

  /// `link`, one to the server, as another person or device has to open it:
  /// with the server's door while it is private, else without.
  linkFor(link: string): string {
    const { url, door } = splitDoor(link);
    const by = this.door ?? door;
    return this.hidden && by ? behindDoor(url, by) : url;
  }

  /// Whether the server is private, looking where that isn't known yet.
  async isHidden(): Promise<boolean> {
    if (!this.hidden) await this.look();
    return this.hidden;
  }
}

/// The way to this page's own server, the one every account here is of.
export const way = new Way(location.host);

/// The global `fetch`, for that server (`Way.fetch`).
export const fetch = (url: string, init?: RequestInit): Promise<Response> => way.fetch(url, init);
