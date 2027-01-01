// Blocking people.
//
// What someone blocked sends still arrives, as a shared place gives every
// member what is sent there; this account's apps then keep it out of sight.
// Nothing is asked of any server, whose refusal would tell them.

import { entriesOf, learnKeys } from "../blocked";
import { hexOf } from "../shared/bytes";
import type { View } from "../shared/protocol";
import { present } from "../shared/standing";
import type { BlockedEntry, ConversationEntry } from "../shared/store";
import { Problem } from "../problem";
import { mark_entry } from "../wasm/moose_wasm.js";
import { account } from "./friends";
import { hub as up } from "./hub";
import { blocked } from "./people";
import { pushProfiles } from "./profiles";
import { allConns, allSpaces, findSpace, me, requests, saved, setRequests } from "./state";

/// The key of the person blocked that direct conversation `entry` is with,
/// hex, or null.
export function blockedIn(entry: ConversationEntry): string | null {
  if (entry.kind !== "direct" || blocked().size === 0) return null;
  const people = [
    ...saved!.friends.filter((f) => f.dm === entry.conversation).map((f) => hexOf(f.identity)),
    ...(findSpace(entry.conversation)?.screen.view?.community?.members ?? []).map((m) => m.id),
  ];
  return people.find((id) => blocked().has(id)) ?? null;
}

type BlockedFields = Pick<BlockedEntry, "name" | "address" | "also">;

function markBlocked(identity: string, on: boolean, fields: BlockedFields | null, at = Date.now()) {
  if (!saved) return;
  saved.blocked = JSON.parse(
    mark_entry(JSON.stringify(saved.blocked), "identity", identity, on, at, JSON.stringify(fields ?? {})),
  ) as BlockedEntry[];
}

/// Changes what is known of someone blocked, stamped just past their entry
/// (`mark_entry` never stamps earlier): nobody chose anything now, so an
/// unblock made on another device since they were blocked still stands.
export function describeBlocked(identity: string, fields: BlockedFields) {
  markBlocked(identity, true, fields, 0);
}

/// Keeps the keys `view` shows someone blocked to have besides those known.
export function learnBlocked(view: View) {
  if (blocked().size === 0 || !view.community) return;
  const learnt = learnKeys(present(saved!.blocked), view.community.members);
  if (learnt.length === 0) return;
  for (const { identity, name, address, also } of learnt) describeBlocked(identity, { name, address, also });
  void up.persist();
  void up.syncVault("blocked");
}

/// After who is blocked changed from `before`: what they share shows or
/// hides, and their direct conversations wake this device or no longer do.
export function blockedChanged(before: Set<string>) {
  const now = blocked();
  if (before.size === now.size && [...now].every((k) => before.has(k))) return;
  for (const s of allSpaces()) if (s.screen.view?.community) learnBlocked(s.screen.view);
  for (const c of allConns()) if (c.screen.view?.community) learnBlocked(c.screen.view);
  pushProfiles();
  up.settleStatuses();
  for (const e of present(saved!.conversations)) {
    const s = e.kind === "direct" ? findSpace(e.conversation) : null;
    if (s?.screen.view?.member) void up.wakeAnew(s.key, s);
  }
}

export async function block(identity: string, name: string, address?: string) {
  if (!saved || !me) throw new Problem("Make an account first.");
  if (!/^[0-9a-f]{64}$/.test(identity)) throw new Problem("That person can't be blocked.");
  const own = [me.hex, ...allConns().map((c) => c.screen.view?.me)];
  if (own.includes(identity)) throw new Problem("That's you.");
  const before = blocked();
  const also = saved.blocked.find((e) => e.identity === identity)?.also;
  markBlocked(identity, true, { name, address, ...(also ? { also } : {}) });
  blockedChanged(before);
  // What was asked of them, or by them, is over: an answer of theirs that
  // comes later finds nothing asked.
  const theirs = (key: string) => blocked().has(hexOf(key));
  for (const asked of Object.keys(saved.asked)) if (theirs(asked)) delete saved.asked[asked];
  saved.outbox = saved.outbox.filter((o) => !theirs(o.recipient));
  const dropped = requests.filter((r) => theirs(r.identity));
  setRequests(requests.filter((r) => !dropped.includes(r)));
  const kept = up.keepChoice();
  up.push();
  await kept;
  void up.syncVault("blocked");
  for (const r of dropped) void account("DELETE", `/v1/inbox/${r.id}`).catch(() => null);
}

export async function unblock(identity: string) {
  if (!saved) return;
  const before = blocked();
  for (const e of entriesOf(present(saved.blocked), [identity])) markBlocked(e.identity, false, null);
  blockedChanged(before);
  const kept = up.keepChoice();
  up.push();
  await kept;
  void up.syncVault("blocked");
}
