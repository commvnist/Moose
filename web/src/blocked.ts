// People this account blocked, as the vault item `blocked` every device of
// the account shares holds them. Someone takes part in a community under a
// key made for it, so blocking them names every key they are known by: the
// one they were blocked under, and those learnt since.

import type { BlockedEntry } from "./store";

/// Every key `e` is known by, hex.
export function keysOfBlocked(e: BlockedEntry): string[] {
  return [e.identity, ...(e.also ?? [])];
}

/// Every key blocked by `list` (the entries that stand).
export function blockedKeys(list: BlockedEntry[]): Set<string> {
  return new Set(list.flatMap(keysOfBlocked));
}

/// Adds to entries of `list` the keys `members` link to one blocked: the
/// identity behind a blocked member key, or the member key of a blocked
/// identity. Answers the entries that gained one, whole.
export function learnKeys(list: BlockedEntry[], members: { id: string; identity: string }[]): BlockedEntry[] {
  const learnt = new Map<string, BlockedEntry>();
  for (const { id, identity } of members) {
    if (id === identity) continue;
    for (const before of list) {
      const e = learnt.get(before.identity) ?? before;
      const keys = keysOfBlocked(e);
      const missing = keys.includes(id) ? (keys.includes(identity) ? null : identity) : keys.includes(identity) ? id : null;
      if (missing) learnt.set(e.identity, { ...e, also: [...(e.also ?? []), missing] });
    }
  }
  return [...learnt.values()];
}

/// The entries of `list` that block any of `keys`, or that share a key with
/// one that does: unblocking a person takes all of them back.
export function entriesOf(list: BlockedEntry[], keys: string[]): BlockedEntry[] {
  const known = new Set(keys);
  const found = new Set<BlockedEntry>();
  for (let grew = true; grew; ) {
    grew = false;
    for (const e of list) {
      if (found.has(e) || !keysOfBlocked(e).some((k) => known.has(k))) continue;
      found.add(e);
      for (const k of keysOfBlocked(e)) known.add(k);
      grew = true;
    }
  }
  return [...found];
}

/// Each person blocked, once however many entries name them, by name.
export function blockedPeople(list: BlockedEntry[]): BlockedEntry[] {
  const left = new Set(list);
  const people: BlockedEntry[] = [];
  for (const e of list) {
    if (!left.has(e)) continue;
    for (const same of entriesOf(list, [e.identity])) left.delete(same);
    people.push(e);
  }
  return people.sort((a, b) => a.name.localeCompare(b.name));
}
