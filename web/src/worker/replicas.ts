// Replicas on members' homes: asking this account's home to keep a
// conversation's copy, reading a copy while the hub can't be reached, and
// failing over to it.

import { P } from "../shared/permissions";
import { serverName } from "../shared/links";
import { end } from "../shared/saver";
import type { Session } from "../wasm/moose_wasm.js";
import { hubOf, readOnly, type Conn, type EngineEvent, type Space } from "./conn";
import { seekCopy } from "./copies";
import { hub as up } from "./hub";
import { allConns, connOf, conns, saved, spaceConn } from "./state";

/// Makes a connection's own community anew (`hostCommunity` of worker.ts).
type HostCommunity = (c: Conn, at: { host: string; space: string }, restored: Session | null, intent: string | null, moving: Session | null) => void;

/// How often this account's home is asked again to keep a conversation's
/// replica: asking again restarts one it dropped (its setting turned off
/// and on again, say).
const REPLICA_ASK_MS = 10 * 60 * 1000;

/// How long a conversation's server stays unreachable before its history
/// is read from the replica: a dropped connection is usually back sooner.
export const READ_REPLICA_AFTER_MS = 5_000;

/// When each conversation's replica was last asked for, by key.
const replicaAsked = new Map<string, number>();

/// Asks this account's home to keep a replica of conversation `s` while
/// it is hosted on another server and its log keeps copies on homes;
/// forgets the replica once the log turns them off.
export function askReplica(s: Space, again = false) {
  const kept = saved?.spaces[s.key];
  const view = s.screen.view;
  const root = view?.community?.root;
  const hub = hubOf(s);
  if (!saved || !kept || !root || !view.member || readOnly(s) || hub.host === saved.home) return;
  if (!view.community!.replicasOnHomes) {
    if (kept.replica) {
      delete kept.replica;
      void up.persist();
    }
    if (s.relayed) up.unrelay(connOf(s)!, s, false);
    return;
  }
  const home = spaceConn(saved.home);
  const asked = replicaAsked.get(s.key);
  if (!home?.signedIn || !home.session || (!again && asked !== undefined && Date.now() - asked < REPLICA_ASK_MS)) return;
  replicaAsked.set(s.key, Date.now());
  home.session.ask_replica(serverName(hub.host), hub.space, root, Date.now());
  up.after(home);
}

/// The home's answer to `askReplica`: the replica is kept once complete,
/// asked for again while it is copied, and forgotten if refused. Returns the
/// conversation to relay, once its copy is complete.
export function replicaAnswered(home: Conn, event: Extract<EngineEvent, { type: "replicaProgress" | "replicaRefused" }>): Space | undefined {
  if (!saved) return;
  const s = allConns()
    .flatMap((c) => [...c.spaces.values()])
    .find((x) => !readOnly(x) && serverName(hubOf(x).host) === event.from && hubOf(x).space === event.space);
  const kept = s && saved.spaces[s.key];
  if (!s || !kept) return;
  if (event.type === "replicaRefused" || event.stage === "hub") {
    if (kept.replica) {
      delete kept.replica;
      void up.persist();
    }
    if (s.relayed) up.unrelay(connOf(s)!, s, false);
  } else if (event.stage === "copying") {
    setTimeout(() => askReplica(s, true), 2_000);
  } else {
    if (kept.replica?.host !== home.host || kept.replica.space !== event.to) {
      kept.replica = { host: home.host, space: event.to };
      void up.persist();
      up.push();
    }
    return s;
  }
}

/// How long a conversation's server stays out of reach before the app
/// fails it over to the copy it reads, as that copy's server itself
/// waits.
const FAILOVER_AFTER_MS = 15 * 60 * 1000;

/// How often the app looks for a conversation due a failover: often, so a
/// device back from sleep looks within seconds.
const FAILOVER_LOOK_MS = 10_000;

/// How long after a failover was signed it is signed again, if it didn't
/// land (the home may not yet have waited as long).
const FAILOVER_AGAIN_MS = 5 * 60 * 1000;

/// When each conversation's failover was last signed, by key.
const failedOver = new Map<string, number>();

/// How often a device reading a copy leaves its member's report with the
/// copy's server again: each is kept there an hour.
const REPORT_AGAIN_MS = 5 * 60 * 1000;

/// When this device last left its member's report of each conversation's
/// hub out of reach, by key.
const reportsLeft = new Map<string, number>();

/// Fails each conversation or community read from a copy (its home's
/// replica, or one a server keeps for the hub's network) over to that copy
/// once its server has been out of reach for 15 minutes, so its members
/// can send again; from then on, leaves this member's report of it with
/// that copy's server every 5 minutes, for a failover signed elsewhere to
/// carry.
function failOver() {
  if (!saved) return;
  const now = Date.now();
  for (const c of allConns()) {
    if (!c.signedIn) continue;
    for (const s of [...c.spaces.values()]) {
      const since = s.reading && saved.unreachable?.[s.reading.host];
      if (!s.session || !readOnly(s) || s.moving || since === undefined || since === null) continue;
      if (now - since < FAILOVER_AFTER_MS) continue;
      // Left first, so a member failing over elsewhere meanwhile counts it.
      if (now - (reportsLeft.get(s.key) ?? 0) >= REPORT_AGAIN_MS && s.session.leave_report(since, now)) {
        reportsLeft.set(s.key, now);
        up.afterSpace(c, s);
      }
      // A community fails over only by a member who may manage its server.
      if (s.of !== null) {
        const community = conns.get(s.of)?.screen.view?.community;
        if (!community || (BigInt(community.permissions) & P.manageServer) === 0n) continue;
      }
      if (now - (failedOver.get(s.key) ?? 0) < FAILOVER_AGAIN_MS) continue;
      if (!s.session.fail_over(since, now)) continue;
      failedOver.set(s.key, now);
      up.afterSpace(c, s);
    }
  }
}

/// Begins the looks for a conversation due a failover.
export function startFailingOver() {
  setInterval(failOver, FAILOVER_LOOK_MS);
}

/// Once `c` has stayed unreachable a while, reads each conversation it
/// hosts from a copy of it, read-only (`readReplica`).
export function readReplicasLater(c: Conn, hostCommunity: HostCommunity) {
  setTimeout(() => {
    if (c.signedIn || c.closed) return;
    for (const s of [...c.spaces.values()]) readReplica(c, s);
    readCommunityFromCopy(c, hostCommunity);
  }, READ_REPLICA_AFTER_MS);
}

/// Reads `c`'s own community, which it hosts, from a copy a server its
/// log names keeps (`seekCopy`), while `c` can't be reached: its session
/// becomes `c.community`, on `c` as its hub, and `c` signs in only, so
/// that `backToHub` hands it back once `c` is reached.
function readCommunityFromCopy(c: Conn, hostCommunity: HostCommunity) {
  const engine = c.session;
  const community = c.screen.view?.community;
  if (!engine || c.community || !c.screen.view?.member || !community || !saved?.servers[c.host]) return;
  if (!community.replicaServers.some((d) => d !== serverName(c.host))) return;
  c.session = null;
  hostCommunity(c, { host: c.host, space: "0" }, null, null, engine);
  seekCopy(c.community!);
}

/// `c` is reached again while its community was read from a copy, or one
/// was looked for: its session goes back to `c`, signing in there as
/// before.
export function returnCommunity(c: Conn, s: Space, start: (c: Conn, engine: Session) => void) {
  if (c.community !== s || !s.session || c.closed) return;
  c.spaces.delete(s.key);
  c.community = null;
  const engine = s.session;
  s.session = null;
  end(c);
  start(c, engine);
}

/// Reads conversation `s`, whose hub `hub` can't be reached, from this
/// account's home's replica of it; where the home keeps none, or can't be
/// reached either, from the first server its log names to keep copies
/// that serves one.
function readReplica(hub: Conn, s: Space) {
  if (!s.session || s.reading || s.moving) return;
  const replica = saved?.spaces[s.key]?.replica;
  const onHomes = s.screen.view?.community?.replicasOnHomes !== false;
  if (replica && onHomes && saved?.unreachable?.[replica.host] === undefined) {
    readFrom(hub, s, replica);
  } else {
    seekCopy(s);
  }
}

/// Reads conversation `s` from the copy `copy` (a server's host, and the
/// copy's space there) in place of its hub `hub`, read-only.
export function readFrom(hub: Conn, s: Space, copy: { host: string; space: string }) {
  if (!s.session) return;
  try {
    s.session.read_at(serverName(copy.host), copy.space);
  } catch {
    return;
  }
  hub.spaces.delete(s.key);
  s.reading = { host: s.host, space: s.space };
  s.host = copy.host;
  s.space = copy.space;
  const at = up.connAt(s, copy.host);
  at.spaces.set(s.key, s);
  if (at.signedIn) {
    s.session.open_space(Date.now());
    up.afterSpace(at, s);
  }
  up.push();
}
