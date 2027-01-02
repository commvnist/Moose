// Verifying contacts: who is marked as checked, the notices that somebody's
// keys changed, and following them to new ones.

import { entriesOf } from "../blocked";
import { b64OfHex, hexOf } from "../shared/bytes";
import { personName } from "../shared/clean";
import type { Contacts, KeyChange, View } from "../shared/protocol";
import { present } from "../shared/standing";
import type { Saved, VerifiedEntry } from "../shared/store";
import { Problem } from "../problem";
// The types apart: the tests' stand-in engine builds itself from the names
// that worker modules import from the engine.
import { mark_entry } from "../wasm/moose_wasm.js";
import type { Session } from "../wasm/moose_wasm.js";
import { blockedChanged, describeBlocked } from "./blocking";
import { hub as up } from "./hub";
import { checkKeysSoon } from "./keyDoubts";
import { blocked, FOLLOW_FOR_MS, strict } from "./people";
import { findSpace, me, saved } from "./state";

export function isVerified(identity: string): boolean {
  return present(saved?.verified ?? []).some((v) => v.identity === identity && !v.changedTo);
}

/// Whether `old` was verified until a log moved it to `next`, as any
/// device of the account recorded.
function verifiedUntil(old: string, next: string): boolean {
  return present(saved?.verified ?? []).some((v) => v.identity === old && v.changedTo === next);
}

/// Marks `identity` verified or not, on every device of the account.
export function setVerified(identity: string, verified: boolean) {
  if (!saved) return;
  // A new check clears what an earlier key change recorded.
  const extra = verified ? JSON.stringify({ changedTo: null }) : "{}";
  saved.verified = JSON.parse(
    mark_entry(JSON.stringify(saved.verified), "identity", identity, verified, Date.now(), extra),
  ) as VerifiedEntry[];
  // Checking the number again settles any notice that it changed.
  if (verified) for (const n of saved.keyNotices) if (n.next === identity) n.seen = true;
  void up.keepChoice();
  void up.syncVault("verified");
  up.push();
}

/// Records that a log moved `old`'s identity to `next`, for a friend or a
/// person this account verified: a notice shown until acknowledged, and
/// the verified mark dropped, since the number checked was the old key's.
/// For someone verified, sending in their direct conversation waits until
/// the notice is acknowledged. Each change is noted once: every log the
/// person shares reports it, and an acknowledged notice is kept, hidden,
/// a while for that. The mark is not removed but records the key it moved
/// to, so another device of the account that hears of the change after
/// the vault told it holds the conversation too.
function noteKeyChange(old: string, next: string, name: string | null) {
  if (!saved || old === me?.identity) return;
  // The account already checked the key it moved to: settled, as when a
  // device linked later replays the change from the log's start.
  if (isVerified(next)) return;
  const now = Date.now();
  saved.keyNotices = saved.keyNotices.filter((n) => !n.seen || now - n.at < FOLLOW_FOR_MS);
  if (saved.keyNotices.some((n) => n.next === next)) return;
  const friend = present(saved.friends).find((f) => f.identity === old);
  const verified = isVerified(old) || verifiedUntil(old, next);
  // A change in a row with one not yet acknowledged replaces it.
  const earlier = saved.keyNotices.find((n) => n.next === old && !n.seen);
  if (!friend && !verified && !earlier) return;
  saved.keyNotices = [
    ...saved.keyNotices.filter((n) => n !== earlier),
    {
      old: earlier?.old ?? old,
      next,
      name: friend?.name ?? name ?? earlier?.name ?? "Someone",
      at: now,
      hold: verified || earlier?.hold === true,
    },
  ];
  if (verified && !verifiedUntil(old, next)) {
    saved.verified = JSON.parse(
      mark_entry(JSON.stringify(saved.verified), "identity", old, true, now, JSON.stringify({ changedTo: next })),
    ) as VerifiedEntry[];
    void up.syncVault("verified");
  }
  void up.persist();
  up.push();
}

/// Holds the conversation of each person the vault says is verified
/// whose key this device already heard move: a log can report the change
/// before the vault brings the mark, which the notice made then didn't
/// hold for.
export function holdForKnownChanges() {
  if (!saved) return;
  for (const v of present(saved.verified)) {
    const next =
      v.changedTo ??
      saved.follows?.find((f) => f.old === v.identity)?.next ??
      saved.keyNotices.find((n) => n.old === v.identity)?.next;
    if (!next) continue;
    // One of a later change in a row stands for this one too.
    const notice = saved.keyNotices.find((n) => n.next === next) ?? saved.keyNotices.find((n) => n.old === v.identity && !n.seen);
    if (!notice) {
      // Only a change this device heard and still follows: a mark alone
      // may be for a change another device acknowledged long ago.
      if (saved.follows?.some((f) => f.old === v.identity && f.next === next)) noteKeyChange(v.identity, next, null);
      continue;
    }
    if (!notice.seen) notice.hold = true;
    if (v.changedTo !== next) {
      saved.verified = JSON.parse(
        mark_entry(JSON.stringify(saved.verified), "identity", v.identity, true, Date.now(), JSON.stringify({ changedTo: next })),
      ) as VerifiedEntry[];
      void up.syncVault("verified");
    }
  }
}

/// Acknowledges the notice that `identity`'s key changed.
export function keyChangeSeen(identity: string) {
  if (!saved) return;
  for (const n of saved.keyNotices) if (n.next === identity) n.seen = true;
  void up.keepChoice();
  up.push();
}

function unseen(): Saved["keyNotices"] {
  return saved?.keyNotices.filter((n) => !n.seen) ?? [];
}

/// Whether nothing is sent to them until the person answered `n`: they were
/// verified before, or the person chose so for every friend.
const holdsBack = (n: Saved["keyNotices"][number]) => n.hold || strict("anyKeyChange");

function shownChange(n: Saved["keyNotices"][number]): KeyChange {
  return { identity: hexOf(n.next), old: hexOf(n.old), name: n.name, hold: holdsBack(n), verified: n.hold };
}

export function contacts(): Contacts {
  if (!saved) return { verified: [], changed: [] };
  return {
    verified: present(saved.verified)
      .filter((v) => !v.changedTo)
      .map((v) => hexOf(v.identity)),
    changed: unseen().map(shownChange),
  };
}

/// The key change not yet acknowledged of the other person in direct
/// conversation `key`: the friend whose conversation it is, or a member
/// its log lists.
export function keyChangeIn(key: string): KeyChange | null {
  if (!saved || !present(saved.conversations).some((e) => e.conversation === key && e.kind === "direct")) return null;
  const people = new Set(saved.friends.filter((f) => f.dm === key).map((f) => f.identity));
  for (const m of findSpace(key)?.screen.view?.community?.members ?? []) {
    const id = b64OfHex(m.id);
    if (id && id !== me?.identity) people.add(id);
  }
  const n = unseen().find((n) => people.has(n.old) || people.has(n.next));
  return n ? shownChange(n) : null;
}

/// The other person's identity key, base64url, for a contact check.
export function contactKey(hex: string): string {
  const identity = b64OfHex(hex);
  if (!identity || !me) throw new Problem("That person can't be checked.");
  if (identity === me.identity) throw new Problem("That's you.");
  return identity;
}

/// A log moved `old`'s identity to the key `next`. A log checks that
/// against the recovery key it first saw with `old`, which whoever held
/// `old` then chose: a thief with a friend's stolen key could found a log
/// of their own. So the friend is followed only once their home, which
/// takes a new key only by their own recovery key, names `next` for them.
/// Kept until then, so a home that can't be reached is asked again.
export function follow(old: string, next: string, name: string | null) {
  if (!saved) return;
  if (blocked().has(hexOf(old)) && !blocked().has(hexOf(next))) {
    const before = blocked();
    for (const e of entriesOf(present(saved.blocked), [hexOf(old)])) {
      describeBlocked(e.identity, { name: e.name, address: e.address, also: [...(e.also ?? []), hexOf(next)] });
    }
    blockedChanged(before);
    void up.persist();
    void up.syncVault("blocked");
  }
  noteKeyChange(old, next, name);
  const follows = (saved.follows ??= []);
  if (!follows.some((f) => f.old === old && f.next === next)) {
    follows.push({ old, next, at: Date.now() });
    void up.persist();
  }
  void up.syncInbox();
}

/// Follows each friend or verified person in `view` whom its log moved to a new
/// key.
export function learnChanged(view: View) {
  checkKeysSoon();
  for (const m of view.community?.members ?? []) {
    if (!saved || !m.earlier?.length) continue;
    const next = b64OfHex(m.id);
    for (const old of m.earlier.map(b64OfHex)) {
      if (!old || !next) continue;
      const known = isVerified(old) || present(saved.friends).some((f) => f.identity === old) || unseen().some((n) => n.next === old);
      if (!known || saved.follows?.some((f) => f.old === old && f.next === next) || saved.keyNotices.some((n) => n.next === next)) continue;
      // A view is read while the screen is being sent.
      queueMicrotask(() => follow(old, next, m.nickname || m.name));
    }
  }
}

/// Whether nothing is sent to `identity` until the person answered what
/// changed about their keys.
export function heldBack(identity: string): boolean {
  return unseen().some((n) => holdsBack(n) && (n.next === identity || n.old === identity));
}

/// What someone in a log is called, members of before included.
export function nameOf(engine: Session | null | undefined, id: string): string | null {
  const name = engine?.name_of(id);
  return name === undefined ? null : personName(name);
}
