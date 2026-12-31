// Placing conversations by their members' round trips.
//
// The app moves a conversation to the server nearest its members by itself: it
// shares this device's round trips with the conversation's members, and the
// device whose turn it is moves the conversation once placement (moose-core
// `placement`) names a server.

import { domainOf, originOf, serverName } from "../shared/links";
import { fetch } from "../shared/ways";
import { load_card, server_card } from "../wasm/moose_wasm.js";
import { hubOf, readOnly, type Conn, type Space } from "./conn";
import { hub as up } from "./hub";
import { CALL_SERVER_TIMEOUT_MS, timeServer } from "./probe";
import { allConns, conns, homeOfFriend, hostFor, knownHost, saved } from "./state";

/// How often the app looks whether a conversation is due a measurement or
/// a move: often, so a device back from sleep measures within seconds.
/// Each look that isn't due costs no request.
export const PLACEMENT_TICK_MS = 10_000;
/// Only a conversation with a message in the last week is measured.
const ACTIVE_FOR_MS = 7 * 24 * 3600 * 1000;
/// How long a server's load card is used before it is read again: as long
/// as the server says it may be cached.
const LOAD_KEPT_MS = 60_000;

type Load = { domain: string; at: number; cpuSparePct: number };
/// Load cards read, by server name, with when they were read.
const loads = new Map<string, { readAt: number; load: Load | null }>();
/// A round of placement is under way.
let placing = false;

/// Whether this device times its round trips to `domain`'s server, which
/// shows that server its network address: this account's own home, a
/// friend's, or one this device deals with. A group's other members named
/// theirs themselves.
export function mayTime(domain: string): boolean {
  return domain === serverName(saved!.home) || homeOfFriend(domain) || knownHost(domain) !== null;
}

/// The servers conversation `s` may move to by placement: its members'
/// homes that `mayTime` allows, and each server whose own community, still
/// hosted there, every member belongs to, as this device's copy of its log
/// says; but the one it is on. A server of the second kind takes it only if its card says
/// it hosts for its community's members.
export function placementCandidates(s: Space): string[] {
  const members = s.screen.view?.community?.members ?? [];
  const here = serverName(hubOf(s).host);
  const homes = members.map((m) => domainOf(m.address)).filter((d): d is string => d !== null);
  const shared = [...conns.values()]
    .filter((c) => {
      // A community key names a community hosted there, not the server's
      // own; a server's own community that moved away admits nobody.
      if (c.host.includes("!") || saved?.servers[c.host]?.at) return false;
      const community = c.screen.view?.community;
      return community && members.every((m) => community.members.some((n) => n.id === m.id));
    })
    .map((c) => serverName(c.host));
  return [...new Set([...homes.filter(mayTime), ...shared])].filter((d) => d !== here).sort();
}

/// Whether `domain` is the home of a member of conversation `s`.
function isMemberHome(s: Space, domain: string): boolean {
  return (s.screen.view?.community?.members ?? []).some((m) => domainOf(m.address) === domain);
}

/// `domain`'s load card, checked against its server card, if it takes the
/// conversation (`home`: it is a member's home; else its card must say it
/// hosts for its community's members); null when it can't be read or
/// doesn't. Read at most once a minute.
async function loadOf(domain: string, home: boolean): Promise<Load | null> {
  const kept = loads.get(domain);
  if (kept && Math.abs(Date.now() - kept.readAt) < LOAD_KEPT_MS) return kept.load;
  let load: Load | null = null;
  const host = hostFor(domain);
  if (host) {
    try {
      const signal = AbortSignal.timeout(CALL_SERVER_TIMEOUT_MS);
      const [card, loadCard] = await Promise.all([
        fetch(`${originOf(host)}/.well-known/moose/server`, { signal }),
        fetch(`${originOf(host)}/.well-known/moose/load`, { signal, cache: "no-store" }),
      ]);
      if (card.ok && loadCard.ok) {
        const serverCard = new Uint8Array(await card.arrayBuffer());
        const read = JSON.parse(server_card(serverCard)) as { domain: string; members: boolean };
        if (read.domain === domain && (home || read.members)) {
          load = JSON.parse(load_card(new Uint8Array(await loadCard.arrayBuffer()), serverCard)) as Load;
        }
      }
    } catch (e) {
      console.warn(`moose: couldn't read ${domain}'s load card:`, e);
    }
  }
  loads.set(domain, { readAt: Date.now(), load });
  return load;
}

/// One round of placement over every conversation this device has open:
/// each servers' round trips are timed once a round.
async function placeConversations() {
  if (placing || !saved) return;
  placing = true;
  const timed = new Map<string, ReturnType<typeof timeServer>>();
  const time = (domain: string) => {
    let t = timed.get(domain);
    if (!t) {
      const host = hostFor(domain);
      t = host ? timeServer(originOf(host), domain) : Promise.resolve(null);
      timed.set(domain, t);
    }
    return t;
  };
  try {
    for (const c of allConns()) {
      for (const s of [...c.spaces.values()]) await placeConversation(c, s, time);
    }
  } catch (e) {
    console.error("moose: placing conversations failed:", e);
  } finally {
    placing = false;
  }
}

/// Shares this device's round trips with conversation `s`'s members when
/// due, and moves it when placement names a server and it is this
/// device's turn.
export async function placeConversation(c: Conn, s: Space, time: (domain: string) => ReturnType<typeof timeServer>) {
  if (!s.session || !c.signedIn || s.moving || readOnly(s) || !s.screen.view?.community) return;
  const now = Date.now();
  const active = Object.values(s.screen.messages).some((list) => list.some((m) => now - m.serverTime * 1000 < ACTIVE_FOR_MS));
  if (!active) return;
  const hub = serverName(hubOf(s).host);
  const candidates = placementCandidates(s);
  if (s.session.measure_due(now)) {
    const servers = [hub, ...candidates];
    const results = await Promise.all(servers.map(time));
    const roundTrips: [string, number][] = [];
    servers.forEach((domain, i) => {
      const r = results[i];
      if (!r || (i > 0 && !isMemberHome(s, domain) && !r.members)) return;
      roundTrips.push([domain, Math.round(r.ms)]);
    });
    if (!s.session || serverName(hubOf(s).host) !== hub) return;
    s.session.measure(JSON.stringify(roundTrips), Date.now());
    s.placementFailed.clear();
    up.afterSpace(c, s);
  }
  const contenders = (JSON.parse(s.session.hub_contenders(JSON.stringify(candidates), Date.now())) as string[]).filter(
    (domain) => !s.placementFailed.has(domain),
  );
  if (contenders.length === 0 || up.callHolds(s.screen.view)) return;
  const cards = await Promise.all(contenders.map((domain) => loadOf(domain, isMemberHome(s, domain))));
  if (!s.session || s.moving || serverName(hubOf(s).host) !== hub) return;
  const to = s.session.hub_choice(
    JSON.stringify(candidates),
    JSON.stringify(cards.filter((l): l is Load => l !== null)),
    Date.now(),
  );
  if (!to) return;
  try {
    await up.moveConversation(s.key, to, true);
  } catch (e) {
    s.placementFailed.add(to);
    console.warn(`moose: couldn't move a conversation to ${to}, nearer its members; not trying it again before the next measurement:`, e);
  }
}

/// Begins the rounds of placement.
export function startPlacing() {
  setInterval(() => void placeConversations(), PLACEMENT_TICK_MS);
}
