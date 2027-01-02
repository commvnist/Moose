// What this device does about a new recovery key that the password alone
// brought (shared/newKey.ts): it notes when it first saw it, and looks again
// once it counts.

import { dayOf } from "../shared/dates";
import { nextLook, newKeyOf, seenAfter, type NewKey } from "../shared/newKey";
import type { AccountInfo } from "../shared/pieces";
import type { Saved } from "../shared/store";
import { way_public } from "../wasm/moose_wasm.js";
import { ownDevice, ownInfo } from "./account";
import { hub } from "./hub";
import { saved } from "./state";

let timer: ReturnType<typeof setTimeout> | undefined;

/// Notes what the account's steps say of it, at the start, after steps that
/// `came`, and when its day comes. `turned`: what follows once a key counts.
export function tendNewKey(turned: () => void, came = false) {
  clearTimeout(timer);
  if (!saved) return;
  const info = ownInfo(saved);
  const was = JSON.stringify(saved.newKey);
  const kept = seenAfter(saved.newKey, info, came, Date.now());
  if (kept) saved.newKey = kept;
  else delete saved.newKey;
  // Saved while it waited, it is held once it counts.
  if (kept?.held && kept.of === info.ways.recovery) {
    saved.recoverySaid = { of: kept.of, is: "held" };
    saved.newKey = { of: kept.of, at: kept.at };
  }
  if (JSON.stringify(saved.newKey) !== was) void hub.persist().catch((error: unknown) => console.warn("moose: what is known of the new recovery key wasn't kept:", error));
  const next = nextLook(info, saved.newKey, Date.now());
  if (next === null) return;
  timer = setTimeout(() => {
    tendNewKey(turned);
    turned();
    hub.push();
  }, next);
}

export const newKey = (state: Saved): NewKey | null => newKeyOf(ownInfo(state), state.newKey, ownDevice(state), Date.now());

const waits = ({ waiting }: AccountInfo, typed: string): boolean => {
  try {
    return !!waiting && way_public(undefined, typed) === waiting.key;
  } catch {
    // Not a key at all.
    return false;
  }
};

/// What to say of `typed`, which isn't the recovery key that counts.
export const notTheKey = (info: AccountInfo, typed: string): string =>
  waits(info, typed) ? `This is your new recovery key. It counts only from ${dayOf(info.waiting!.due)}: use the old one until then.` : "That isn't your recovery key.";
