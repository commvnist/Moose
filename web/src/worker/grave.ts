// What gives power over the community, or hands it over, takes the person's
// password or recovery key beside their device. This asks the page for it
// (Grave.tsx), makes of it what the engine signs with, and keeps nothing of it.

import { Problem } from "../problem";
import type { GraveKind, Push, WayIn } from "../shared/protocol";
import { way_public } from "../wasm/moose_wasm.js";
import { homeName, ownInfo } from "./account";
import { notTheKey } from "./newKey";
import { exportKeyOf } from "./renewal";
import { saved } from "./state";
import { keyOf, vaultOf } from "./vault";

/// What a way into the account opens: one of both, as the engine takes them.
export interface Opens {
  exportKey?: string;
  recovery?: string;
}

/// What `way` opens, once it is known to be the account's.
export async function opens(way: WayIn): Promise<Opens> {
  const state = saved;
  if (!state) throw new Problem("Sign in on this device first.");
  if ("password" in way) {
    if (!state.token) throw new Problem("Sign in again on this device first, or use your recovery key.");
    const { wraps } = await vaultOf(state.token);
    const key = keyOf(wraps);
    if (!key) throw new Problem("Your server didn't give what belongs to your password. Try again in a moment.");
    return { exportKey: await exportKeyOf(way.password, homeName(state), wraps, key) };
  }
  const recovery = way.recovery.trim();
  let known: string | null = null;
  try {
    known = way_public(undefined, recovery);
  } catch {
    // Not a key at all.
  }
  if (known !== ownInfo(state).ways.recovery) throw new Problem(notTheKey(ownInfo(state), recovery));
  return { recovery };
}

/// The question the page has open, and who waits for its answer.
let asked: { id: string; answer: (way: WayIn | null) => void } | null = null;

const tell = (push: Extract<Push, { type: "way" }>) => postMessage(push);

/// The person's answer to the question `id`; null: they won't.
export function wayAnswered(id: string, way: WayIn | null) {
  if (asked?.id !== id) return;
  const { answer } = asked;
  asked = null;
  answer(way);
}

/// Has the person give a way into the account for `kind`, as often as it is
/// wrong, and does `sign` with what it opens. Null where they won't.
export async function withWay<T>(kind: GraveKind, sign: (by: Opens) => T): Promise<{ done: T } | null> {
  // A question asked since takes the place of the one before.
  asked?.answer(null);
  const id = crypto.randomUUID();
  let wrong: string | null = null;
  let by: Opens | null = null;
  while (!by) {
    const answer = new Promise<WayIn | null>((resolve) => (asked = { id, answer: resolve }));
    tell({ type: "way", id, asks: { kind, wrong } });
    const way = await answer;
    if (!way) {
      tell({ type: "way", id, asks: null });
      return null;
    }
    try {
      by = await opens(way);
    } catch (error) {
      wrong = error instanceof Error ? error.message : String(error);
    }
    // Another question came while this one was looked at.
    if (asked) return null;
  }
  tell({ type: "way", id, asks: null });
  return { done: sign(by) };
}
