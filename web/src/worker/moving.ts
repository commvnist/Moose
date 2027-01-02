// The account's server goes on at another address. Before that, this device
// puts the keys it holds into the vault, as at the new address, another place to
// a browser, everybody signs in anew. Afterwards the closed server says where
// it went, and this device believes that only where the owner said so with their
// password or recovery key, and only once whoever answers there shows that it is
// the same server (moose_log::community::address). Until then nothing here
// changes; from then on it never connects to the old address again, so a server
// put back there from a backup wins nobody.

import type { Screen } from "../shared/protocol";
import { unb64 } from "../shared/bytes";
import { carriedWith, placeFrom, type Carried } from "../shared/carried";
import { behindDoor, originOf, serverName } from "../shared/links";
import type { Saved } from "../shared/store";
import { is_there, says_it_moved } from "../wasm/moose_wasm.js";
import type { Conn } from "./conn";
import { hub } from "./hub";
import { allSpaces, saved, spaceOf } from "./state";

/// How long a server closed or not there isn't asked again.
const AGAIN_MS = 60_000;
const ANSWER_MS = 10_000;
/// The keys go into the vault so long after the owner named the address, and
/// again, where there are newer ones, so long after the last time.
const CARRY_SOON_MS = 5_000;
const CARRY_AGAIN_MS = 10 * 60_000;

type Shown = Screen["moved"];

/// How requests go out: through this device's door, or by the browser alone.
export interface Roads {
  through(url: string, how: RequestInit): Promise<Response>;
  plain(url: string, how: RequestInit): Promise<Response>;
  door(): string | null;
}
let roads: Roads;
/// Said once as the worker starts.
export function setRoads(to: Roads) {
  roads = to;
}

/// What a closed server's word came to, until a connection says otherwise.
let found: Shown = null;
let askedAt = -Infinity;

const isHere = (address: string) => address === location.host || address === serverName(location.host);

const behindDoorHere = (url: string): string => {
  const door = roads.door();
  return door ? behindDoor(url, door) : url;
};

/// The address of a page of the server at `address`, through the door this
/// device knows, where it knows one.
export const pageAt = (address: string): string => behindDoorHere(`${originOf(address)}/`);

/// What the page is to say of a move that was made.
export function movedTo(signedIn: boolean): Shown {
  const moved = saved?.moved;
  return moved ? { address: moved.address, there: true, page: pageAt(moved.address) } : signedIn ? null : found;
}

/// What `url` answers; null for nothing, or no good answer, as the page that a
/// network puts before everything until somebody signs in to it.
async function answerOf(url: string, ask: Roads["plain"], body?: Uint8Array<ArrayBuffer>): Promise<Uint8Array | null> {
  try {
    const answer = await ask(url, { method: body ? "POST" : "GET", body, cache: "no-store", credentials: "omit", referrerPolicy: "no-referrer", signal: AbortSignal.timeout(ANSWER_MS) });
    return answer.ok && answer.headers.get("content-type") === "application/x-protobuf" ? new Uint8Array(await answer.arrayBuffer()) : null;
  } catch {
    return null;
  }
}

/// Asks the server at `address`, which may be hidden behind the door this
/// device knows or not.
async function answerAt(address: string, path: string, body?: Uint8Array<ArrayBuffer>): Promise<Uint8Array | null> {
  const plain = `${originOf(address)}${path}`;
  const hidden = behindDoorHere(plain);
  return (hidden !== plain && (await answerOf(hidden, roads.plain, body))) || answerOf(plain, roads.plain, body);
}

/// Where the closed server went, by an answer of its own that the owner
/// signed, and whether the same server answers there.
async function judged(c: Conn, said: Uint8Array): Promise<(NonNullable<Saved["moved"]> & { there: boolean }) | null> {
  const text = c.session?.moved_to(said);
  if (!text) return null;
  const { address, sequence, asks } = JSON.parse(text) as { address: string; sequence: number; asks: string[] };
  for (const ask of asks) {
    const asked = Uint8Array.from(unb64(ask));
    const answer = await answerAt(address, "/v1/holds", asked);
    if (!answer || !is_there(said, asked, answer)) return { address, sequence, there: false };
  }
  return { address, sequence, there: true };
}

/// Looks whether the server that doesn't let this device in was closed, as it
/// went elsewhere.
export async function lookWhere(c: Conn) {
  if (saved?.moved || performance.now() - askedAt < AGAIN_MS) return;
  askedAt = performance.now();
  const said = await answerOf("/v1/moved", roads.through);
  const before = JSON.stringify(found);
  const there = said && (await judged(c, said));
  if (!saved || c.closed) return;
  found = !said ? null : !there || isHere(there.address) ? "unclear" : { address: there.address, there: there.there, page: pageAt(there.address) };
  if (there?.there && !isHere(there.address)) {
    saved.moved = { address: there.address, sequence: there.sequence };
    if (c.retryTimer) clearTimeout(c.retryTimer);
    c.retryTimer = null;
    await hub.persist();
  }
  if (saved?.moved || JSON.stringify(found) !== before) hub.push();
}

/// Whether this device keeps away from the address of this page. Where the
/// server went on from the new one since, and its owner said so, it goes after
/// it, or comes back: `back` is called then.
export function keepsAway(c: Conn, back: () => void): boolean {
  const moved = saved?.moved;
  if (!moved) return false;
  if (performance.now() - askedAt < AGAIN_MS) return true;
  askedAt = performance.now();
  void (async () => {
    const said = await answerAt(moved.address, "/v1/moved");
    const there = said && (await judged(c, said));
    if (!there || !there.there || there.sequence <= moved.sequence || saved?.moved !== moved) return;
    if (isHere(there.address)) delete saved.moved;
    else saved.moved = { address: there.address, sequence: there.sequence };
    found = null;
    await hub.persist();
    hub.push();
    if (!saved?.moved) back();
  })();
  return true;
}

/// Where a closed server says that it went, for somebody who has no account
/// here to hold that against.
export async function closedServerSays(): Promise<string | null> {
  const said = await answerOf("/v1/moved", roads.through);
  return (said && says_it_moved(said)) ?? null;
}

// -- Before the move ------------------------------------------------------------

/// Saves the vault's `carried`, as `make` makes it of what is there.
type Carries = (make: (held: Record<string, unknown> | null) => Record<string, unknown> | null) => Promise<unknown>;

let carrying: ReturnType<typeof setTimeout> | null = null;

/// Has this device's keys in the vault while the owner says that the server
/// moves. Called after everything that `c` brought.
export function tendMove(c: Conn, save: Carries) {
  const address = c.screen.view?.community?.newAddress;
  if (carrying || !address || isHere(address) || !c.signedIn || !saved?.vaultKey || !saved.token) return;
  const carry = async () => {
    const places: Carried["places"] = {};
    const add = (space: string, k: Pick<Conn, "session" | "screen"> | ReturnType<typeof allSpaces>[number]) => {
      const root = k.screen.view?.community?.root;
      if (k.session && root) places[space] = placeFrom(root, k.session.epoch_keys(), k.session.names_keys());
    };
    add("", c);
    for (const s of allSpaces()) add(spaceOf(s.key), s);
    await save((held) => carriedWith(held as Partial<Carried> | null, places) as Record<string, unknown> | null);
  };
  carrying = setTimeout(() => {
    void carry()
      .catch((error: unknown) => console.warn("moose: the keys for the new address weren't saved yet:", error))
      .finally(() => (carrying = setTimeout(() => (carrying = null), CARRY_AGAIN_MS)));
  }, CARRY_SOON_MS);
}
