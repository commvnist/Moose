// Transport: each server's socket, its reconnect waits, the notices a frame
// brings, closing it at once when asked, and the private-server door's sign-in
// probe. It owns the set of connections closed for a new network, those closed as what rested on them couldn't be stored, and the
// end handlers of sockets. It reads state.ts and the features it needs, calls
// upwards through the hub, and never depends on the page.

import type { Connection, Push } from "../shared/protocol";
import type { Session } from "../wasm/moose_wasm.js";
import { ShutOut, fetch, way } from "../shared/ways";
import { originOf, serverName } from "../shared/links";
import { StaleKey, storageFailed } from "../shared/store";
import { awaitsMuch, sessionsOf, type Conn } from "./conn";
import { hub } from "./hub";

/// How long a server has to give its card, or to list its network.
const CARD_TIMEOUT_MS = 3_000;
/// How long a server may say nothing while a connection is made and signed in.
const SIGN_IN_MS = 45_000;
const OWN_NETWORK = /from your network/;
/// The longest a timer can wait: with more, the browser runs it at once,
/// again and again. What is due later is looked at again then.
export const LONGEST_WAIT_MS = 2 ** 31 - 1;

/// Another tab set this device's lock or changed the account's keys: this
/// one's are gone, so the page reloads rather than writing what the new key
/// can't open, or the account as it was.
export function stale() {
  postMessage({ type: "reload" } satisfies Push);
}

/// Whether `host` answers at all, if not a sign-in.
async function isThere(host: string): Promise<boolean> {
  try {
    const signal = AbortSignal.timeout(CARD_TIMEOUT_MS);
    return (await fetch(`${originOf(host)}/.well-known/moose/server`, { cache: "no-store", signal })).ok;
  } catch {
    return false;
  }
}

/// What the transport service asks of the worker around it: what the engines,
/// the waits and the state of the start and of storage that the worker alone
/// keeps make of a connection.
export interface TransportHost {
  /// The server went to another address, so that nothing connects here.
  keepsAway(c: Conn): boolean;
  /// `c` didn't get as far as being signed in.
  notLetIn(c: Conn): void;
  storageOffline(): boolean;
  apart(place: string, session: Session, act: (session: Session) => void): boolean;
  beginStatus(session: Session): void;
  afterKept(act: () => void): void;
  noticeMessage(c: Conn, frame: Uint8Array): void;
  connectionEnded(c: Conn, wasSignedIn: boolean): void;
  endWaits(c: Conn): void;
  fail(c: Conn, message: string, code?: string): void;
}

export class TransportService {
  /// What each connection does as it ends.
  private readonly endings = new WeakMap<WebSocket, () => void>();
  /// Those closed as the network changed while they were being made.
  private readonly closedAnew = new WeakSet<WebSocket>();
  /// The connections closed as what rested on them couldn't be stored.
  private readonly closedUnstored = new WeakSet<WebSocket>();
  /// Connections waiting for their server's word on its door.
  private readonly entering = new WeakSet<Conn>();

  constructor(private readonly host: TransportHost) {}

  /// Sets the connection state shown and tells the page.
  setConnection(c: Conn, connection: Connection) {
    c.screen.connection = connection;
    hub.push();
  }

  /// Closes `ws` and takes it as ended at once: the browser waits for the other
  /// side to agree, a minute and more where that is gone, and nothing would
  /// connect until then. Not within the caller's own step, which may still be
  /// at work on what the connection brought.
  hangUp(ws: WebSocket) {
    ws.close();
    queueMicrotask(() => this.endings.get(ws)?.());
  }

  /// Closes `ws` as the network changed while it was being made.
  hangUpAnew(ws: WebSocket) {
    this.closedAnew.add(ws);
    this.hangUp(ws);
  }

  /// Connects `c` again at once where a door was found that lets this device in.
  private async lookForDoor(c: Conn) {
    const found = await way.afterFailing();
    if (found === "out") hub.push();
    if (found !== "in" || c.socket || c.closed) return;
    if (c.retryTimer) clearTimeout(c.retryTimer);
    this.connect(c);
  }

  connect(c: Conn) {
    if (!c.session || c.closed) return;
    c.retryTimer = null;
    c.turnedAway = false;
    // Connected by `stored`.
    if (this.host.storageOffline()) return this.setConnection(c, "offline");
    if (this.host.keepsAway(c)) return this.setConnection(c, "offline");
    this.setConnection(c, "connecting");
    if (way.asksFirst()) {
      if (this.entering.has(c)) return;
      this.entering.add(c);
      void way.enter().finally(() => {
        this.entering.delete(c);
        if (!c.socket) this.connect(c);
      });
      return;
    }
    for (const session of sessionsOf(c)) this.host.apart(c.host, session, (session) => this.host.beginStatus(session));
    const ws = new WebSocket(way.socketAt(c.host));
    ws.binaryType = "arraybuffer";
    const take = (data: ArrayBuffer) => {
      if (!c.session || c.socket !== ws) return;
      const frame = new Uint8Array(data);
      this.host.noticeMessage(c, frame);
      // Each conversation's session takes only its own space's frames. One
      // that refuses a frame, or breaks on it, keeps it from no other.
      let bad = false;
      for (const session of sessionsOf(c)) {
        try {
          session.receive(frame, Date.now());
        } catch (error) {
          console.warn(`moose: closing the connection to ${c.host} after a bad frame:`, error);
          bad = true;
        }
      }
      // Also after a bad one: what another session took of it is in its state,
      // and a save due now would count it as handled.
      hub.after(c);
      if (bad) this.hangUp(ws);
    };
    // One that says nothing before this device is signed in is closed: the
    // browser may never notice that it is dead, and nothing is asked of it yet.
    const quiet = () => {
      if (c.socket === ws && !c.signedIn) this.hangUp(ws);
    };
    let signingIn = setTimeout(quiet, SIGN_IN_MS);
    ws.onmessage = (event) => {
      // One that ended may still bring something.
      if (c.socket !== ws) return;
      c.heard += 1;
      c.heardAt = Date.now();
      if (c.signedIn) {
        for (const goOn of c.waiting.splice(0)) goOn();
        // It works, unless something large is still to come over it.
        if (c.gaveUpAfter > 0 && !awaitsMuch(c)) c.gaveUpAfter = 0;
      }
      clearTimeout(signingIn);
      if (!c.signedIn) signingIn = setTimeout(quiet, SIGN_IN_MS);
      this.host.afterKept(() => take(event.data as ArrayBuffer));
    };
    const ended = (closed: Pick<CloseEvent, "code" | "reason">) => {
      clearTimeout(signingIn);
      if (c.socket !== ws) return;
      const wasSignedIn = c.signedIn;
      this.host.connectionEnded(c, wasSignedIn);
      c.socket = null;
      c.signedIn = false;
      this.host.endWaits(c);
      if (c.session) this.host.apart(c.host, c.session, (session) => session.disconnected());
      this.spacesOffline(c);
      if (c.joining && !c.reached) {
        // Closed to make room for others signing in, from anywhere: the
        // server is busy, not this network.
        const busy = closed.code === 1013 && !OWN_NETWORK.test(closed.reason);
        void this.keepJoining(c, c.joining, busy, this.closedAnew.has(ws) || this.closedUnstored.has(ws));
        return;
      }
      if (this.closedUnstored.has(ws)) {
        this.setConnection(c, "offline");
        if (!c.closed) this.connect(c);
        return;
      }
      c.failedAt = Date.now();
      this.setConnection(c, "offline");
      if (c.closed) return;
      // Back off, with jitter, so a restarted server isn't met by every
      // client at once; at least as long as a server that turned this
      // sign-in away asked (close 1013, its reason starting with the whole
      // seconds to wait), up to an hour.
      const asked = closed.code === 1013 ? Number.parseInt(closed.reason, 10) : NaN;
      const floor = Number.isFinite(asked) ? Math.min(Math.max(asked, 0), 3600) * 1000 : 0;
      let wait = Math.max(c.backoff * (0.5 + Math.random()), floor * (1 + Math.random() / 2));
      c.backoff = Math.min(c.backoff * 2, 30_000);
      c.awayUntil = floor > 0 ? Date.now() + wait : 0;
      c.retryTimer = setTimeout(() => this.connect(c), wait);
      if (wasSignedIn) return;
      void this.lookForDoor(c);
      this.host.notLetIn(c);
    };
    ws.onclose = (closed) => this.host.afterKept(() => ended(closed));
    this.endings.set(ws, () => this.host.afterKept(() => ended({ code: 1006, reason: "" })));
    c.socket = ws;
  }

  /// Goes on with `joining` at `c`, whose connection ended before it was
  /// signed in. A server that has no place free for now is tried again, at
  /// uneven, growing waits: as many join behind one address as open a link
  /// together, and it takes a few at a time. One that isn't there is not.
  /// `busy`: it closed the connection for those signing in from everywhere,
  /// not for this network's. `anew`: the app closed it itself, so nobody else is
  /// in the way.
  async keepJoining(c: Conn, joining: NonNullable<Conn["joining"]>, busy: boolean, anew: boolean) {
    // Where too many are signing in at once it refuses the connection, which
    // looks here as if it were away: its card tells the two apart.
    const there = c.turnedAway || busy || (await isThere(c.host));
    if (c.joining !== joining || c.socket || c.closed) return;
    const late = Date.now() >= joining.until;
    // Nothing is kept of a join that didn't start.
    if (!there || (late && anew)) {
      return this.host.fail(
        c,
        way.shutOut ? new ShutOut().message : `${serverName(c.host)} can't be reached right now. Try again later.`,
        "JOIN_WAITED",
      );
    }
    if (late)
      return this.host.fail(
        c,
        busy
          ? `${serverName(c.host)} is busy at the moment. Try again in a few minutes.`
          : "Too many people are joining from your network at the moment. Try again in a few minutes.",
        "JOIN_WAITED",
      );
    if (!anew) c.screen.joinWaits = busy ? `${serverName(c.host)} is busy. Trying again…` : "Many people are joining from your network. Trying again…";
    c.retryTimer = setTimeout(() => this.connect(c), c.backoff * (0.5 + Math.random()));
    c.backoff = Math.min(c.backoff * 1.5, 10_000);
    hub.push();
  }

  /// Sending without a saved state could lock this device out of a channel
  /// after a reload; reconnecting retries from a clean state.
  unsaved(ws: WebSocket | null, error: unknown) {
    if (error instanceof StaleKey) stale();
    else if (storageFailed(error)) {
      // `stored` connects again: the server is there, so nothing says it isn't.
      if (ws) this.closedUnstored.add(ws);
    } else console.error("moose: couldn't save; reconnecting instead of sending:", error);
    if (ws) this.hangUp(ws);
  }

  schedule(c: Conn) {
    if (c.wakeTimer) clearTimeout(c.wakeTimer);
    c.wakeTimer = null;
    const at = c.session?.next_wakeup();
    if (at === undefined || at === null || c.closed) return;
    c.wakeTimer = setTimeout(
      () => {
        if (c.session) this.host.apart(c.host, c.session, (session) => session.tick(Date.now()));
        hub.after(c);
      },
      Math.min(Math.max(0, at - Date.now()), LONGEST_WAIT_MS),
    );
  }

  /// Tells the conversations' engines on `c` that the connection ended.
  spacesOffline(c: Conn) {
    for (const s of c.spaces.values()) if (s.session) this.host.apart(s.key, s.session, (session) => session.disconnected());
  }
}
