// The account as this device holds it, and its connections, with what looks
// things up in them: what the worker and its features all read. A `let` is set
// only through its setter. Nothing runs as this loads.

import { domainOf, hostNaming, parseHost, serverName } from "../shared/links";
import type { ChatMessage, FriendRequest } from "../shared/protocol";
import type { PendingMessage } from "../shared/protocol/files";
import { present } from "../shared/standing";
import type { Held, History, Place, Saved, Store } from "../shared/store";
import { anyDoorOf } from "../shared/ways";
import type { Session } from "../wasm/moose_wasm.js";
import { engineOf, hubOf, type Conn, type Keeper, type Space } from "./conn";
import { hub } from "./hub";

export let store: Store | null = null;
export function setStore(to: Store | null) {
  store = to;
}

/// The messages this device keeps; null while the app flag is off.
export let history: History | null = null;
export function setHistory(to: History | null) {
  history = to;
}

export let saved: Saved | null = null;
export function setSaved(to: Saved | null) {
  saved = to;
}

/// Communities' connections, by host.
export const conns = new Map<string, Conn>();

/// Connections signed in with the identity, for conversations hosted on a
/// server whose community this account takes part in under a member key:
/// that community's connection, in `conns`, signs in with the member key,
/// so the server never sees the two keys on one connection.
export const identityConns = new Map<string, Conn>();

/// Connections signed in with a community's member key at another server
/// than the community's own: its hub once it moved, or a server keeping a
/// copy, asked for it or read while the hub can't be reached. By
/// `memberConnKey`. Such a server sees the member key, never the identity.
export const memberConns = new Map<string, Conn>();

/// Conversations read from a copy a server keeps for the hub's network,
/// by key: that server's host and the copy's space there.
const readCopies = new Map<string, { host: string; space: string }>();

export function noteReadCopy(key: string, at: { host: string; space: string }) {
  readCopies.set(key, at);
}

export function forgetReadCopy(key: string) {
  readCopies.delete(key);
}

/// This account's identity key, base64url and hex.
export let me: { identity: string; hex: string } | null = null;
export function setMe(to: typeof me) {
  me = to;
}

/// Friend requests waiting in the inbox.
export let requests: FriendRequest[] = [];
export function setRequests(to: FriendRequest[]) {
  requests = to;
}

/// The server shown.
export let active = "";
export function setActive(to: typeof active) {
  active = to;
}

/// Home is shown, with this conversation open in it.
export let atHome = false;
export function setAtHome(to: typeof atHome) {
  atHome = to;
}
export let selected: string | null = null;
export function setSelected(to: typeof selected) {
  selected = to;
}

/// Shown messages already judged by their keeper's current automod rules.
export let judged = new WeakSet<ChatMessage>();
export function setJudged(to: typeof judged) {
  judged = to;
}

export function memberConnKey(community: string, host: string): string {
  return `${community} ${host}`;
}

/// The connection the conversations hosted on `host` use.
export function spaceConn(host: string): Conn | undefined {
  return identityConns.get(host) ?? conns.get(host);
}

/// Every connection: communities' and conversations'.
export function allConns(): Conn[] {
  return [...conns.values(), ...identityConns.values(), ...memberConns.values()];
}

/// Every conversation open here.
export function allSpaces(): Space[] {
  return allConns().flatMap((c) => [...c.spaces.values()]);
}

/// The community whose member key `s`, a community's session, is reached
/// under: its key; null for a conversation, or a community this account
/// takes part in with its identity.
export function keyedOf(s: Space): string | null {
  return s.of !== null && conns.get(s.of)?.member === true ? s.of : null;
}

/// The connection `s` is reached on now, if it is open.
export function connOf(s: Space): Conn | undefined {
  const keyed = keyedOf(s);
  if (keyed === null) return spaceConn(s.host);
  if (keyed === s.host) return conns.get(keyed);
  return memberConns.get(memberConnKey(keyed, s.host));
}

/// Whether `c` is the connection `s` uses at `c`'s server.
export function serves(c: Conn, s: Space): boolean {
  const keyed = keyedOf(s);
  if (keyed === null) return c.via === null && spaceConn(c.host) === c;
  return keyed === c.host ? conns.get(keyed) === c : c.via === keyed;
}

export function findSpace(key: string): Space | null {
  // A community hosted at another server is kept by its tab's key.
  if (!key.includes("/")) return conns.get(key)?.community ?? null;
  const replica = saved?.spaces[key]?.replica;
  const copy = readCopies.get(key);
  return (
    spaceConn(hostOf(key))?.spaces.get(key) ??
    (replica && spaceConn(replica.host)?.spaces.get(key)) ??
    (copy && spaceConn(copy.host)?.spaces.get(key)) ??
    null
  );
}

/// The host of conversation `key` now: the one its key names, or the one
/// its log moved it to.
export function hostOf(key: string): string {
  return saved?.spaces[key]?.at?.host ?? key.slice(0, key.lastIndexOf("/"));
}

/// The id conversation `key` has at its host.
export function spaceOf(key: string): string {
  return saved?.spaces[key]?.at?.space ?? key.slice(key.lastIndexOf("/") + 1);
}

/// The host this app reaches server `domain` at: one it already uses for
/// that server (a development server answers at a port), else the domain.
/// A community key naming a community hosted there is no such host.
export function hostFor(domain: string): string | null {
  return hostNaming([...conns.keys(), ...Object.keys(saved?.servers ?? {})], domain) ?? parseHost(domain);
}

/// A host of `domain`'s that this device deals with anyway: a server in its
/// list, or a private one whose door it has, of a friend or somebody it asked
/// to be one. Null for one that others named, which would learn this device's
/// network address from being asked anything.
export function knownHost(domain: string): string | null {
  const joined = hostNaming(conns.keys(), domain);
  if (joined) return joined;
  return anyDoorOf(domain) && (homeOfFriend(domain) || homeOfAsked(domain)) ? domain : null;
}

export function homeOfFriend(domain: string): boolean {
  return present(saved?.friends ?? []).some((f) => domainOf(f.address) === domain);
}

export function homeOfAsked(domain: string): boolean {
  return Object.values(saved?.asked ?? {}).some((a) => domainOf(a.address) === domain);
}

/// Whether this device times its round trips to `domain`'s server, which
/// shows that server its network address: this account's own home, a
/// friend's, or one this device deals with. A group's other members named
/// theirs themselves.
export function mayTime(domain: string): boolean {
  return domain === serverName(saved!.home) || homeOfFriend(domain) || knownHost(domain) !== null;
}

/// The community or conversation known by `where`, as the page names it.
export const placeKnown = (where: string) => (where.includes("/") ? findSpace(where) : conns.get(where));

/// The session `k`'s messages go through: a community's may be at another
/// server.
export function sessionIn(k: Keeper): Session | null {
  return "community" in k ? engineOf(k as Conn) : k.session;
}

/// Where `k`'s messages are kept: under its log's root, read from the
/// session where the shown view has none yet.
export function placeOf(where: string, k: Keeper, kept: History | Held | null = history): Place | null {
  const session = sessionIn(k);
  if (!kept || !session) return null;
  const root = k.screen.view?.community?.root ?? hub.viewOf(session).community?.root;
  return root ? { where, root } : null;
}

/// Whether what the session of `where` asks for now gets to its server.
export function reaches(where: string): boolean {
  const s = findSpace(where);
  const c = s ? connOf(s) : conns.get(where);
  return !!c?.signedIn && (!s || s.signedInOn === null || s.signedInOn === c.socket);
}

/// The session that sends for `where`, with what runs after a call on it.
export function sessionOf(where: string): {
  session: Session;
  conn: Conn;
  host: string;
  screen: { pending: PendingMessage[]; notice: string | null; failures: number };
  flush(): void;
} | null {
  if (where.includes("/")) {
    const s = findSpace(where);
    const c = s && connOf(s);
    if (!s?.session || !c) return null;
    return { session: s.session, conn: c, host: hubOf(s).host, screen: s.screen, flush: () => hub.afterSpace(c, s) };
  }
  const c = conns.get(where);
  const session = c && engineOf(c);
  if (!c || !session) return null;
  const conn = (c.community && connOf(c.community)) ?? c;
  return { session, conn, host: c.community?.host ?? c.host, screen: c.screen, flush: () => hub.flush(c) };
}

/// The changes that weren't made as the connection dropped, by the key each
/// is kept under with the drafts, sealed as they are, until it was read. The
/// key ends in the text, so that tabs told of one change keep it once.
export const lost = new Map<string, { text: string; at: number }>();
export const LOST = "\u0000lost ";

/// Those of the community or conversation `place`, the oldest first.
export const lostIn = (place: string) =>
  [...lost]
    .filter(([key]) => key.startsWith(place + LOST))
    .sort(([, a], [, b]) => a.at - b.at)
    .map(([, { text }]) => text);
