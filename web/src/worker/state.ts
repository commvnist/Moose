// The account as this device holds it, and its connections, with what looks
// things up in them: what the worker and its features all read. A `let` is set
// only through its setter. Nothing runs as this loads.

import { domainOf, hostNaming, parseHost } from "../shared/links";
import type { ChatMessage, FriendRequest } from "../shared/protocol";
import type { PendingMessage } from "../shared/protocol/files";
import { present } from "../shared/standing";
import type { Held, History, Place, Saved, Store } from "../shared/store";
import { anyDoorOf } from "../shared/ways";
import type { Session } from "../wasm/moose_wasm.js";
import { type Conn, type Keeper, type Space } from "./conn";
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

/// The connection the conversations hosted on `host` use.
export function spaceConn(host: string): Conn | undefined {
  return identityConns.get(host) ?? conns.get(host);
}

/// Every connection: communities' and conversations'.
export function allConns(): Conn[] {
  return [...conns.values(), ...identityConns.values()];
}

/// Every conversation open here.
export function allSpaces(): Space[] {
  return allConns().flatMap((c) => [...c.spaces.values()]);
}

/// The connection `s` is reached on now, if it is open.
export function connOf(s: Space): Conn | undefined {
  return spaceConn(s.host);
}

export function findSpace(key: string): Space | null {
  return (key.includes("/") && spaceConn(hostOf(key))?.spaces.get(key)) || null;
}

/// The host of conversation `key`.
export function hostOf(key: string): string {
  return key.slice(0, key.lastIndexOf("/"));
}

/// The id conversation `key` has at its host.
export function spaceOf(key: string): string {
  return key.slice(key.lastIndexOf("/") + 1);
}

/// The host this app reaches server `domain` at: one it already uses for
/// that server (a development server answers at a port), else the domain.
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

/// The community or conversation known by `where`, as the page names it.
export const placeKnown = (where: string) => (where.includes("/") ? findSpace(where) : conns.get(where));

/// Where `k`'s messages are kept: under its log's root, read from the
/// session where the shown view has none yet.
export function placeOf(where: string, k: Keeper, kept: History | Held | null = history): Place | null {
  const { session } = k;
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
    return { session: s.session, conn: c, host: s.host, screen: s.screen, flush: () => hub.afterSpace(c, s) };
  }
  const c = conns.get(where);
  if (!c?.session) return null;
  return { session: c.session, conn: c, host: c.host, screen: c.screen, flush: () => hub.after(c) };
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
