// What the worker does while signed sending is on: what waits to be asked
// about, and the messages that can't be opened.

import type { SignedRequest, View } from "../shared/protocol";
import { noteUnopened, type Unopened } from "../shared/unopened";
import type { EngineEvent } from "./conn";

/// Whether texts in `channel` go signed in now, as `view` shows it: one
/// written then is sent without asking.
export function signedOn(view: View | null | undefined, channel: number): boolean {
  const until = view?.community?.channels.find((c) => c.id === channel)?.signedUntil ?? 0;
  return until > Date.now() / 1000 + (view?.serverAhead ?? 0);
}

type ByChannel = Record<number, Unopened[]>;

/// Keeps what an engine's `event` says of messages that can't be opened;
/// true where the screen has more to show.
export function noteSigned(screen: { unopened?: ByChannel }, event: EngineEvent): boolean {
  // One a moderator removed is there no more.
  if (event.type === "deleted") screen.unopened = gone(screen.unopened, event.channel, [event.id]);
  // Another server took over: a number may be another message's now, and these
  // are removed by number.
  if (event.type === "readAnew") screen.unopened = undefined;
  if (event.type !== "unopened") return false;
  const { channel, id, serverTime, member } = event;
  screen.unopened = { ...screen.unopened, [channel]: noteUnopened(screen.unopened?.[channel], { channel, id, serverTime, member }) };
  return true;
}

/// `seen` without the messages `ids` of `channel`.
function gone(seen: ByChannel | undefined, channel: number, ids: readonly number[]): ByChannel | undefined {
  if (!seen?.[channel]?.some((u) => ids.includes(u.id))) return seen;
  return { ...seen, [channel]: seen[channel].filter((u) => !ids.includes(u.id)) };
}

interface Engine {
  act(action: string, now: number): void;
  send_signed(channel: number, now: number): void;
  keep_for_signed(channel: number, now: number): string;
}

/// What the person asks of a channel where signed sending is, or may be,
/// required. Keeping what waits answers the keys of the messages among it,
/// which the page takes back into their fields.
export function signed(
  engine: Engine,
  screen: { unopened?: ByChannel; pending: readonly { key: string; channel: number }[] },
  sendIdOf: (key: string) => string | undefined,
  request: SignedRequest,
): { keys: string[] } | null {
  const { channel } = request;
  if (request.op === "removeUnopened") {
    for (const id of request.messages) engine.act(JSON.stringify({ kind: "deleteMessage", channel, id }), Date.now());
    screen.unopened = gone(screen.unopened, channel, request.messages);
    return null;
  }
  if (request.send) {
    engine.send_signed(channel, Date.now());
    return null;
  }
  const held = new Set<string>(JSON.parse(engine.keep_for_signed(channel, Date.now())));
  return { keys: screen.pending.filter((p) => p.channel === channel && held.has(sendIdOf(p.key) ?? "")).map((p) => p.key) };
}
