// Copies kept for the hub's network: looking for one while a conversation's
// hub can't be reached, and returning to the hub.

import { serverName } from "../shared/links";
import { onItsOwn, readOnly, type Conn, type EngineEvent, type Space } from "./conn";
import { hub as up } from "./hub";
import { allConns, connOf, conns, findSpace, forgetReadCopy, hostFor, keyedOf, noteReadCopy, saved, serves } from "./state";

/// Conversations whose copy is being looked for on the servers their log
/// names to keep copies, by key: the server asked now, and those left.
const seeking = new Map<string, { at: string; left: string[] }>();
/// Connections opened only to look for or read such copies, by host.
const copyConns = new Set<string>();

/// The connection to `host` is opened only for a copy, and closes once unused.
export function openedForCopy(host: string) {
  copyConns.add(host);
}

/// Looks for a copy of conversation `s` on the servers its log names to
/// keep copies, in the log's order (past the hub, and the home where it
/// can't be reached): asks each in turn, by a connection that only signs
/// in, to keep one (`KeepReplica`), which a server keeping one for the
/// network answers with where it is.
export function seekCopy(s: Space) {
  if (!saved || seeking.has(s.key)) return;
  const hub = serverName(s.host);
  const left = (s.screen.view?.community?.replicaServers ?? [])
    .filter((d) => d !== hub)
    .map(hostFor)
    .filter((h): h is string => h !== null && !(h === saved!.home && saved!.unreachable?.[h] !== undefined));
  nextCopy(s.key, left);
}

/// Asks the next of `left` for conversation `key`'s copy; stops looking
/// once none is left.
function nextCopy(key: string, left: string[]) {
  const [at, ...rest] = left;
  if (at === undefined) {
    seeking.delete(key);
    return;
  }
  seeking.set(key, { at, left: rest });
  const s = findSpace(key);
  // A community known by a member key asks with that key.
  if (s && keyedOf(s) !== null) {
    const c = up.connAt(s, at);
    if (c.signedIn) askForCopies(c);
    return;
  }
  if (!conns.has(at)) copyConns.add(at);
  const c = up.connFor(at);
  if (c.signedIn) askForCopies(c);
}

/// `c`'s connection closed before it signed in: each conversation whose
/// copy was looked for there, while its hub still can't be reached, is
/// looked for on the next server instead. Once none is left the search
/// ends, and the hub's next failed reconnect starts it again from the
/// first (`readReplicasLater`). `c` closes if it was opened only for that.
export function copyUnreached(c: Conn) {
  for (const [key, sought] of [...seeking]) {
    if (sought.at !== c.host) continue;
    const s = findSpace(key);
    if (s && !serves(c, s)) continue;
    const hub = s && connOf(s);
    if (s && hub && !hub.signedIn && !s.reading) {
      nextCopy(key, sought.left);
    } else {
      seeking.delete(key);
    }
  }
  closeIfIdle(c);
}

/// Asks `c`, signed in, for the copy of each conversation looked for
/// there.
export function askForCopies(c: Conn) {
  for (const [key, sought] of seeking) {
    const s = sought.at === c.host ? findSpace(key) : null;
    const root = s?.screen.view?.community?.root;
    if (!s || !root || !c.session || s.reading || !serves(c, s)) continue;
    c.session.ask_replica(serverName(s.host), s.space, root, Date.now());
  }
  // Sent once the events being shown, the sign-in among them, are done.
  queueMicrotask(() => up.after(c));
}

/// Closes `c` once nothing uses it, if it was opened only to look for,
/// read or move to a copy.
export function closeIfIdle(c: Conn) {
  if (neededFor(c)) return;
  if (c.via === null) {
    if (!copyConns.has(c.host) || c.host === saved?.home || saved?.servers[c.host]) return;
    copyConns.delete(c.host);
  }
  up.close(c);
}

/// Whether `c` carries something, or something waits on it, besides the
/// community of `c`'s own: a conversation on it, a move there, a copy
/// looked for there, or a conversation read from a copy until `c`, its
/// hub, is reached again. Asked before `c` closes as unused.
export function neededFor(c: Conn): boolean {
  return (
    c.spaces.size > 0 ||
    c.movesHere > 0 ||
    [...seeking].some(([key, x]) => x.at === c.host && (c.via === null || key === c.via)) ||
    allConns().some((at) => [...at.spaces.values()].some((s) => readOnly(s) && s.reading!.host === c.host && serves(c, s)))
  );
}

/// A server asked for a copy answered: the conversation is read there
/// when it keeps a complete one, and the next server is asked otherwise.
/// False when the answer is to no question of this kind.
export function copyAnswered(c: Conn, event: Extract<EngineEvent, { type: "replicaProgress" | "replicaRefused" }>): boolean {
  const entry = [...seeking].find(([key]) => {
    const s = findSpace(key);
    return (
      s &&
      !s.reading &&
      seeking.get(key)!.at === c.host &&
      serves(c, s) &&
      serverName(s.host) === event.from &&
      s.space === event.space
    );
  });
  if (!entry) return false;
  const [key, sought] = entry;
  const s = findSpace(key)!;
  const hub = connOf(s);
  if (event.type === "replicaProgress" && event.stage === "ready" && hub && !hub.signedIn) {
    seeking.delete(key);
    noteReadCopy(key, { host: c.host, space: event.to });
    up.readFrom(hub, s, { host: c.host, space: event.to });
  } else if (hub && !hub.signedIn) {
    nextCopy(key, sought.left);
  } else {
    seeking.delete(key);
  }
  closeIfIdle(c);
  return true;
}

/// `hub` signed in again: the conversations read from replicas meanwhile
/// return to it, as does its own community if no copy was found yet.
export function backToHub(hub: Conn) {
  const own = hub.community;
  if (own && onItsOwn(hub, own)) {
    seeking.delete(own.key);
    queueMicrotask(() => up.returnCommunity(hub, own));
  }
  for (const c of allConns()) {
    for (const s of [...c.spaces.values()]) {
      if (s.reading?.host !== hub.host || s.relayed || !serves(hub, s) || !s.session?.back_to_hub()) continue;
      c.spaces.delete(s.key);
      forgetReadCopy(s.key);
      s.host = s.reading.host;
      s.space = s.reading.space;
      s.reading = null;
      hub.spaces.set(s.key, s);
      if (s.of === hub.host && s.space === "0") {
        // Its own community, signed in on `hub`'s connection itself, once
        // the sign-in being shown is done.
        queueMicrotask(() => up.returnCommunity(hub, s));
        continue;
      }
      s.session.open_space(Date.now());
      up.afterSpace(hub, s);
    }
    if (c !== hub) closeIfIdle(c);
  }
  up.push();
}
