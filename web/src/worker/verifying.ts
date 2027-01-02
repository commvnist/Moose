// Verifying contacts: who is marked as checked.

import { b64OfHex, hexOf } from "../shared/bytes";
import { personName } from "../shared/clean";
import type { Contacts } from "../shared/protocol";
import { present } from "../shared/standing";
import type { VerifiedEntry } from "../shared/store";
import { Problem } from "../problem";
// The types apart: the tests' stand-in engine builds itself from the names
// that worker modules import from the engine.
import { mark_entry } from "../wasm/moose_wasm.js";
import type { Session } from "../wasm/moose_wasm.js";
import { hub as up } from "./hub";
import { me, saved } from "./state";

export function isVerified(identity: string): boolean {
  return present(saved?.verified ?? []).some((v) => v.identity === identity);
}

/// Marks `identity` verified or not, on every device of the account.
export function setVerified(identity: string, verified: boolean) {
  if (!saved) return;
  saved.verified = JSON.parse(mark_entry(JSON.stringify(saved.verified), "identity", identity, verified, Date.now(), "{}")) as VerifiedEntry[];
  void up.keepChoice();
  void up.syncVault("verified");
  up.push();
}

export function contacts(): Contacts {
  return { verified: present(saved?.verified ?? []).map((v) => hexOf(v.identity)) };
}

/// The other person's account, base64url, for a contact check.
export function contactKey(hex: string): string {
  const identity = b64OfHex(hex);
  if (!identity || !me) throw new Problem("That person can't be checked.");
  if (identity === me.identity) throw new Problem("That's you.");
  return identity;
}

/// What someone in a log is called, members of before included.
export function nameOf(engine: Session | null | undefined, id: string): string | null {
  const name = engine?.name_of(id);
  return name === undefined ? null : personName(name);
}
