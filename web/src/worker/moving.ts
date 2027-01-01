// Moving a conversation to another server: asking that server for a copy,
// signing the move, following it, and where a conversation may move to.

import { Problem } from "../problem";
import { domainOf, serverName } from "../shared/links";
import { b64 } from "../shared/bytes";
import { conns, connOf, findSpace, hostFor, mayTime, saved, lostIn } from "./state";
import { type Conn, type MoveAnswer, type Space, hubOf, sentOn, eachSaysTheOther } from "./conn";
import { closeIfIdle } from "./copies";
import { hub } from "./hub";

/// How long a move may take, from asking for the copy to the move landing.
export const MOVE_TIMEOUT_MS = 120_000;
/// How long one ask for a copy waits for the server's answer.
export const ASK_TIMEOUT_MS = 15_000;
/// What keeps a move from being made while `to` can't be signed in to.
export const unreached = (to: string) => `${to} can't be reached right now.`;
/// Why each move under way waits, by the server it goes to, as the page
/// shows it (`Screen.moveWaits`).
export const moveWaits = new Map<string, string>();
/// Says why the move to `to` waits while it is tried again; null, that
/// nothing holds it up.
export function moveWaitsFor(to: string, why: string | null) {
  const said = why === null ? undefined : `${why} Trying again…`;
  if (moveWaits.get(to) === said) return;
  if (said === undefined) moveWaits.delete(to);
  else moveWaits.set(to, said);
  hub.push();
}
/// That a move wasn't made, and why: a server's words without its promise
/// that the app goes on trying, as it has stopped.
export const notMoved = (what: "community" | "conversation", why: string) =>
  new Problem(`This ${what} didn't move. ${why.replace(/ The app will try again\.$/, "")}`);

/// `promise`'s value, or `otherwise` if it hasn't settled within `ms`.
export function within<T, U = null>(promise: Promise<T>, ms: number, otherwise: U = null as U): Promise<T | U> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<U>((done) => (timer = setTimeout(() => done(otherwise), ms)));
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

/// The homes of conversation `s`'s members but the server it is on: where it
/// may move to by hand.
export function otherHomes(s: Space): string[] {
  const members = s.screen.view?.community?.members ?? [];
  const here = serverName(hubOf(s).host);
  const homes = members.map((m) => domainOf(m.address)).filter((d): d is string => d !== null && d !== here);
  return [...new Set(homes)].sort();
}

/// Follows conversation `s`, whose log names `domain` as its hub now, as
/// `space` there: its session goes to that server's connection, its key
/// stays.
export function followMove(from: Conn, s: Space, domain: string, space: string) {
  const host = hostFor(domain);
  const kept = saved?.spaces[s.key];
  if (!host || !s.session || !kept) return;
  if (s.relayed && s.session.back_to_hub()) {
    // The relay's end goes to the home before the session leaves it.
    hub.afterSpace(from, s);
    if (s.wakeTimer) clearTimeout(s.wakeTimer);
    s.wakeTimer = null;
    s.relayed = false;
  }
  try {
    s.session.move_to(domain, space);
  } catch (e) {
    console.error("moose: couldn't follow a conversation's move:", e);
    return;
  }
  kept.at = { host, space };
  kept.snapshot = b64(s.session.snapshot());
  hub.lookAnew(s.key, s);
  void hub.persist();
  from.spaces.delete(s.key);
  s.host = host;
  s.space = space;
  s.reading = null;
  const to = hub.connAt(s, host);
  to.spaces.set(s.key, s);
  s.moving?.(null);
  s.moving = null;
  if (to.signedIn) {
    s.session.open_space(Date.now());
    hub.afterSpace(to, s);
  }
  hub.push();
}

/// The conversation `s` moved before this device was in it: it joins where it
/// is now, by the same invite. False where it was sent on from there before.
export function joinSpaceAt(from: Conn, s: Space, domain: string, space: string): boolean {
  const host = hostFor(domain);
  const kept = saved?.spaces[s.key];
  if (!host || !kept?.intent) return true;
  if (!sentOn(kept, { host: s.host, space: s.space }, { host, space })) {
    s.screen.notice = eachSaysTheOther(s.host, host, "conversation");
    s.screen.failures += 1;
    s.refused = true;
    void hub.persist();
    return false;
  }
  kept.at = { host, space };
  void hub.persist();
  from.spaces.delete(s.key);
  if (s.wakeTimer) clearTimeout(s.wakeTimer);
  s.wakeTimer = null;
  s.host = host;
  s.space = space;
  const to = hub.connAt(s, host);
  to.spaces.set(s.key, s);
  hub.startSpace(to, s, null, kept.intent);
  hub.push();
  return true;
}

/// Follows conversation `s` to the side of a split that won against the
/// server it was followed at (the session, rebuilt on that side's log,
/// follows `domain`'s space `space` already), dropping what the losing
/// side showed: its history is read again from the winner.
export function giveWay(from: Conn, s: Space, domain: string, space: string) {
  const host = hostFor(domain);
  const kept = saved?.spaces[s.key];
  if (!host || !s.session || !kept) return;
  kept.at = { host, space };
  kept.snapshot = b64(s.session.snapshot());
  hub.lookAnew(s.key, s);
  // What is kept here shows again.
  s.keptFor = null;
  void hub.persist();
  from.spaces.delete(s.key);
  if (s.wakeTimer) clearTimeout(s.wakeTimer);
  s.wakeTimer = null;
  s.host = host;
  s.space = space;
  s.reading = null;
  s.relayed = false;
  s.screen.messages = {};
  s.screen.ready = [];
  s.screen.waiting = [];
  s.screen.awaits = {};
  s.screen.changesLost = lostIn(s.key);
  s.screen.lacking = [];
  s.screen.earlier = [];
  s.screen.spans = {};
  s.moving?.(null);
  s.moving = null;
  const to = hub.connAt(s, host);
  to.spaces.set(s.key, s);
  if (to.signedIn) {
    s.session.open_space(Date.now());
    hub.afterSpace(to, s);
  }
  hub.push();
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

/// Moves conversation `key` to `to`: asks that server for a copy until it
/// is complete, then signs the move at the conversation's server, and
/// settles once the move lands there, so this device follows it. A move
/// by `placement` may go to any of `placementCandidates`.
export async function moveConversation(key: string, to: string, placement = false) {
  const s = findSpace(key);
  const root = s?.session?.root_hash();
  if (!s || !root) throw new Problem("Open the conversation first.");
  // It would stay where it is, and who joins it later would be in another.
  if (hub.callHolds(s.screen.view)) throw new Problem("There's a call here now. Move the conversation once the call is over.");
  const allowed = placement ? placementCandidates(s) : otherHomes(s);
  if (!allowed.includes(to)) throw new Problem("A conversation moves only to the home of one of its members.");
  const from = serverName(hubOf(s).host);
  const fromSpace = hubOf(s).space;
  const host = hostFor(to);
  if (!host) throw new Problem(`${to} isn't a server's name.`);
  const target = hub.connFor(host);
  const deadline = Date.now() + MOVE_TIMEOUT_MS;
  const later = (ms: number) => new Promise((done) => setTimeout(done, ms));
  let why = unreached(to);
  const started = Date.now();
  target.movesHere++;
  try {
    for (let signed = 0; ; signed++) {
      // The copy, asked for until it is complete.
      let copy: string | null = null;
      while (copy === null) {
        if (Date.now() > deadline) throw notMoved("conversation", why);
        if (!target.signedIn || !target.session) {
          // Said once a try to reach it failed, not while it is first reached.
          if (target.failedAt >= started) moveWaitsFor(to, unreached(to));
          await later(500);
          continue;
        }
        moveWaitsFor(to, null);
        // An answer lost with a dropped connection is asked for again.
        let answered: ((answer: MoveAnswer) => void) | null = null;
        const answer = await within(
          new Promise<MoveAnswer>((done) => {
            answered = done;
            target.moving.push(done);
            target.session!.ask_move(from, fromSpace, root, Date.now());
            hub.after(target);
          }),
          Math.min(ASK_TIMEOUT_MS, deadline - Date.now()),
        );
        if (answer === null) {
          why = `${to} didn't answer in time.`;
          moveWaitsFor(to, why);
          target.moving = target.moving.filter((waiting) => waiting !== answered);
          continue;
        }
        if (answer.type === "moveRefused") throw notMoved("conversation", answer.message);
        if (answer.stage === "moved") return;
        if (answer.stage === "ready") copy = answer.to;
        else {
          why = `${to} hasn't finished its copy yet.`;
          await later(1000);
        }
      }
      // The move, signed on the conversation's log at its server.
      const at = findSpace(key);
      if (!at?.session) throw new Problem("The conversation closed. Try again.");
      if (serverName(hubOf(at).host) === to) return;
      const refused = await within(
        new Promise<{ message: string; again: boolean } | null>((done) => {
          at.moving = done;
          if (!at.session!.move_hub(to, copy!, placement, Date.now())) {
            at.moving = null;
            done({ message: at.screen.notice ?? "The move couldn't be signed.", again: false });
            return;
          }
          hub.afterSpace(connOf(at)!, at);
        }),
        Math.max(0, deadline - Date.now()),
        "late" as const,
      );
      if (refused === "late") {
        at.moving = null;
        throw new Problem(
          `${serverName(hubOf(at).host)} hasn't said yet whether this conversation moved. If it did, the app follows it there by itself.`,
          "UNSURE",
        );
      }
      if (refused === null) return;
      if (!refused.again || signed >= 5 || Date.now() > deadline) throw notMoved("conversation", refused.message);
      await later(1000);
    }
  } finally {
    moveWaitsFor(to, null);
    target.movesHere--;
    closeIfIdle(target);
  }
}
