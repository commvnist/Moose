// What the community screens share: the community's view, permissions on it,
// the acts they ask the worker for, and a value shown before its change comes
// back. A screen keeps its own forms; these are the common tools.

import { useState, useSyncExternalStore } from "react";
import type { Client } from "./client";
import { P } from "./shared/permissions";
import { say, wordsOf } from "./ui/Notice";
import type { Action, Community, Member, Role } from "./shared/protocol";

export type { Community };

/// Whether a permission set holds a permission; administrators hold all.
export function can(permissions: number, bit: bigint): boolean {
  const p = BigInt(permissions);
  return (p & P.administrator) !== 0n || (p & bit) !== 0n;
}

/// The member who has, or once had, the key `id`.
export function memberWith(community: Community, id: string | null): Member | undefined {
  return id === null ? undefined : community.members.find((m) => m.id === id || m.earlier?.includes(id));
}

/// How many acts came to no answer: `useLocal` then drops what it shows.
let unanswered = 0;
const waiting = new Set<() => void>();
const onUnanswered = (listener: () => void) => {
  waiting.add(listener);
  return () => void waiting.delete(listener);
};

/// The change asked for last, with what becomes of it.
let newest: { change: string; taken: Promise<boolean>; answered: boolean } | null = null;

/// Whether it was taken: if not, the screen's notice says why, or, where it
/// never came as far, `say`. Never throws. A button pressed again while its
/// change is on its way asks for nothing more: the server would refuse the
/// second one, and the person read that it failed.
export function act(client: Client, action: Action & { anew?: true }): Promise<boolean> {
  const change = JSON.stringify([client.screen()?.host, action]);
  if (newest?.change === change && (!newest.answered || client.screen()?.changing)) return newest.taken;
  const asked = { change, taken: takes(client, action), answered: false };
  newest = asked;
  void asked.taken.then((taken) => {
    asked.answered = true;
    if (!taken && newest === asked) newest = null;
  });
  return asked.taken;
}

async function takes(client: Client, action: Action & { anew?: true }): Promise<boolean> {
  try {
    return await client.request<boolean>({ op: "act", action });
  } catch (error) {
    say(wordsOf(error));
    unanswered++;
    for (const listener of waiting) listener();
    return false;
  }
}

/// A value shown before the change that sets it has come back: starts as
/// `value` and follows it whenever it changes, so that several quick
/// edits each build on the one before instead of on what was last applied.
/// A change refused (`failures` grows) or never answered drops what was
/// shown back to `value`.
export function useLocal<T>(value: T, failures: number): [T, (next: T) => void] {
  const lost = useSyncExternalStore(onUnanswered, () => unanswered);
  const seen = JSON.stringify([value, failures, lost]);
  const [state, setState] = useState({ value, seen });
  if (state.seen !== seen) {
    setState({ value, seen });
    return [value, (next) => setState({ value: next, seen })];
  }
  return [state.value, (next) => setState({ value: next, seen })];
}

/// The name a role is shown by.
export function roleName(r: Role | undefined): string {
  if (!r) return "A deleted role";
  return r.everyone ? "@everyone" : r.name;
}

/// Text channel names are lower case with dashes for spaces, as people
/// type them after #; voice channel names stay as written.
export function channelName(name: string, voice: boolean): string {
  const trimmed = name.trim();
  return voice ? trimmed : trimmed.toLowerCase().replace(/\s+/g, "-");
}
